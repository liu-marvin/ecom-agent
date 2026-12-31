//! 定价 / 利润 / 运费计算（深模块）。
//!
//! 从 `sourcing_service` 拆出的纯计算职责：只读入参（任务 / 商品 / 货源 / 物流配置 / 费率），
//! 不产生 DB 副作用，可独立单测。采购编排、入库落库仍留在 `sourcing_service`。
//!
//! 这些函数以 `impl SourcingService` 形式存在，仅为复用既有调用方 `Self::` / `SourcingService::`
//! 写法、避免改动采集与入库主链路的调用点；它们本身是无状态的纯计算。
//!
//! 实现拆分：3 个派生结果 struct + 入库定价 `compute_insert_pricing` / `rate_valid` 留在本门面层；
//! 物流 / 佣金 / 利润判定方法见 `methods` 子模块（固有 `impl` 块可跨文件拆分）。

use crate::application::f;
use crate::application::sourcing_service::SourcingService;
use crate::collectors;
use crate::config;
use crate::profit;
use crate::source_collector::SourceProduct;
use serde_json::Value;

mod methods;

/// 跟卖不能以挂牌价、成交均价或推算值冒充可竞争报价。
pub(crate) fn lowest(it: &collectors::RawOzonItem) -> Option<f64> {
    super::offer_stats::competitive_quote(&it.follow_offers, it.follow_lowest, it.price)
}

pub(crate) fn follow_deal(it: &collectors::RawOzonItem) -> selection_core::DealPriceResolution {
    use platform_spi::{Currency, Money};
    use selection_core::DealPriceSource;
    let price = lowest(it).and_then(|p| Money::from_f64_dp(p, Currency::Rub, 2).ok());
    selection_core::DealPriceResolution {
        effective_price: price,
        raw_deal_price: None,
        anomaly: None,
        source: if price.is_some() {
            DealPriceSource::FollowLowest
        } else {
            DealPriceSource::Unavailable
        },
        note: "按主商品价与最低跟卖价取低，缺跟卖价不回退".into(),
    }
}

/// `insert_product` 的定价 / 派生上下文（纯计算，无 DB 副作用）。
///
/// 从 667 行的 `insert_product` 中抽出，目的：让「定价口径」成为一个可单测的深模块
/// （接口小、职责单一），主函数只保留「去重 → 定价 → 字段映射 → 落库」的可读主干。
/// 字段即下游映射真正用到的全部派生值，不多不少。
#[derive(Debug, Clone, Default)]
pub struct InsertPricing {
    /// 任务定价基准（"collection_price" / "deal_price" / 跟卖价等），原样回填到商品行。
    pub price_basis: String,
    /// 其他费用率，原样回填到商品行。
    pub other: f64,
    /// 货源采购价。
    pub source_price: f64,
    /// 货源运费。
    pub source_freight_price: f64,
    /// 建议售价（人民币）：有市场基准时即天花板价，无基准时为 0（待人工填写）。
    pub my_price: f64,
    /// 按实际售价正算的销售毛利率（不再是固定的门槛值）。
    pub margin: f64,
    /// 竞品（跟卖最低价）在当前成本结构下的利润，用于比价展示。
    pub competitor_profit: f64,
    /// 货源状态："complete" / "partial" / 采集侧判定值。
    pub source_status: &'static str,
    /// 定价决策类型。
    pub pricing_decision: String,
    /// 定价预警信息（JSON 数组）。
    pub pricing_warnings: String,
    /// 盈亏平衡价。
    pub breakeven_price: f64,
    /// 销售平台标识。
    pub platform: String,
    /// 真实成交价（站点本币 RUB）。
    pub deal_price_rub: Option<f64>,
    /// 真实成交价（人民币 CNY）。
    pub deal_price_cny: Option<f64>,
    /// 真实成交价来源/降级标记。
    pub deal_price_source: String,
    /// 对照假设售价（@挂牌基准，人民币）。
    pub hypothetical_price_cny: Option<f64>,
    /// 对照假设利润（@挂牌基准，人民币）。
    pub hypothetical_profit_cny: Option<f64>,
    /// 对照假设利润率（@挂牌基准）。
    pub hypothetical_margin: Option<f64>,
}

/// 利润判定决策（单商品即时链路）。
pub struct ProfitDecision {
    /// 是否达标（应入库）：利润率达标，或「无跟卖数据（basis_rmb<=0）」纳入人工判断。
    pub qualifies: bool,
    /// 实际利润率（用于日志；basis_rmb<=0 时记为 1.0 表示「纳人工」）。
    pub margin: f64,
}

/// 重算后的门槛复核结果（主理人终裁③）。
pub(crate) struct RecomputeMarginGuard {
    /// 是否允许用重算值覆盖 DB 现值。
    pub(crate) apply: bool,
    /// 最终写入 `collected_products.profit_margin` 的值。
    pub(crate) margin: f64,
}

/// 单条货源的利润计算结果与元数据。
///
/// 用于 `select_profitable_source` 批量返回全部候选货源（含达标与未达标），
/// 便于调用方一次性入库 `product_sources` 并在前端展示各货源利润率。
pub struct SourceProfitInfo {
    /// 原始货源数据。
    pub source: SourceProduct,
    /// 生效重量（kg）。
    pub weight: f64,
    /// 生效长度（cm）。
    pub length: f64,
    /// 生效宽度（cm）。
    pub width: f64,
    /// 生效高度（cm）。
    pub height: f64,
    /// 国际运费（元）。
    pub intl_logistics: f64,
    /// 尾程运费（元）。
    pub tail_logistics: f64,
    /// 类目佣金率。
    pub category_commission_rate: f64,
    /// 广告费率。
    pub ad_fee_rate: f64,
    /// 实际利润率。
    pub profit_margin: f64,
    /// 是否达到任务设定的最低利润率。
    pub qualifies: bool,
}

impl SourcingService {
    /// 计算入库所需的定价与派生字段。
    ///
    /// 纯计算：只读 `task` / `it` / `source` 与传入的物流、费率、汇率，不做任何 DB 读写，
    /// 因此可直接单测（见 `tests_sourcing_service.rs`）。
    /// 定价口径：售价取任务「核价方式」解析出的市场基准价（卢布 × 汇率），
    /// 与门槛判定、实时核价、货源重算共用 `resolve_basis_rub_for_item`；
    /// `min_profit_margin` 仅作准入线；无市场基准时回退按门槛利润率反推成本定价。
    pub(crate) fn compute_insert_pricing(
        task: &Value,
        it: &collectors::RawOzonItem,
        source: Option<&SourceProduct>,
        eff_weight: f64,
        eff_l: f64,
        eff_w: f64,
        eff_h: f64,
        intl: f64,
        _tail: f64, // OGL 官方费率已含尾程，保留参数兼容性但不使用
        ccr: f64,
        adr: f64,
        rate: f64,
    ) -> InsertPricing {
        let price_basis = if source.is_some() {
            "follow_lowest".to_string()
        } else {
            task.get("price_basis")
                .and_then(|v| v.as_str())
                .unwrap_or("collection_price")
                .to_string()
        };
        // 货源运费优先于任务默认值，与 evaluate_one_source 的成本口径保持一致。
        let domestic = source
            .filter(|s| s.freight_price > 0.0)
            .map(|s| s.freight_price)
            .unwrap_or_else(|| f(task, "domestic_logistics"));
        let agent = f(task, "agent_fee");
        let other = f(task, "other_fee");
        let tm = f(task, "min_profit_margin");

        let source_price = source.map(|s| s.price).unwrap_or(0.0);
        let source_freight_price = source.map(|s| s.freight_price).unwrap_or(0.0);

        // 与门槛判定 / 实时核价 / 货源重算共用同一解析：首采入库价不再恒按
        // (采集价+跟卖最低价)/2，避免打开核价弹窗时售价突然跳变。
        // 首采只有面板聚合跟卖值，没有逐卖家报价分布，统计口径会自动回退平均天花板。
        let pricing_scope = task
            .get("pricing_scope")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        let (ceiling_rub, basis_st) =
            Self::resolve_basis_rub_for_item(it, &price_basis, pricing_scope);
        // 日志级别/精确串/kv 结构按裁决 G 冻结：把 WARN 降级会让 34→0、225→259，
        // 259 合并判据失效。文案语义澄清见报告「已知问题」，文案治理属 O11 / 批次 1。
        if basis_st.fallback && price_basis != "follow_lowest" {
            log::warn!(
                "[定价] sku={} 核价方式 {} 无跟卖报价分布，回退平均天花板 {:.2}₽",
                it.sku,
                price_basis,
                ceiling_rub
            );
        }
        let ceiling_rmb = if Self::rate_valid(rate) && ceiling_rub > 0.0 {
            ceiling_rub * rate
        } else {
            0.0
        };

        // OGL 电子服务费（卢布/单）：min(200, max(15, 货件价值 × 2%))，按汇率折算为人民币计入固定成本
        // 货件价值取核价天花板价（卢布），即预期售价
        let ogl_electronic_fee_rub = if rate > 0.0 && ceiling_rub > 0.0 {
            profit::calc_ogl_electronic_service_fee_rub(ceiling_rub) * rate
        } else {
            0.0
        };

        let input = profit::PricingInput {
            source_price,
            domestic_logistics: domestic,
            intl_logistics: intl, // OGL 官方费率已含尾程，不再叠加 tail
            agent_fee: agent,
            other_fee: other,
            return_reserve_rate: f(task, "return_reserve_rate"),
            fx_buffer_rate: f(task, "fx_buffer_rate"),
            packaging_fee: f(task, "packaging_fee"),
            ogl_electronic_service_fee_rub: ogl_electronic_fee_rub,
            category_commission_rate: ccr,
            ad_fee_rate: adr,
            target_margin: tm,
            withdrawal_fee_rate: config::withdrawal_fee_rate(),
            payment_processing_fee_rate: config::payment_processing_fee_rate(),
            vat_rate: crate::application::task_vat_rate(task),
        };

        let decision = profit::decide_pricing(ceiling_rmb, &input);
        if decision.decision == profit::DecisionType::NoCeilingNeedsReview {
            log::warn!(
                "[定价] sku={} 缺市场基准价或汇率，需人工决策，盈亏平衡价={:.2}",
                it.sku,
                decision.breakeven_price
            );
        }
        let my_price = decision.my_price;
        let margin = decision.actual_margin;

        // 竞品利润仍按「跟卖最低价优先，否则采集价」反算，仅用于比价展示；
        // 与上面的定价天花板是两条独立口径，勿混用。
        let competitor_ref_rmb =
            profit::competitor_reference_rmb(it.price, lowest(it).unwrap_or_default(), rate);
        let competitor_profit = profit::competitor_profit_at(competitor_ref_rmb, &input);

        // 货源状态：有来源且关键字段齐全 → complete，否则 partial；无来源沿用 item 判定。
        let source_status =
            Self::resolve_insert_source_status(source, it, [eff_weight, eff_l, eff_w, eff_h]);

        InsertPricing {
            price_basis,
            other,
            source_price,
            source_freight_price,
            my_price,
            margin,
            competitor_profit,
            source_status,
            pricing_decision: decision.decision.as_str().to_string(),
            pricing_warnings: serde_json::to_string(&decision.warnings)
                .unwrap_or_else(|_| "[]".to_string()),
            breakeven_price: decision.breakeven_price,
            platform: "ozon".to_string(),
            ..Default::default()
        }
    }

    /// 选品 v2 入库定价（`enable_ai=true`）：主口径采用最低跟卖价，同时产出 `@挂牌基准` 假设对照。
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn compute_insert_pricing_v2(
        task: &Value,
        it: &collectors::RawOzonItem,
        source: Option<&SourceProduct>,
        eff_weight: f64,
        eff_l: f64,
        eff_w: f64,
        eff_h: f64,
        intl: f64,
        ccr: f64,
        adr: f64,
        rate: f64,
        policy: &selection_core::SelectionPolicy,
    ) -> InsertPricing {
        use crate::adapters::ozon_russia::{evaluate_dual_basis, OzonCostContext};
        use crate::application::{round2, round4};

        let domestic = source
            .filter(|s| s.freight_price > 0.0)
            .map(|s| s.freight_price)
            .unwrap_or_else(|| f(task, "domestic_logistics"));
        let agent = f(task, "agent_fee");
        let other = f(task, "other_fee");
        let source_price = source.map(|s| s.price).unwrap_or(0.0);
        let source_freight_price = source.map(|s| s.freight_price).unwrap_or(0.0);
        let target_margin =
            extract_policy_min_margin(policy).unwrap_or_else(|| f(task, "min_profit_margin"));

        let deal = follow_deal(it);
        let hypothetical_rub = if it.price > 0.0 {
            it.price
        } else {
            let task_basis = task
                .get("price_basis")
                .and_then(|v| v.as_str())
                .unwrap_or("collection_price");
            let pricing_scope = task
                .get("pricing_scope")
                .and_then(|v| v.as_str())
                .unwrap_or("cross_border");
            Self::resolve_basis_rub_for_item(it, task_basis, pricing_scope).0
        };

        let cost = OzonCostContext {
            source_price,
            domestic_logistics: domestic,
            intl_logistics: intl,
            agent_fee: agent,
            other_fee: other,
            packaging_fee: f(task, "packaging_fee"),
            category_commission_rate: ccr,
            ad_fee_rate: adr,
            withdrawal_fee_rate: config::withdrawal_fee_rate(),
            payment_processing_fee_rate: config::payment_processing_fee_rate(),
            return_reserve_rate: f(task, "return_reserve_rate"),
            fx_buffer_rate: f(task, "fx_buffer_rate"),
            vat_rate: crate::application::task_vat_rate(task),
            target_margin,
            rate,
            include_ogl_electronic_fee: true,
            next_tier_intl_logistics: None,
        };
        let dual = evaluate_dual_basis(&deal, hypothetical_rub, &cost);
        let competitor_ref_rmb =
            profit::competitor_reference_rmb(it.price, lowest(it).unwrap_or_default(), rate);
        let competitor_profit =
            profit::competitor_profit_at(competitor_ref_rmb, &dual.primary_input);
        let source_status =
            Self::resolve_insert_source_status(source, it, [eff_weight, eff_l, eff_w, eff_h]);
        let has_hyp = dual.hypothetical_price_cny > 0.0;

        InsertPricing {
            price_basis: "follow_lowest".to_string(),
            other,
            source_price,
            source_freight_price,
            my_price: dual.primary_decision.my_price,
            margin: dual.primary_decision.actual_margin,
            competitor_profit,
            source_status,
            pricing_decision: dual.primary_decision.decision.as_str().to_string(),
            pricing_warnings: serde_json::to_string(&dual.primary_decision.warnings)
                .unwrap_or_else(|_| "[]".to_string()),
            breakeven_price: if dual.primary_decision.breakeven_price.is_finite() {
                dual.primary_decision.breakeven_price
            } else {
                0.0
            },
            platform: "ozon".to_string(),
            deal_price_rub: (dual.deal_basis_rub > 0.0).then_some(round2(dual.deal_basis_rub)),
            deal_price_cny: (dual.deal_price_cny > 0.0).then_some(round2(dual.deal_price_cny)),
            deal_price_source: dual.deal_price_source,
            hypothetical_price_cny: has_hyp.then_some(round2(dual.hypothetical_price_cny)),
            hypothetical_profit_cny: has_hyp.then_some(round2(dual.hypothetical_profit_cny)),
            hypothetical_margin: has_hyp.then_some(round4(dual.hypothetical_margin)),
        }
    }

    /// 入库货源状态判定（纯函数，从主流程拆出以控制函数体积）。
    fn resolve_insert_source_status(
        source: Option<&SourceProduct>,
        it: &collectors::RawOzonItem,
        dims: [f64; 4],
    ) -> &'static str {
        match source {
            Some(s)
                if s.price > 0.0
                    && dims[0] > 0.0
                    && dims[1] > 0.0
                    && dims[2] > 0.0
                    && dims[3] > 0.0 =>
            {
                "complete"
            }
            Some(_) => "partial",
            None => it.resolve_source_status().as_str(),
        }
    }

    /// 重算后复核 `min_profit_margin`（主理人终裁③，纯函数便于单测）。
    ///
    /// 重算值达标 → 允许覆盖；低于门槛 → `apply=false` 且返回覆盖前 DB 现值，由调用方
    /// 落「打标 + 告警 + 不覆盖 + 不删除已入库行」。禁止靠删数据把破门槛行数清零。
    /// 注：`decision_profit_margin` 是 collected_products 行的现值（入库/上一轮重算值），
    /// 非判定链 `ProfitDecision.margin`；真判定值只在判定链上下文可得，本函数不伪造。
    pub(crate) fn guard_recomputed_margin(
        decision_profit_margin: f64,
        recomputed_margin: f64,
        min_pm: f64,
    ) -> RecomputeMarginGuard {
        if recomputed_margin >= min_pm {
            RecomputeMarginGuard {
                apply: true,
                margin: recomputed_margin,
            }
        } else {
            RecomputeMarginGuard {
                apply: false,
                margin: decision_profit_margin,
            }
        }
    }

    /// 汇率有效性（纯函数，可单测 B-7）：`rate <= 0` 视为无效，利润判定将按 0 处理，
    /// 避免「全部合格」误判。
    pub fn rate_valid(rate: f64) -> bool {
        rate > 0.0
    }
}

/// 从策略包 `PostSource` 规则提取最低预期利润率要求（供费用/决策提示同步门槛）。
pub(crate) fn extract_policy_min_margin(policy: &selection_core::SelectionPolicy) -> Option<f64> {
    use rust_decimal::prelude::ToPrimitive;
    policy.gates.iter().find_map(|g| {
        if !g.enabled || g.metric.as_deref() != Some("post.expected_margin") {
            return None;
        }
        match &g.value {
            Some(platform_spi::MetricValue::Decimal(d)) => d.to_f64(),
            _ => None,
        }
    })
}
