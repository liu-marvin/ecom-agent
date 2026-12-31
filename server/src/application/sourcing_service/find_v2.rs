//! 选品 v2 搜后门禁与货源择优筛选：以最低跟卖价为主口径评估每条同款货源。

use platform_spi::{Currency, Money};
use rust_decimal::Decimal;
use selection_core::{
    GateContext, GateEngine, GateStage, GateVerdict, PostSourceMetrics,
    SelectionPolicy,
};

use crate::adapters::ozon_russia::{evaluate_dual_basis, OzonCostContext, OzonMaoziTranslator};
use crate::application::now_str;
use crate::application::profit_calc::SourceProfitInfo;
use crate::collectors;
use crate::config;
use crate::source_collector::{SourceFindResult, SourceProduct};
use crate::tariff;

use super::SourcingService;

/// 选品 v2 货源评估输入上下文（仅借用运行时配置，零全局依赖）。
pub struct SourceEvalRequest<'a> {
    pub policy: &'a SelectionPolicy,
    pub gate_engine: &'a GateEngine,
    pub provider: &'a str,
    pub method: &'a str,
    pub domestic: f64,
    pub agent: f64,
    pub other: f64,
    pub adr: f64,
    pub rate: f64,
    pub return_reserve_rate: f64,
    pub fx_buffer_rate: f64,
    pub packaging_fee: f64,
    pub vat_rate: f64,
}

/// 搜货源后门禁拦截上下文（供拦截池入库完整报价、保本底线与前 3 条货源候选）。
#[derive(Debug, Clone)]
pub struct PostGateRejection {
    pub reject_code: String,
    pub reject_reason: String,
    pub deal_price_rub: Option<f64>,
    pub deal_price_cny: Option<f64>,
    pub deal_price_source: String,
    pub breakeven_price_cny: Option<f64>,
    pub expected_profit_cny: Option<f64>,
    pub expected_margin_at_deal: Option<f64>,
    pub hypothetical_margin: Option<f64>,
    pub intl_shipping_cny: Option<f64>,
    pub evaluated_count: usize,
    pub best_sources: Vec<SourceProduct>,
}

struct EvaluatedCandidate {
    info: SourceProfitInfo,
    expected_profit_cny: f64,
    breakeven_price_cny: Option<f64>,
    hypothetical_margin: Option<f64>,
    verdict: GateVerdict,
}

impl SourcingService {
    /// 选品 v2 搜货源后评估（Stage 2 `PostSource` 门禁）：
    /// - 全部基于最低跟卖价 测算完整成本与预期利润；
    /// - 返回 `Ok(results)` 时已按达标优先 + `@deal_price` 预期净利降序排列（首位即最优）；
    /// - 返回 `Err(PostGateRejection)` 表示全部候选触发搜后门禁拦截，携带真实报价与前 3 条货源。
    pub fn select_profitable_source_v2(
        it: &collectors::RawOzonItem,
        sources: &[SourceFindResult],
        req: &SourceEvalRequest<'_>,
        logs: &mut Vec<String>,
    ) -> Result<Vec<SourceProfitInfo>, PostGateRejection> {
        let snapshot = OzonMaoziTranslator::translate(it);
        let deal = crate::application::profit_calc::follow_deal(it);
        let deal_rub = deal.effective_price.map(|m| m.to_f64()).unwrap_or(0.0);
        let deal_rub_opt = (deal_rub > 0.0).then_some(deal_rub);
        let deal_cny_opt = (req.rate > 0.0 && deal_rub > 0.0).then_some(deal_rub * req.rate);
        let deal_source = deal.source.as_str().to_string();

        if sources.is_empty() || deal_rub <= 0.0 {
            return Err(PostGateRejection {
                reject_code: if sources.is_empty() {"no_valid_source"} else {"missing_follow_lowest"}.to_string(),
                reject_reason: if sources.is_empty() {"无货源候选"} else {"无有效最低跟卖价，禁止回退挂牌价"}.to_string(),
                deal_price_rub: deal_rub_opt,
                deal_price_cny: deal_cny_opt,
                deal_price_source: deal_source,
                breakeven_price_cny: None,
                expected_profit_cny: None,
                expected_margin_at_deal: None,
                hypothetical_margin: None,
                intl_shipping_cny: None,
                evaluated_count: 0,
                best_sources: Vec::new(),
            });
        }

        let comm_ref_rub = deal_rub;

        let ccr = it
            .maozi
            .as_ref()
            .and_then(|m| tariff::pick_band_rate(&m.rfbs_commission_rates, comm_ref_rub))
            .or_else(|| Self::resolve_commission_rate(it))
            .unwrap_or(0.0);
        let adr_resolved = it
            .maozi
            .as_ref()
            .filter(|m| m.ad_spend_ratio > 0.0)
            .map(|m| m.ad_spend_ratio)
            .unwrap_or(req.adr);

        let mut evaluated: Vec<EvaluatedCandidate> = Vec::with_capacity(sources.len());
        for (rank, src) in sources.iter().enumerate() {
            let SourceFindResult::Found(sp) = src else {
                continue;
            };
            let mut bound = sp.clone();
            if let Err(reason) = super::unit_quote::bind(&super::unit_quote::item_target(it), &it.brand, &mut bound) {
                logs.push(format!("[单件采购] 排除第{}条：{}", rank + 1, reason));
                continue;
            }
            let sp = &bound;
            if let Some(cand) = evaluate_v2_candidate(
                it,
                sp,
                rank + 1,
                &snapshot,
                &deal,
                ccr,
                adr_resolved,
                req,
                logs,
            ) {
                evaluated.push(cand);
            }
        }

        if evaluated.is_empty() {
            let deal_cny = deal_cny_opt.and_then(|v| Money::from_f64_dp(v, Currency::Cny, 2).ok());
            let missing_src = PostSourceMetrics {
                has_valid_source: false,
                deal_price_cny: deal_cny.unwrap_or_else(|| Money::zero(Currency::Cny)),
                breakeven_price_cny: Money::zero(Currency::Cny),
                expected_profit_cny: Money::zero(Currency::Cny),
                expected_margin: Decimal::ZERO,
                floor_price_5pct_cny: None,
                price_drop_8pct_margin: None,
                next_shipping_tier_margin: None,
                near_shipping_tier_boundary: false,
            };
            let (reject_code, reject_reason) = match req.gate_engine.evaluate_stage(
                GateStage::PostSource,
                req.policy,
                &GateContext {
                    snapshot: &snapshot,
                    deal: &deal,
                    deal_price_cny: deal_cny,
                    zero_source_breakeven_cny: None,
                    post_source: Some(&missing_src),
                },
            ) {
                GateVerdict::Reject {
                    reject_code,
                    reason,
                    ..
                } => (reject_code, reason),
                GateVerdict::Pass => ("no_valid_source".to_string(), "无有效同款货源".to_string()),
            };
            return Err(PostGateRejection {
                reject_code,
                reject_reason,
                deal_price_rub: deal_rub_opt,
                deal_price_cny: deal_cny_opt,
                deal_price_source: deal_source,
                breakeven_price_cny: None,
                expected_profit_cny: None,
                expected_margin_at_deal: None,
                hypothetical_margin: None,
                intl_shipping_cny: None,
                evaluated_count: 0,
                best_sources: Vec::new(),
            });
        }

        // 达标者按预期净利与利润率降序排最前，未达标者附在末尾留档。
        evaluated.sort_by(|a, b| {
            b.info
                .qualifies
                .cmp(&a.info.qualifies)
                .then_with(|| {
                    b.expected_profit_cny
                        .partial_cmp(&a.expected_profit_cny)
                        .unwrap_or(std::cmp::Ordering::Equal)
                })
                .then_with(|| {
                    b.info
                        .profit_margin
                        .partial_cmp(&a.info.profit_margin)
                        .unwrap_or(std::cmp::Ordering::Equal)
                })
        });

        if evaluated.iter().any(|c| c.info.qualifies) {
            return Ok(evaluated.into_iter().map(|c| c.info).collect());
        }

        Err(build_post_gate_rejection(
            &evaluated,
            deal_rub_opt,
            deal_cny_opt,
            deal_source,
        ))
    }
}

fn build_post_gate_rejection(
    evaluated: &[EvaluatedCandidate],
    deal_price_rub: Option<f64>,
    deal_price_cny: Option<f64>,
    deal_price_source: String,
) -> PostGateRejection {
    // 与拒因口径保持一致：按预期利润率降序排序，确保留档与捞回使用的都是最优货源。
    let mut ranked: Vec<&EvaluatedCandidate> = evaluated
        .iter()
        .filter(|c| c.info.source.price > 0.0)
        .collect();
    ranked.sort_by(|a, b| {
        b.info
            .profit_margin
            .partial_cmp(&a.info.profit_margin)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    let best = ranked.first().copied().or_else(|| evaluated.first());
    let (reject_code, reject_reason) = match best.map(|c| &c.verdict) {
        Some(GateVerdict::Reject {
            reject_code,
            reason,
            ..
        }) => (reject_code.clone(), reason.clone()),
        _ => (
            "no_valid_source".to_string(),
            "全部候选货源均未通过成本与利润门槛".to_string(),
        ),
    };
    let best_sources = ranked
        .iter()
        .take(3)
        .map(|c| c.info.source.clone())
        .collect();
    PostGateRejection {
        reject_code,
        reject_reason,
        deal_price_rub,
        deal_price_cny,
        deal_price_source,
        breakeven_price_cny: best.and_then(|c| c.breakeven_price_cny),
        expected_profit_cny: best
            .map(|c| c.expected_profit_cny)
            .filter(|p| p.is_finite()),
        expected_margin_at_deal: best
            .map(|c| c.info.profit_margin)
            .filter(|m| m.is_finite() && *m > -1.0),
        hypothetical_margin: best.and_then(|c| c.hypothetical_margin),
        intl_shipping_cny: best
            .map(|c| c.info.intl_logistics)
            .filter(|v| v.is_finite() && *v > 0.0),
        evaluated_count: evaluated.len(),
        best_sources,
    }
}

#[allow(clippy::too_many_arguments)]
fn evaluate_v2_candidate(
    it: &collectors::RawOzonItem,
    sp: &SourceProduct,
    rank: usize,
    snapshot: &platform_spi::MarketSnapshot,
    deal: &selection_core::DealPriceResolution,
    ccr: f64,
    adr: f64,
    req: &SourceEvalRequest<'_>,
    logs: &mut Vec<String>,
) -> Option<EvaluatedCandidate> {
    let [weight, l, w, h] = SourcingService::effective_dims(
        [it.weight_kg, it.length_cm, it.width_cm, it.height_cm],
        [sp.weight_kg, sp.length_cm, sp.width_cm, sp.height_cm],
    );
    if sp.price <= 0.0 || weight <= 0.0 || l < 0.0 || w < 0.0 || h < 0.0 {
        return None;
    }

    let deal_rub = deal.effective_price.map(|m| m.to_f64()).unwrap_or(0.0);
    let intl_value_rub = deal_rub;
    let intl = SourcingService::compute_intl_logistics(
        req.provider,
        req.method,
        weight,
        l,
        w,
        h,
        intl_value_rub,
        logs,
    );
    let deal_rmb = if req.rate > 0.0 && deal_rub > 0.0 {
        deal_rub * req.rate
    } else {
        0.0
    };

    if let Some(reason) = SourcingService::source_mismatch_reason(it, sp, deal_rmb) {
        logs.push(format!(
            "[{}] [{}]非同款 ❎ 第{}条货源（{}）: {}",
            now_str(),
            sp.platform,
            rank,
            sp.spec,
            reason
        ));
        return Some(build_rejected_candidate(
            sp,
            [weight, l, w, h],
            intl,
            ccr,
            adr,
            GateVerdict::Reject {
                rule_id: "has_valid_source".to_string(),
                stage: GateStage::PostSource,
                reject_code: "no_valid_source".to_string(),
                reason,
            },
        ));
    }

    // 搜后用最终有效重量与尺寸复核履约红线，防列表页缺尺寸重量时让超重/超大件绕过门禁。
    let mut post_snapshot = snapshot.clone();
    post_snapshot.fulfillment.weight_g = Some((weight * 1000.0).round() as i64);
    if l > 0.0 {
        post_snapshot.fulfillment.length_mm = Some((l * 10.0).round() as i64);
    }
    if w > 0.0 {
        post_snapshot.fulfillment.width_mm = Some((w * 10.0).round() as i64);
    }
    if h > 0.0 {
        post_snapshot.fulfillment.height_mm = Some((h * 10.0).round() as i64);
    }
    let recheck_verdict = req.gate_engine.evaluate_fulfillment_recheck(
        req.policy,
        &GateContext {
            snapshot: &post_snapshot,
            deal,
            deal_price_cny: (deal_rmb > 0.0)
                .then(|| Money::from_f64_dp(deal_rmb, Currency::Cny, 2).ok())
                .flatten(),
            zero_source_breakeven_cny: None,
            post_source: None,
        },
    );
    if !recheck_verdict.is_pass() {
        return Some(build_rejected_candidate(
            sp,
            [weight, l, w, h],
            intl,
            ccr,
            adr,
            recheck_verdict,
        ));
    }

    // 已有重量却算得 0 运费（物流未配或算费失败）时严格硬拦截，严禁按 0 运费虚算高盈利放行。
    if !intl.is_finite() || intl <= 0.0 {
        let reason = format!(
            "国际运费计算为 ¥0（当前物流配置 {}/{} 未配置或算费失败，请检查「系统设置 → 物流默认」与「物流配置」）",
            req.provider, req.method
        );
        logs.push(format!("[{}] [选品门禁][搜后拦截] {}", now_str(), reason));
        return Some(build_rejected_candidate(
            sp,
            [weight, l, w, h],
            0.0,
            ccr,
            adr,
            GateVerdict::Reject {
                rule_id: "intl_logistics_required".to_string(),
                stage: GateStage::PostSource,
                reject_code: "intl_logistics_unavailable".to_string(),
                reason,
            },
        ));
    }

    let next_stress = crate::logistics_auto::next_tier_shipping_stress(
        req.provider,
        req.method,
        weight,
        l,
        w,
        h,
        intl_value_rub,
    );
    let domestic = if sp.freight_price > 0.0 {
        sp.freight_price
    } else {
        req.domestic
    };
    let cost = OzonCostContext {
        source_price: sp.price,
        domestic_logistics: domestic,
        intl_logistics: intl,
        agent_fee: req.agent,
        other_fee: req.other,
        packaging_fee: req.packaging_fee,
        category_commission_rate: ccr,
        ad_fee_rate: adr,
        withdrawal_fee_rate: config::withdrawal_fee_rate(),
        payment_processing_fee_rate: config::payment_processing_fee_rate(),
        return_reserve_rate: req.return_reserve_rate,
        fx_buffer_rate: req.fx_buffer_rate,
        vat_rate: req.vat_rate,
        target_margin: 0.0,
        rate: req.rate,
        include_ogl_electronic_fee: true,
        next_tier_intl_logistics: next_stress.as_ref().map(|s| s.next_freight),
    };

    let hyp_rub = if it.price > 0.0 { it.price } else { deal_rub };
    let dual = evaluate_dual_basis(deal, hyp_rub, &cost);
    let deal_cny = Money::from_f64_dp(dual.deal_price_cny.max(0.0), Currency::Cny, 2)
        .unwrap_or_else(|_| Money::zero(Currency::Cny));
    let be_val = if dual.primary_decision.breakeven_price.is_finite() {
        dual.primary_decision.breakeven_price.max(0.0)
    } else {
        9_999_999.0
    };
    let be_cny =
        Money::from_f64_dp(be_val, Currency::Cny, 2).unwrap_or_else(|_| Money::zero(Currency::Cny));
    let profit_cny = Money::from_f64_dp(dual.primary_profit_cny, Currency::Cny, 2)
        .unwrap_or_else(|_| Money::zero(Currency::Cny));
    let margin_dec = Decimal::from_f64_retain(dual.primary_decision.actual_margin)
        .unwrap_or(Decimal::ZERO)
        .round_dp(4);

    let post_metrics = build_post_source_metrics(
        deal_rub > 0.0 && req.rate > 0.0,
        deal_cny,
        be_cny,
        profit_cny,
        margin_dec,
        &dual,
    );
    let verdict = req.gate_engine.evaluate_stage(
        GateStage::PostSource,
        req.policy,
        &GateContext {
            snapshot: &post_snapshot,
            deal,
            deal_price_cny: (dual.deal_price_cny > 0.0).then_some(deal_cny),
            zero_source_breakeven_cny: None,
            post_source: Some(&post_metrics),
        },
    );
    let qualifies = verdict.is_pass();

    Some(EvaluatedCandidate {
        info: SourceProfitInfo {
            source: sp.clone(),
            weight,
            length: l,
            width: w,
            height: h,
            intl_logistics: intl,
            tail_logistics: 0.0,
            category_commission_rate: ccr,
            ad_fee_rate: adr,
            profit_margin: dual.primary_decision.actual_margin,
            qualifies,
        },
        expected_profit_cny: dual.primary_profit_cny,
        breakeven_price_cny: (dual.primary_decision.breakeven_price.is_finite()
            && dual.primary_decision.breakeven_price > 0.0)
            .then_some(dual.primary_decision.breakeven_price),
        hypothetical_margin: (dual.hypothetical_price_cny > 0.0)
            .then_some(dual.hypothetical_margin),
        verdict,
    })
}

fn build_rejected_candidate(
    sp: &SourceProduct,
    dims: [f64; 4],
    intl: f64,
    ccr: f64,
    adr: f64,
    verdict: GateVerdict,
) -> EvaluatedCandidate {
    EvaluatedCandidate {
        info: SourceProfitInfo {
            source: sp.clone(),
            weight: dims[0],
            length: dims[1],
            width: dims[2],
            height: dims[3],
            intl_logistics: intl,
            tail_logistics: 0.0,
            category_commission_rate: ccr,
            ad_fee_rate: adr,
            profit_margin: -1.0,
            qualifies: false,
        },
        expected_profit_cny: f64::NEG_INFINITY,
        breakeven_price_cny: None,
        hypothetical_margin: None,
        verdict,
    }
}

fn build_post_source_metrics(
    has_valid_source: bool,
    deal_price_cny: Money,
    breakeven_price_cny: Money,
    expected_profit_cny: Money,
    expected_margin: Decimal,
    dual: &crate::adapters::ozon_russia::DualBasisResult,
) -> PostSourceMetrics {
    let opt_dec = |v: Option<f64>| {
        v.filter(|x| x.is_finite())
            .and_then(Decimal::from_f64_retain)
            .map(|d| d.round_dp(4))
    };
    PostSourceMetrics {
        has_valid_source,
        deal_price_cny,
        breakeven_price_cny,
        expected_profit_cny,
        expected_margin,
        floor_price_5pct_cny: dual
            .floor_price_5pct_cny
            .and_then(|v| Money::from_f64_dp(v, Currency::Cny, 2).ok()),
        price_drop_8pct_margin: opt_dec(dual.price_drop_8pct_margin),
        next_shipping_tier_margin: opt_dec(dual.next_shipping_tier_margin),
        near_shipping_tier_boundary: dual.near_shipping_tier_boundary,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::adapters::ozon_russia::default_balanced_policy;
    use crate::collectors::{MaoziPanelData, MaoziPanelState, RawOzonItem};

    #[test]
    fn test_find_v2_blocks_id_144_and_ranks_profitable_sources() {
        let policy = default_balanced_policy();
        let gate_engine = GateEngine::with_builtins();
        let req = SourceEvalRequest {
            policy: &policy,
            gate_engine: &gate_engine,
            provider: "ogl",
            method: "auto",
            domestic: 10.0,
            agent: 0.0,
            other: 5.0,
            adr: 0.0088,
            rate: 430.0 / 5312.5,
            return_reserve_rate: 0.0,
            fx_buffer_rate: 0.0,
            packaging_fee: 0.0,
            vat_rate: config::vat_rate(),
        };

        // 1) id=144 在搜后门禁应被拦截（即使跳过搜前门禁也会被 PostSource 拦下）
        let red_ocean_item = RawOzonItem {
            sku: 144,
            title: "Q100 木质 3D 拼装模型".to_string(),
            price: 11391.0,
            follow_lowest: 3570.0,
            follow_sellers: 664,
            weight_kg: 2.3,
            maozi_panel_state: MaoziPanelState::Present,
            maozi: Some(MaoziPanelData {
                monthly_sales: 672,
                monthly_sales_rub: 3_570_000.0,
                seller_count: 664,
                rfbs_commission_rates: vec![0.175],
                ad_spend_ratio: 0.0088,
                weight_g: 2300.0,
                ..Default::default()
            }),
            ..Default::default()
        };
        let high_cost_src = SourceFindResult::Found(SourceProduct {
            moq: 1,
            stock: 20,
            product_name: "Q100 单规格测试商品".into(),
            platform: "1688".to_string(),
            price: 350.0,
            weight_kg: 2.3,
            freight_price: 10.0,
            ..Default::default()
        });
        let mut logs = Vec::new();
        let blocked = SourcingService::select_profitable_source_v2(
            &red_ocean_item,
            &[high_cost_src],
            &req,
            &mut logs,
        );
        let Err(rej) = blocked else {
            panic!("red_ocean_item should fail PostSource gate");
        };
        assert_eq!(rej.evaluated_count, 1, "应记录实际参与核算的货源条数");
        assert!(
            rej.expected_profit_cny.is_some_and(|p| p < 0.0),
            "应携带真实预期净利供搜后拦截日志展示: {:?}",
            rej.expected_profit_cny
        );

        // 2) 健康蓝海品有多个货源时按预期净利降序择优（50 元优于 80 元排在首位）
        let healthy_item = RawOzonItem {
            sku: 999001,
            title: "Q100 蓝海高毛利商品".to_string(),
            price: 6000.0,
            follow_lowest: 6000.0,
            follow_sellers: 8,
            weight_kg: 0.5,
            maozi_panel_state: MaoziPanelState::Present,
            maozi: Some(MaoziPanelData {
                monthly_sales: 60,
                monthly_sales_rub: 360_000.0, // deal_price = 6000 RUB ≈ ¥485.6
                seller_count: 8,
                rfbs_commission_rates: vec![0.12],
                ad_spend_ratio: 0.01,
                weight_g: 500.0,
                ..Default::default()
            }),
            ..Default::default()
        };
        let s_higher_cost = SourceFindResult::Found(SourceProduct {
            moq: 1,
            stock: 20,
            product_name: "Q100 单规格测试商品".into(),
            platform: "1688".to_string(),
            price: 80.0,
            weight_kg: 0.5,
            freight_price: 8.0,
            ..Default::default()
        });
        let s_cheaper = SourceFindResult::Found(SourceProduct {
            moq: 1,
            stock: 20,
            product_name: "Q100 单规格测试商品".into(),
            platform: "pdd".to_string(),
            price: 50.0,
            weight_kg: 0.5,
            freight_price: 5.0,
            ..Default::default()
        });
        let ok = SourcingService::select_profitable_source_v2(
            &healthy_item,
            &[s_higher_cost, s_cheaper],
            &req,
            &mut logs,
        )
        .expect("healthy item should pass PostSource gate");
        assert_eq!(ok.len(), 2);
        assert_eq!(ok[0].source.price, 50.0, "最优达标货源必须排首位");
        assert!(ok[0].qualifies && ok[0].profit_margin > ok[1].profit_margin);
    }

    #[test]
    fn test_find_v2_enforces_drop_stress_on_independent_blue_ocean_policy() {
        let policy =
            crate::adapters::ozon_russia::builtin_policy_by_id("ozon-independent-blue-ocean-v1")
                .expect("内置独立建卡蓝海策略应存在");
        let gate_engine = GateEngine::with_builtins();
        let req = SourceEvalRequest {
            policy: &policy,
            gate_engine: &gate_engine,
            provider: "ogl",
            method: "auto",
            domestic: 5.0,
            agent: 0.0,
            other: 0.0,
            adr: 0.02,
            rate: 0.08,
            return_reserve_rate: 0.0,
            fx_buffer_rate: 0.0,
            packaging_fee: 0.0,
            vat_rate: 0.1803,
        };
        // 成交价和最低跟卖价 1250 RUB = ¥100；0.3kg 命中 ogl_extra_small (¥2.9 + 0.3*¥24.7 = ¥10.31)；
        // 采购 ¥14 + 国内 ¥5 + OGL ¥10.31 + OGL电子服务费等费用后，满足 22% 净利率与 8% 降价压测 -> 通过；
        // 采购 ¥25 时净利率 25.66%，仍应通过；¥30 时为 20.66%，低于 22%。
        let item = RawOzonItem {
            sku: 888001,
            title: "Q100 Органайзер настольный".to_string(),
            price: 1250.0,
            follow_lowest: 1250.0,
            follow_sellers: 5,
            weight_kg: 0.3,
            maozi_panel_state: MaoziPanelState::Present,
            maozi: Some(MaoziPanelData {
                monthly_sales: 40,
                monthly_sales_rub: 50_000.0,
                seller_count: 5,
                rfbs_commission_rates: vec![0.12],
                ad_spend_ratio: 0.02,
                weight_g: 300.0,
                ..Default::default()
            }),
            ..Default::default()
        };
        let safe_src = SourceFindResult::Found(SourceProduct {
            moq: 1,
            stock: 20,
            product_name: "Q100 单规格测试商品".into(),
            platform: "1688".to_string(),
            price: 14.0,
            weight_kg: 0.3,
            freight_price: 5.0,
            ..Default::default()
        });
        let mut logs = Vec::new();
        let res = SourcingService::select_profitable_source_v2(&item, &[safe_src], &req, &mut logs);
        if let Err(err) = res {
            panic!("抗压足够的高毛利蓝海品应放行：{err:?}");
        }

        let mut thin = SourceProduct {
            moq: 1,
            stock: 20,
            product_name: "Q100 单规格测试商品".into(),
            platform: "1688".to_string(),
            price: 25.0,
            weight_kg: 0.3,
            freight_price: 5.0,
            ..Default::default()
        };
        let mid = SourcingService::select_profitable_source_v2(
            &item, &[SourceFindResult::Found(thin.clone())], &req, &mut logs,
        ).expect("采购价 25 应满足净利要求");
        assert!((mid[0].profit_margin - 0.2566).abs() < 0.001, "{:?}", mid[0].profit_margin);
        thin.price = 30.0;
        let Err(rejected) =
            SourcingService::select_profitable_source_v2(&item, &[SourceFindResult::Found(thin)], &req, &mut logs)
        else {
            panic!("高采购价在计入真实 OGL 运费后应被拦截");
        };
        assert!(matches!(
            rejected.reject_code.as_str(),
            "margin_below_target" | "drop_stress_failed"
        ));
    }

    #[test]
    fn test_find_v2_blocks_zero_intl_logistics_when_unconfigured_or_failed() {
        let policy = default_balanced_policy();
        let gate_engine = GateEngine::with_builtins();
        let item = RawOzonItem {
            sku: 888002,
            title: "Q100 Органайзер мини".to_string(),
            price: 4000.0,
            follow_lowest: 4000.0,
            follow_sellers: 5,
            weight_kg: 0.5,
            maozi_panel_state: MaoziPanelState::Present,
            maozi: Some(MaoziPanelData {
                monthly_sales: 40,
                monthly_sales_rub: 160_000.0,
                seller_count: 5,
                rfbs_commission_rates: vec![0.12],
                ad_spend_ratio: 0.02,
                weight_g: 500.0,
                ..Default::default()
            }),
            ..Default::default()
        };
        let src = SourceFindResult::Found(SourceProduct {
            moq: 1,
            stock: 20,
            product_name: "Q100 单规格测试商品".into(),
            platform: "1688".to_string(),
            price: 20.0,
            weight_kg: 0.5,
            freight_price: 5.0,
            ..Default::default()
        });

        for (provider, method) in [("", ""), ("ogl", "missing_method_id")] {
            let req = SourceEvalRequest {
                policy: &policy,
                gate_engine: &gate_engine,
                provider,
                method,
                domestic: 5.0,
                agent: 0.0,
                other: 0.0,
                adr: 0.02,
                rate: 0.08,
                return_reserve_rate: 0.0,
                fx_buffer_rate: 0.0,
                packaging_fee: 0.0,
                vat_rate: config::vat_rate(),
            };
            let mut logs = Vec::new();
            let Err(err) = SourcingService::select_profitable_source_v2(
                &item,
                std::slice::from_ref(&src),
                &req,
                &mut logs,
            ) else {
                panic!("物流未配置或算费失败按 0 运费时绝不可放行");
            };
            assert_eq!(err.reject_code, "intl_logistics_unavailable");
        }
    }

    #[test]
    fn test_find_v2_rechecks_overweight_and_oversize_after_sourcing() {
        let gate_engine = GateEngine::with_builtins();
        // 列表页无重量与尺寸（跳过搜前门禁），但货源/补齐后为 6.5kg / 53x48x91cm
        let item = RawOzonItem {
            sku: 888003,
            title: "Q100 Детское компьютерное кресло".to_string(),
            price: 3542.0,
            follow_lowest: 3542.0,
            follow_sellers: 5,
            weight_kg: 0.0,
            maozi_panel_state: MaoziPanelState::Present,
            maozi: Some(MaoziPanelData {
                monthly_sales: 50,
                monthly_sales_rub: 177_100.0,
                seller_count: 5,
                rfbs_commission_rates: vec![0.10],
                ad_spend_ratio: 0.05,
                ..Default::default()
            }),
            ..Default::default()
        };
        let oversized_src = SourceFindResult::Found(SourceProduct {
            moq: 1,
            stock: 20,
            product_name: "Q100 单规格测试商品".into(),
            platform: "1688".to_string(),
            price: 49.0,
            weight_kg: 6.5,
            length_cm: 53.0,
            width_cm: 48.0,
            height_cm: 91.0,
            freight_price: 16.0,
            ..Default::default()
        });

        for policy_id in ["ozon-balanced-v1", "ozon-independent-blue-ocean-v1"] {
            let policy = crate::adapters::ozon_russia::builtin_policy_by_id(policy_id)
                .expect("内置策略应存在");
            let req = SourceEvalRequest {
                policy: &policy,
                gate_engine: &gate_engine,
                provider: "ogl",
                method: "auto",
                domestic: 5.0,
                agent: 0.0,
                other: 0.0,
                adr: 0.05,
                rate: 0.08,
                return_reserve_rate: 0.0,
                fx_buffer_rate: 0.0,
                packaging_fee: 0.0,
                vat_rate: config::vat_rate(),
            };
            let mut logs = Vec::new();
            let Err(err) = SourcingService::select_profitable_source_v2(
                &item,
                std::slice::from_ref(&oversized_src),
                &req,
                &mut logs,
            ) else {
                panic!("搜后补齐 6.5kg/91cm 必须触发超重或超长拦截");
            };
            assert!(
                matches!(
                    err.reject_code.as_str(),
                    "overweight_item" | "oversize_side"
                ),
                "{policy_id} 应触发大件复核拦截，实际：{err:?}"
            );
        }
    }
}
