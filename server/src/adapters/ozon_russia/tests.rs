//! Ozon 俄罗斯 ACL 单元测试：3 份官方策略模板校验、翻译器测试与文档 id=144 案例回归。

use std::collections::BTreeMap;

use platform_spi::{
    CompetitionSignal, Currency, FeeEvalInput, FeeLineItem, MarketIntelProvider, Money,
    PlatformFeeEngine, PlatformId,
};
use rust_decimal::Decimal;
use selection_core::{
    resolve_deal_price, GateContext, GateEngine, GateStage, GateVerdict, PostSourceMetrics,
};
use serde_json::json;

use crate::collectors::{MaoziPanelData, MaoziPanelState, RawOzonItem};

use super::{
    builtin_policies, compute_zero_source_breakeven_cny, evaluate_dual_basis, resolve_task_policy,
    OzonCostContext, OzonMaoziTranslator, OzonRussiaFeeEngine,
};

#[test]
fn test_all_four_builtin_ozon_policies_validate_with_plugins() {
    let policies = builtin_policies().expect("内置 Ozon 策略加载与校验不应失败");
    assert_eq!(policies.len(), 4);
    let ids: Vec<&str> = policies.iter().map(|p| p.policy_id.as_str()).collect();
    assert_eq!(
        ids,
        vec![
            "ozon-conservative-v1",
            "ozon-balanced-v1",
            "ozon-aggressive-v1",
            "ozon-independent-blue-ocean-v1",
        ]
    );
    assert!(policies
        .iter()
        .all(|p| p.platform == PlatformId::Ozon && p.builtin));
}

#[test]
fn test_resolve_task_policy_snapshot_and_overrides_priority() {
    // 1) strategy_overrides 覆写平衡策略
    let task = json!({
        "policy_id": "ozon-balanced-v1",
        "strategy_overrides": "{\"min_profit_margin\":\"0.32\",\"max_competition_count\":50}",
        "custom_rules": "{\"require_cross_border_followable\":true}",
        "min_profit_margin": 0.30,
    });
    let resolved = resolve_task_policy(&task);
    assert_eq!(resolved.policy_id, "ozon-balanced-v1");
    let margin_val = resolved
        .gates
        .iter()
        .find(|g| g.id == "min_expected_margin")
        .and_then(|g| g.value.clone());
    assert_eq!(
        margin_val,
        Some(platform_spi::MetricValue::Decimal(Decimal::new(32, 2)))
    );
    assert!(resolved
        .gates
        .iter()
        .any(|g| g.id == "cross_border_followable" && g.enabled));

    // 2) policy_snapshot_json 优先级最高
    let mut custom_snap = resolved.clone();
    custom_snap.name = "任务冻结快照".to_string();
    let snap_task = json!({
        "policy_id": "ozon-aggressive-v1",
        "policy_snapshot_json": custom_snap.to_json_pretty().expect("serialize snapshot"),
    });
    let from_snap = resolve_task_policy(&snap_task);
    assert_eq!(from_snap.name, "任务冻结快照");
    assert_eq!(from_snap.policy_id, "ozon-balanced-v1");
}

/// 数据库往返后快照以 JSON 对象形态到达（db::to_json 自动解析 '{' 开头文本），
/// 必须同样被识别，否则运行时会静默退回内置模板，冻结快照形同虚设。
#[test]
fn test_resolve_task_policy_accepts_object_form_snapshot() {
    let mut custom = builtin_policies()
        .expect("内置策略应可解析")
        .into_iter()
        .find(|p| p.policy_id == "ozon-balanced-v1")
        .expect("均衡策略应存在");
    custom.name = "数据库往返快照".to_string();

    let task = json!({
        "policy_id": "ozon-aggressive-v1",
        "policy_snapshot_json": serde_json::to_value(&custom).expect("序列化快照")
    });
    let resolved = resolve_task_policy(&task);
    assert_eq!(resolved.name, "数据库往返快照");
    assert_eq!(resolved.policy_id, "ozon-balanced-v1");
}

#[test]
fn test_ozon_fee_engine_matches_profit_rs_single_source_of_truth() {
    let engine = OzonRussiaFeeEngine;
    let translator = OzonMaoziTranslator;
    assert_eq!(engine.platform(), PlatformId::Ozon);
    assert_eq!(translator.provider_id(), "maozi_erp");

    let mut variable_rates = BTreeMap::new();
    variable_rates.insert("commission".to_string(), Decimal::new(175, 3));
    variable_rates.insert("ad_fee".to_string(), Decimal::new(88, 4));
    variable_rates.insert("vat".to_string(), Decimal::new(1803, 4));
    variable_rates.insert("ogl_fee_disabled".to_string(), Decimal::ONE);

    let input = FeeEvalInput {
        platform: PlatformId::Ozon,
        site: "RU".to_string(),
        fulfillment_mode: "rfbs".to_string(),
        selling_price: Money::new(Decimal::from(430), Currency::Cny),
        purchase_cost: Money::new(Decimal::new(1836, 1), Currency::Cny),
        exchange_rate_to_settlement: Decimal::new(8094, 5),
        target_margin: Decimal::new(25, 2),
        selling_price_local: Some(Money::new(Decimal::new(531250, 2), Currency::Rub)),
        extra_fixed_costs: vec![
            FeeLineItem {
                code: "intl".to_string(),
                label: "国际运费".to_string(),
                amount: Money::new(Decimal::new(7254, 2), Currency::Cny),
            },
            FeeLineItem {
                code: "domestic".to_string(),
                label: "国内运费".to_string(),
                amount: Money::new(Decimal::from(10), Currency::Cny),
            },
            FeeLineItem {
                code: "other".to_string(),
                label: "其他费用".to_string(),
                amount: Money::new(Decimal::from(5), Currency::Cny),
            },
        ],
        variable_rates,
    };

    let breakdown = engine.evaluate(&input).expect("fee evaluation succeeds");
    assert!((breakdown.breakeven_price.to_f64() - 426.39).abs() < 0.05);
    assert!((breakdown.expected_profit.to_f64() - 2.30).abs() < 0.05);
    assert!(!breakdown.qualifies_target);
}

#[test]
fn test_doc_real_case_id_144_wooden_3d_puzzle_regression() {
    // 复现《选品数据问题排查与利润口径分析.md》真实案例 id=144（木质 3D 拼装模型）
    let rate = 430.0 / 5312.5; // 5312.50 ₽ ≈ ¥430.00，11391 ₽ ≈ ¥922.00
    let item = RawOzonItem {
        sku: 144,
        title: "木质 3D 拼装模型".to_string(),
        price: 11391.0,
        follow_lowest: 3570.0,
        follow_sellers: 664,
        weight_kg: 2.3,
        delivery_scope: "cross_border_cn".to_string(),
        has_cn_cross_border_seller: true,
        maozi_panel_state: MaoziPanelState::Present,
        maozi: Some(MaoziPanelData {
            monthly_sales: 672,
            monthly_sales_rub: 3_570_000.0,
            seller_count: 664,
            return_cancel_rate: 0.087,
            rfbs_commission_rates: vec![0.175],
            ad_spend_ratio: 0.0088,
            weight_g: 2300.0,
            ..Default::default()
        }),
        ..Default::default()
    };

    let snapshot = OzonMaoziTranslator::translate(&item);
    assert!(matches!(
        snapshot.competition,
        CompetitionSignal::FollowSell {
            seller_count: 664,
            ..
        }
    ));

    let policy = super::default_balanced_policy();
    let deal = resolve_deal_price(&snapshot, &policy.pricing_basis_chain);
    assert_eq!(deal.source.as_str(), "deal_price");
    let deal_rub = deal.effective_price.expect("deal_price exists").to_f64();
    assert!((deal_rub - 5312.50).abs() < 0.01);

    let cost = OzonCostContext {
        source_price: 183.6,
        domestic_logistics: 10.0,
        intl_logistics: 72.54,
        agent_fee: 0.0,
        other_fee: 5.0,
        packaging_fee: 0.0,
        category_commission_rate: 0.175,
        ad_fee_rate: 0.0088,
        withdrawal_fee_rate: 0.0,
        payment_processing_fee_rate: 0.0,
        return_reserve_rate: 0.0,
        fx_buffer_rate: 0.0,
        vat_rate: 0.1803,
        target_margin: 0.25,
        rate,
        include_ogl_electronic_fee: false,
        next_tier_intl_logistics: None,
    };

    // 1) 旧挂牌价口径幻觉：按 ¥922 卖出得 ~34% 利润率并误判达标
    let dual = evaluate_dual_basis(&deal, item.price, &cost);
    assert!((dual.deal_price_cny - 430.0).abs() < 0.05);
    assert!((dual.hypothetical_price_cny - 922.0).abs() < 0.5);
    assert!(
        (dual.hypothetical_margin - 0.3418).abs() < 0.01,
        "旧口径应得出约 34% 利润率，实际={}",
        dual.hypothetical_margin
    );

    // 2) 新路径 Stage 1 搜前门禁：跟卖 664 >= 80，直接拦截（省下 1688/PDD 图搜）
    let engine = GateEngine::with_builtins();
    let deal_cny = Money::from_f64_dp(dual.deal_price_cny, Currency::Cny, 2).expect("deal cny");
    let zero_be = compute_zero_source_breakeven_cny(deal_rub, &cost);
    let pre_verdict = engine.evaluate_stage(
        GateStage::PreSource,
        &policy,
        &GateContext {
            snapshot: &snapshot,
            deal: &deal,
            deal_price_cny: Some(deal_cny),
            zero_source_breakeven_cny: zero_be,
            post_source: None,
        },
    );
    assert!(
        matches!(pre_verdict, GateVerdict::Reject { ref reject_code, .. } if reject_code == "red_ocean_sellers"),
        "预期搜前拦截 red_ocean_sellers，实际={pre_verdict:?}"
    );

    // 3) 新路径 Stage 2 强测（文档裸公式 + 完整 OGL 费率口径均拦截）：
    assert!((dual.primary_decision.breakeven_price - 426.39).abs() < 0.1);
    assert!((dual.primary_decision.actual_margin - 0.00534).abs() < 0.002);

    let post_metrics = PostSourceMetrics {
        has_valid_source: true,
        deal_price_cny: deal_cny,
        breakeven_price_cny: Money::from_f64_dp(
            dual.primary_decision.breakeven_price,
            Currency::Cny,
            2,
        )
        .expect("be cny"),
        expected_profit_cny: Money::from_f64_dp(dual.primary_profit_cny, Currency::Cny, 2)
            .expect("profit cny"),
        expected_margin: Decimal::from_f64_retain(dual.primary_decision.actual_margin)
            .expect("margin decimal"),
        floor_price_5pct_cny: None,
        price_drop_8pct_margin: None,
        next_shipping_tier_margin: None,
        near_shipping_tier_boundary: false,
    };
    let post_verdict = engine.evaluate_stage(
        GateStage::PostSource,
        &policy,
        &GateContext {
            snapshot: &snapshot,
            deal: &deal,
            deal_price_cny: Some(deal_cny),
            zero_source_breakeven_cny: zero_be,
            post_source: Some(&post_metrics),
        },
    );
    assert!(
        matches!(
            post_verdict,
            GateVerdict::Reject { ref reject_code, .. }
            if reject_code == "red_ocean_price_squeeze" || reject_code == "margin_below_target"
        ),
        "预期搜后门禁精准拦截红海挤压或低利润，实际={post_verdict:?}"
    );

    // 4) 加上真实 OGL 电子服务费后，盈亏平衡价进一步升至 ~¥440 导致直接亏损（below_breakeven）
    let mut cost_with_ogl = cost;
    cost_with_ogl.include_ogl_electronic_fee = true;
    let dual_ogl = evaluate_dual_basis(&deal, item.price, &cost_with_ogl);
    assert!(dual_ogl.primary_decision.breakeven_price > 439.0);
    assert!(dual_ogl.primary_decision.actual_margin < 0.0);
}

#[test]
fn test_from_product_row_aligns_secondary_scoring_fields() {
    let product = json!({
        "sku": 4242,
        "title": "入库商品",
        "collection_price": 100.0,
        "old_price": 150.0,
        "length_cm": 20.0,
        "width_cm": 10.0,
        "height_cm": 5.0,
        "promotion_days": 12,
        "card_add_to_cart_rate": 0.08,
        "search_add_to_cart_rate": 0.03,
        "display_conversion_rate": 0.05,
    });
    let snap = OzonMaoziTranslator::from_product_row(&product);
    assert_eq!(
        snap.pricing_signals.discount_depth_pct,
        Some(Decimal::new(3333, 4))
    );
    assert_eq!(snap.fulfillment.length_mm, Some(200));
    assert_eq!(snap.fulfillment.width_mm, Some(100));
    assert_eq!(snap.fulfillment.height_mm, Some(50));
    assert_eq!(snap.risk.promotion_days, Some(12));
    assert_eq!(snap.risk.add_to_cart_rate, Some(Decimal::new(8, 2)));
    assert_eq!(snap.risk.conversion_rate, Some(Decimal::new(5, 2)));
}

#[test]
fn test_translator_pack_qty_density_hygiene_and_stress_metrics() {
    use super::translator::extract_pack_qty;
    use platform_spi::MetricValue;

    assert_eq!(extract_pack_qty("Набор крючков 6 шт для кухни"), 6);
    assert_eq!(extract_pack_qty("Органайзер 10件装 加厚款"), 10);
    assert_eq!(extract_pack_qty("USB кабель 2шт x5"), 5);
    assert_eq!(extract_pack_qty("Чайник электрический M10"), 1);

    let product = json!({
        "sku": 9001,
        "title": "Набор контейнеров 6 шт",
        "collection_price": 1200.0,
        "weight_kg": 0.01,
        "length_cm": 30.0,
        "width_cm": 20.0,
        "height_cm": 10.0,
        "monthly_sales": 30,
        "monthly_sales_rub": 36000.0,
        "follow_lowest_price": 600.0,
        "follow_offers_json": json!([
            { "price": 1100.0, "scope": "cross_border" },
            { "price": 1150.0, "scope": "cross_border" },
            { "price": 1200.0, "scope": "local" }
        ]).to_string(),
    });
    let snap = OzonMaoziTranslator::from_product_row(&product);
    assert_eq!(
        snap.metrics.get("volumetric_divisor"),
        Some(&MetricValue::Int(12000))
    );
    assert_eq!(snap.metrics.get("pack_qty"), Some(&MetricValue::Int(6)));
    assert_eq!(
        snap.metrics.get("density_anomaly"),
        Some(&MetricValue::Bool(true))
    );
    assert!(snap.metrics.contains_key("price_war_ratio"));
    assert!(snap.metrics.contains_key("local_seller_ratio"));

    let warnings = OzonMaoziTranslator::data_hygiene_warnings(&snap);
    assert!(warnings.iter().any(|w| w.contains("6 件装")));
    assert!(warnings.iter().any(|w| w.contains("表观密度异常")));
}

#[test]
fn test_independent_blue_ocean_policy_l1_l2_gates_and_stress() {
    let policy = super::builtin_policy_by_id("ozon-independent-blue-ocean-v1")
        .expect("内置独立建卡蓝海策略应存在");
    let engine = GateEngine::with_builtins();

    // L1 搜前：大尺寸超 600mm 应被拦在 oversize_side
    let mut snap = OzonMaoziTranslator::from_product_row(&json!({
        "sku": 7001,
        "title": "Полка настенная",
        "collection_price": 1800.0,
        "weight_kg": 1.2,
        "length_cm": 65.0,
        "width_cm": 20.0,
        "height_cm": 10.0,
        "monthly_sales": 30,
        "monthly_sales_rub": 54000.0,
        "follow_seller_count": 10,
        "return_cancel_rate": 0.05,
    }));
    snap.metrics.insert(
        "risk_keyword_hit".to_string(),
        platform_spi::MetricValue::Bool(false),
    );
    let deal = resolve_deal_price(&snap, &policy.pricing_basis_chain);
    let deal_cny = Money::new(Decimal::from(150), Currency::Cny);
    let pre = engine.evaluate_stage(
        GateStage::PreSource,
        &policy,
        &GateContext {
            snapshot: &snap,
            deal: &deal,
            deal_price_cny: Some(deal_cny),
            zero_source_breakeven_cny: Some(Money::new(Decimal::from(50), Currency::Cny)),
            post_source: None,
        },
    );
    assert!(
        matches!(pre, GateVerdict::Reject { ref reject_code, .. } if reject_code == "oversize_side"),
        "超 600mm 边长应在搜前被拦：{pre:?}"
    );

    // 缩小尺寸后通过搜前，进搜后验证降价 8% 抗压拦截
    snap.fulfillment.length_mm = Some(250);
    let pre_ok = engine.evaluate_stage(
        GateStage::PreSource,
        &policy,
        &GateContext {
            snapshot: &snap,
            deal: &deal,
            deal_price_cny: Some(deal_cny),
            zero_source_breakeven_cny: Some(Money::new(Decimal::from(50), Currency::Cny)),
            post_source: None,
        },
    );
    assert!(pre_ok.is_pass(), "合规蓝海品应通过 L1 搜前门禁：{pre_ok:?}");

    let post_fail = engine.evaluate_stage(
        GateStage::PostSource,
        &policy,
        &GateContext {
            snapshot: &snap,
            deal: &deal,
            deal_price_cny: Some(deal_cny),
            zero_source_breakeven_cny: None,
            post_source: Some(&PostSourceMetrics {
                has_valid_source: true,
                deal_price_cny: deal_cny,
                breakeven_price_cny: Money::new(Decimal::from(115), Currency::Cny),
                expected_profit_cny: Money::new(Decimal::from(36), Currency::Cny),
                expected_margin: Decimal::new(24, 2),
                floor_price_5pct_cny: Some(Money::new(Decimal::from(122), Currency::Cny)),
                price_drop_8pct_margin: Some(Decimal::new(5, 2)),
                next_shipping_tier_margin: None,
                near_shipping_tier_boundary: false,
            }),
        },
    );
    assert!(
        matches!(post_fail, GateVerdict::Reject { ref reject_code, .. } if reject_code == "drop_stress_failed"),
        "降价 8% 后净利率跌破 8% 应触发 drop_stress_failed：{post_fail:?}"
    );
}

#[test]
fn test_all_four_policies_reject_negative_monthly_turnover() {
    let policies = builtin_policies().expect("内置 4 份策略应可加载");
    let engine = GateEngine::with_builtins();

    let eval_with_turnover = |policy: &selection_core::SelectionPolicy, turnover: f64| {
        let mut item = RawOzonItem {
            sku: 7002,
            title: "Органайзер".to_string(),
            price: 2500.0,
            follow_sellers: 5,
            weight_kg: 0.6,
            maozi_panel_state: MaoziPanelState::Present,
            maozi: Some(MaoziPanelData {
                monthly_sales: 45,
                monthly_sales_rub: 112_500.0,
                monthly_turnover_pct: turnover,
                seller_count: 5,
                return_cancel_rate: 0.04,
                rfbs_commission_rates: vec![0.12],
                ad_spend_ratio: 0.03,
                weight_g: 600.0,
                ..Default::default()
            }),
            ..Default::default()
        };
        item.length_cm = 20.0;
        item.width_cm = 15.0;
        item.height_cm = 10.0;
        let mut snap = OzonMaoziTranslator::translate(&item);
        snap.metrics.insert(
            "risk_keyword_hit".to_string(),
            platform_spi::MetricValue::Bool(false),
        );
        let deal = resolve_deal_price(&snap, &policy.pricing_basis_chain);
        engine.evaluate_stage(
            GateStage::PreSource,
            policy,
            &GateContext {
                snapshot: &snap,
                deal: &deal,
                deal_price_cny: Some(Money::new(Decimal::from(200), Currency::Cny)),
                zero_source_breakeven_cny: Some(Money::new(Decimal::from(60), Currency::Cny)),
                post_source: None,
            },
        )
    };

    for policy in &policies {
        for neg in [-0.036, -0.57] {
            let v = eval_with_turnover(policy, neg);
            assert!(
                matches!(
                    v,
                    GateVerdict::Reject {
                        ref reject_code,
                        ..
                    } if reject_code == "negative_monthly_turnover"
                ),
                "{} 必须拦截负月周转 {neg}，实际：{v:?}",
                policy.policy_id
            );
        }
        for ok_val in [0.0, 0.05] {
            let v = eval_with_turnover(policy, ok_val);
            assert!(
                v.is_pass(),
                "{} 对周转 {ok_val}（缺失/正向）应放行：{v:?}",
                policy.policy_id
            );
        }
    }
}
