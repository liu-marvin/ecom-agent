//! 两段门禁引擎与内置插件的单元测试（覆盖搜前/搜后全拦截路径与放行场景）。

use std::collections::BTreeMap;

use platform_spi::{
    CompetitionSignal, Currency, DemandSignal, FulfillmentSignal, MarketSnapshot, MetricValue,
    Money, PlatformId, PricingSignals, RiskSignal,
};
use rust_decimal::Decimal;

use crate::deal_price::{resolve_deal_price, DealPriceResolution};
use crate::policy::{GateOp, GateRuleSpec, GateStage, SelectionPolicy};

use super::{GateContext, GateEngine, GateVerdict, PostSourceMetrics};

fn make_snapshot(
    sales: i64,
    sellers: i64,
    ret_rate: Option<Decimal>,
    cb_ok: bool,
) -> MarketSnapshot {
    MarketSnapshot {
        platform: PlatformId::Ozon,
        site: "RU".to_string(),
        item_id: "144".to_string(),
        intel_provider: "test".to_string(),
        title: "测试商品".to_string(),
        category_ref: "家居".to_string(),
        listing_price: Money::new(Decimal::from(11391), Currency::Rub),
        demand: DemandSignal {
            monthly_sales: sales,
            monthly_sales_revenue: Some(Money::new(Decimal::from(3_570_000), Currency::Rub)),
            turnover_pct: None,
            card_views: None,
            search_views: None,
            shelf_days: None,
        },
        pricing_signals: PricingSignals {
            observed_deal_price: None,
            cross_border_p25: None,
            follow_lowest: None,
            follow_p50: None,
            discount_depth_pct: None,
        },
        competition: CompetitionSignal::FollowSell {
            seller_count: sellers,
            cross_border_ratio: None,
            cross_border_followable: cb_ok,
        },
        fulfillment: FulfillmentSignal {
            weight_g: Some(2300),
            length_mm: None,
            width_mm: None,
            height_mm: None,
            fulfillment_mode: "rfbs".to_string(),
            delivery_scope: "cross_border_cn".to_string(),
        },
        risk: RiskSignal {
            return_cancel_rate: ret_rate,
            ad_spend_ratio: None,
            promotion_days: None,
            add_to_cart_rate: None,
            conversion_rate: None,
            rating: None,
            review_count: None,
        },
        metrics: BTreeMap::new(),
    }
}

fn balanced_test_policy(enable_cb: bool) -> SelectionPolicy {
    let raw = r#"{
      "schema_version": "1.0",
      "policy_id": "balanced-v1",
      "name": "均衡模板",
      "platform": "ozon",
      "builtin": true,
      "pricing_basis_chain": ["deal_price", "cross_border_p25", "listing_price"],
      "gates": [
        { "id": "min_sales", "stage": "pre_source", "enabled": true, "metric": "demand.monthly_sales", "op": "gte", "value": { "type": "int", "value": 20 }, "reject_code": "low_monthly_sales", "reason_template": "月销量低于下限" },
        { "id": "red_ocean_sellers", "stage": "pre_source", "enabled": true, "metric": "competition.count", "op": "lt", "value": { "type": "int", "value": 80 }, "reject_code": "red_ocean_sellers", "reason_template": "跟卖过多" },
        { "id": "high_return_rate", "stage": "pre_source", "enabled": true, "metric": "risk.return_cancel_rate", "op": "lte", "value": { "type": "decimal", "value": "0.15" }, "reject_code": "high_return_rate", "reason_template": "退货率过高" },
        { "id": "zero_source_floor", "stage": "pre_source", "enabled": true, "plugin": "zero_source_breakeven_floor", "reject_code": "zero_source_unprofitable", "reason_template": "零采购亏本" },
        { "id": "cross_border_followable", "stage": "pre_source", "enabled": false, "plugin": "cross_border_followable_gate", "reject_code": "not_cross_border_followable", "reason_template": "不可跨境跟卖" },
        { "id": "has_valid_source", "stage": "post_source", "enabled": true, "metric": "post.has_valid_source", "op": "eq", "value": { "type": "bool", "value": true }, "reject_code": "no_valid_source", "reason_template": "无有效货源" },
        { "id": "above_breakeven", "stage": "post_source", "enabled": true, "metric": "post.above_breakeven", "op": "eq", "value": { "type": "bool", "value": true }, "reject_code": "below_breakeven", "reason_template": "低于盈亏平衡价" },
        { "id": "red_ocean_squeeze", "stage": "post_source", "enabled": true, "plugin": "red_ocean_price_squeeze", "params": { "min_sellers": { "type": "int", "value": 40 }, "breakeven_mult": { "type": "decimal", "value": "1.20" } }, "reject_code": "red_ocean_price_squeeze", "reason_template": "红海价格挤压" },
        { "id": "min_expected_margin", "stage": "post_source", "enabled": true, "metric": "post.expected_margin", "op": "gte", "value": { "type": "decimal", "value": "0.25" }, "reject_code": "margin_below_target", "reason_template": "利润率不足" }
      ],
      "scoring": {
        "plugin": "blue_ocean_v1",
        "missing_data_neutral_score": 50,
        "grade_thresholds": { "s": 80, "a": 65, "b": 50 },
        "dimensions": [ { "key": "demand", "weight": 25, "enabled": true } ]
      }
    }"#;
    let mut policy = SelectionPolicy::from_json_str(raw).expect("test policy json invalid");
    if enable_cb {
        if let Some(g) = policy
            .gates
            .iter_mut()
            .find(|g| g.id == "cross_border_followable")
        {
            g.enabled = true;
        }
    }
    policy
}

fn cny(val: i64, scale: u32) -> Money {
    Money::new(Decimal::new(val, scale), Currency::Cny)
}

fn assert_pre_reject(
    engine: &GateEngine,
    policy: &SelectionPolicy,
    snap: &MarketSnapshot,
    deal_cny: i64,
    zero_be: i64,
    expected_code: &str,
) {
    let deal = resolve_deal_price(snap, &policy.pricing_basis_chain);
    let v = engine.evaluate_stage(
        GateStage::PreSource,
        policy,
        &GateContext {
            snapshot: snap,
            deal: &deal,
            deal_price_cny: Some(cny(deal_cny, 0)),
            zero_source_breakeven_cny: Some(cny(zero_be, 0)),
            post_source: None,
        },
    );
    assert!(
        matches!(v, GateVerdict::Reject { ref reject_code, .. } if reject_code == expected_code),
        "expected {expected_code}, got {v:?}"
    );
}

#[test]
fn test_pre_source_gates_cover_all_reject_reasons() {
    let engine = GateEngine::with_builtins();
    let policy = balanced_test_policy(true);

    assert_pre_reject(
        &engine,
        &policy,
        &make_snapshot(10, 5, None, true),
        400,
        150,
        "low_monthly_sales",
    );
    assert_pre_reject(
        &engine,
        &policy,
        &make_snapshot(672, 664, Some(Decimal::new(87, 3)), true),
        430,
        138,
        "red_ocean_sellers",
    );
    assert_pre_reject(
        &engine,
        &policy,
        &make_snapshot(50, 10, Some(Decimal::new(18, 2)), true),
        400,
        150,
        "high_return_rate",
    );
    assert_pre_reject(
        &engine,
        &policy,
        &make_snapshot(50, 10, None, true),
        120,
        140,
        "zero_source_unprofitable",
    );
    assert_pre_reject(
        &engine,
        &policy,
        &make_snapshot(50, 10, None, false),
        400,
        120,
        "not_cross_border_followable",
    );
}

#[test]
fn test_pre_source_missing_optional_return_rate_passes() {
    let engine = GateEngine::with_builtins();
    let policy = balanced_test_policy(true);
    let s = make_snapshot(50, 10, None, true);
    let deal = resolve_deal_price(&s, &policy.pricing_basis_chain);
    let verdict = engine.evaluate_stage(
        GateStage::PreSource,
        &policy,
        &GateContext {
            snapshot: &s,
            deal: &deal,
            deal_price_cny: Some(cny(400, 0)),
            zero_source_breakeven_cny: Some(cny(120, 0)),
            post_source: None,
        },
    );
    assert!(verdict.is_pass());
}

fn eval_post(
    engine: &GateEngine,
    policy: &SelectionPolicy,
    snap: &MarketSnapshot,
    post: &PostSourceMetrics,
) -> GateVerdict {
    let deal: DealPriceResolution = resolve_deal_price(snap, &policy.pricing_basis_chain);
    engine.evaluate_stage(
        GateStage::PostSource,
        policy,
        &GateContext {
            snapshot: snap,
            deal: &deal,
            deal_price_cny: Some(post.deal_price_cny),
            zero_source_breakeven_cny: None,
            post_source: Some(post),
        },
    )
}

fn post_metrics(
    has_valid_source: bool,
    deal_cny: i64,
    be_cny: i64,
    profit_cny: Money,
    margin: Decimal,
) -> PostSourceMetrics {
    PostSourceMetrics {
        has_valid_source,
        deal_price_cny: cny(deal_cny, 0),
        breakeven_price_cny: cny(be_cny, 0),
        expected_profit_cny: profit_cny,
        expected_margin: margin,
        floor_price_5pct_cny: None,
        price_drop_8pct_margin: None,
        next_shipping_tier_margin: None,
        near_shipping_tier_boundary: false,
    }
}

#[test]
fn test_post_source_gates_no_source_below_be_and_squeeze() {
    let engine = GateEngine::with_builtins();
    let policy = balanced_test_policy(false);
    let snap = make_snapshot(672, 60, None, true);

    let r1 = eval_post(
        &engine,
        &policy,
        &snap,
        &post_metrics(false, 430, 0, cny(0, 0), Decimal::ZERO),
    );
    assert!(
        matches!(r1, GateVerdict::Reject { ref reject_code, .. } if reject_code == "no_valid_source")
    );

    let r2 = eval_post(
        &engine,
        &policy,
        &snap,
        &post_metrics(true, 400, 426, cny(-15, 0), Decimal::new(-375, 4)),
    );
    assert!(
        matches!(r2, GateVerdict::Reject { ref reject_code, .. } if reject_code == "below_breakeven")
    );

    let r3 = eval_post(
        &engine,
        &policy,
        &snap,
        &post_metrics(true, 430, 426, cny(230, 2), Decimal::new(54, 4)),
    );
    assert!(matches!(
        r3,
        GateVerdict::Reject { ref reject_code, .. } if reject_code == "red_ocean_price_squeeze"
    ));
}

#[test]
fn test_post_source_gates_margin_and_pass() {
    let engine = GateEngine::with_builtins();
    let policy = balanced_test_policy(false);
    let snap = make_snapshot(100, 10, None, true);

    let low = eval_post(
        &engine,
        &policy,
        &snap,
        &PostSourceMetrics {
            has_valid_source: true,
            deal_price_cny: cny(500, 0),
            breakeven_price_cny: cny(350, 0),
            expected_profit_cny: cny(80, 0),
            expected_margin: Decimal::new(16, 2),
            floor_price_5pct_cny: None,
            price_drop_8pct_margin: None,
            next_shipping_tier_margin: None,
            near_shipping_tier_boundary: false,
        },
    );
    assert!(
        matches!(low, GateVerdict::Reject { ref reject_code, .. } if reject_code == "margin_below_target")
    );

    let ok = eval_post(
        &engine,
        &policy,
        &snap,
        &PostSourceMetrics {
            has_valid_source: true,
            deal_price_cny: cny(600, 0),
            breakeven_price_cny: cny(300, 0),
            expected_profit_cny: cny(180, 0),
            expected_margin: Decimal::new(30, 2),
            floor_price_5pct_cny: None,
            price_drop_8pct_margin: None,
            next_shipping_tier_margin: None,
            near_shipping_tier_boundary: false,
        },
    );
    assert!(ok.is_pass());
}

#[test]
fn test_unknown_gate_plugin_is_rejected() {
    let engine = GateEngine::with_builtins();
    let mut custom = balanced_test_policy(false);
    custom.gates.push(GateRuleSpec {
        id: "unknown".to_string(),
        stage: GateStage::PreSource,
        enabled: true,
        metric: None,
        op: None,
        value: None,
        plugin: Some("missing_plugin".to_string()),
        params: BTreeMap::new(),
        reject_code: "bad".to_string(),
        reason_template: String::new(),
    });
    assert_pre_reject(
        &engine,
        &custom,
        &make_snapshot(100, 10, None, true),
        600,
        200,
        "unknown_gate_plugin",
    );
}

#[test]
fn test_l1_fulfillment_max_side_and_shelf_days_gate() {
    let engine = GateEngine::with_builtins();
    let mut custom = balanced_test_policy(false);
    custom.gates.push(GateRuleSpec {
        id: "max_side".to_string(),
        stage: GateStage::PreSource,
        enabled: true,
        metric: Some("fulfillment.max_side_mm".to_string()),
        op: Some(GateOp::Lte),
        value: Some(MetricValue::Int(600)),
        plugin: None,
        params: BTreeMap::new(),
        reject_code: "oversize_side".to_string(),
        reason_template: "单边超长".to_string(),
    });
    custom.gates.push(GateRuleSpec {
        id: "shelf_min".to_string(),
        stage: GateStage::PreSource,
        enabled: true,
        metric: Some("demand.shelf_days".to_string()),
        op: Some(GateOp::Gte),
        value: Some(MetricValue::Int(14)),
        plugin: None,
        params: BTreeMap::new(),
        reject_code: "too_new_listing".to_string(),
        reason_template: "上架天数不足".to_string(),
    });

    let mut oversized = make_snapshot(50, 10, None, true);
    oversized.fulfillment.length_mm = Some(650);
    oversized.fulfillment.width_mm = Some(200);
    oversized.fulfillment.height_mm = Some(100);
    assert_pre_reject(&engine, &custom, &oversized, 400, 120, "oversize_side");

    let mut too_new = make_snapshot(50, 10, None, true);
    too_new.fulfillment.length_mm = Some(300);
    too_new.demand.shelf_days = Some(7);
    assert_pre_reject(&engine, &custom, &too_new, 400, 120, "too_new_listing");
}

fn make_expr_rule(
    id: &str,
    metric: &str,
    op: GateOp,
    val: MetricValue,
    reject_code: &str,
) -> GateRuleSpec {
    GateRuleSpec {
        id: id.to_string(),
        stage: GateStage::PostSource,
        enabled: true,
        metric: Some(metric.to_string()),
        op: Some(op),
        value: Some(val),
        plugin: None,
        params: BTreeMap::new(),
        reject_code: reject_code.to_string(),
        reason_template: reject_code.to_string(),
    }
}

fn stress_policy() -> SelectionPolicy {
    let mut custom = balanced_test_policy(false);
    custom.gates.push(make_expr_rule(
        "min_profit",
        "post.expected_profit_cny",
        GateOp::Gte,
        MetricValue::Decimal(Decimal::from(15)),
        "profit_below_floor",
    ));
    custom.gates.push(make_expr_rule(
        "drop_stress",
        "post.price_drop_8pct_margin",
        GateOp::Gte,
        MetricValue::Decimal(Decimal::new(8, 2)),
        "drop_stress_failed",
    ));
    custom.gates.push(make_expr_rule(
        "tier_stress",
        "post.next_shipping_tier_margin",
        GateOp::Gte,
        MetricValue::Decimal(Decimal::new(10, 2)),
        "tier_stress_failed",
    ));
    custom
}

#[test]
fn test_l2_profit_floor_and_drop_stress_gates() {
    let engine = GateEngine::with_builtins();
    let custom = stress_policy();
    let snap = make_snapshot(100, 10, None, true);

    let mut m_low = post_metrics(true, 40, 25, cny(12, 0), Decimal::new(30, 2));
    m_low.price_drop_8pct_margin = Some(Decimal::new(15, 2));
    let r_low = eval_post(&engine, &custom, &snap, &m_low);
    assert!(
        matches!(r_low, GateVerdict::Reject { ref reject_code, .. } if reject_code == "profit_below_floor")
    );

    let mut m_drop = post_metrics(true, 100, 70, cny(26, 0), Decimal::new(26, 2));
    m_drop.price_drop_8pct_margin = Some(Decimal::new(5, 2));
    let r_drop = eval_post(&engine, &custom, &snap, &m_drop);
    assert!(
        matches!(r_drop, GateVerdict::Reject { ref reject_code, .. } if reject_code == "drop_stress_failed")
    );
}

#[test]
fn test_l2_shipping_tier_boundary_stress_and_non_boundary_skip() {
    let engine = GateEngine::with_builtins();
    let custom = stress_policy();
    let snap = make_snapshot(100, 10, None, true);

    let mut non_boundary = post_metrics(true, 100, 65, cny(28, 0), Decimal::new(28, 2));
    non_boundary.price_drop_8pct_margin = Some(Decimal::new(14, 2));
    non_boundary.next_shipping_tier_margin = Some(Decimal::new(2, 2));
    non_boundary.near_shipping_tier_boundary = false;
    assert!(
        eval_post(&engine, &custom, &snap, &non_boundary).is_pass(),
        "未压线不应被 tier_stress 误杀"
    );

    let mut boundary_fail = non_boundary;
    boundary_fail.next_shipping_tier_margin = Some(Decimal::new(6, 2));
    boundary_fail.near_shipping_tier_boundary = true;
    let verdict = eval_post(&engine, &custom, &snap, &boundary_fail);
    assert!(
        matches!(verdict, GateVerdict::Reject { ref reject_code, .. } if reject_code == "tier_stress_failed")
    );
}

fn make_pre_rule(
    id: &str,
    metric: &str,
    op: GateOp,
    val: MetricValue,
    reject_code: &str,
) -> GateRuleSpec {
    GateRuleSpec {
        stage: GateStage::PreSource,
        ..make_expr_rule(id, metric, op, val, reject_code)
    }
}

fn turnover_and_fulfillment_policy() -> SelectionPolicy {
    let mut policy = balanced_test_policy(false);
    policy.gates.push(make_pre_rule(
        "min_turnover",
        "demand.turnover_pct",
        GateOp::Gte,
        MetricValue::Decimal(Decimal::ZERO),
        "negative_monthly_turnover",
    ));
    policy.gates.push(make_pre_rule(
        "max_weight",
        "fulfillment.weight_g",
        GateOp::Lte,
        MetricValue::Int(5000),
        "overweight_item",
    ));
    policy.gates.push(make_pre_rule(
        "max_side",
        "fulfillment.max_side_mm",
        GateOp::Lte,
        MetricValue::Int(600),
        "oversize_side",
    ));
    policy
}

fn assert_pre_pass(engine: &GateEngine, policy: &SelectionPolicy, snap: &MarketSnapshot) {
    let deal = resolve_deal_price(snap, &policy.pricing_basis_chain);
    let verdict = engine.evaluate_stage(
        GateStage::PreSource,
        policy,
        &GateContext {
            snapshot: snap,
            deal: &deal,
            deal_price_cny: Some(cny(400, 0)),
            zero_source_breakeven_cny: Some(cny(120, 0)),
            post_source: None,
        },
    );
    assert!(verdict.is_pass(), "期望搜前放行，实际：{verdict:?}");
}

#[test]
fn test_turnover_gate_rejects_negative_and_allows_missing_or_positive() {
    let engine = GateEngine::with_builtins();
    let policy = turnover_and_fulfillment_policy();

    let mut neg = make_snapshot(80, 10, None, true);
    neg.demand.turnover_pct = Some(Decimal::new(-36, 3));
    assert_pre_reject(
        &engine,
        &policy,
        &neg,
        400,
        120,
        "negative_monthly_turnover",
    );

    let mut pos = make_snapshot(80, 10, None, true);
    pos.demand.turnover_pct = Some(Decimal::new(5, 2));
    assert_pre_pass(&engine, &policy, &pos);

    let missing_snap = make_snapshot(80, 10, None, true);
    assert_pre_pass(&engine, &policy, &missing_snap);
}

#[test]
fn test_evaluate_fulfillment_recheck_blocks_overweight_and_oversize() {
    let engine = GateEngine::with_builtins();
    let policy = turnover_and_fulfillment_policy();
    let base = make_snapshot(80, 10, None, true);
    let deal = resolve_deal_price(&base, &policy.pricing_basis_chain);
    let recheck = |snap: &MarketSnapshot| {
        engine.evaluate_fulfillment_recheck(
            &policy,
            &GateContext {
                snapshot: snap,
                deal: &deal,
                deal_price_cny: Some(cny(400, 0)),
                zero_source_breakeven_cny: None,
                post_source: None,
            },
        )
    };

    let mut heavy = base.clone();
    heavy.fulfillment.weight_g = Some(6500);
    assert!(matches!(
        recheck(&heavy),
        GateVerdict::Reject { stage: GateStage::PostSource, ref reject_code, .. }
            if reject_code == "overweight_item"
    ));

    let mut long_box = base.clone();
    long_box.fulfillment.weight_g = Some(2000);
    long_box.fulfillment.length_mm = Some(910);
    assert!(matches!(
        recheck(&long_box),
        GateVerdict::Reject { stage: GateStage::PostSource, ref reject_code, .. }
            if reject_code == "oversize_side"
    ));

    let mut small = base;
    small.fulfillment.weight_g = Some(1200);
    small.fulfillment.length_mm = Some(260);
    assert!(recheck(&small).is_pass());
}

fn brand_gate_fixture() -> (GateEngine, SelectionPolicy, MarketSnapshot, MarketSnapshot) {
    let engine = GateEngine::with_builtins();
    let mut base = balanced_test_policy(false);
    base.gates.clear();
    let mut snap = make_snapshot(100, 10, None, true);
    snap.metrics
        .insert("brand".to_string(), MetricValue::Text("Bosch".to_string()));
    let mut other = snap.clone();
    other.metrics.insert(
        "brand".to_string(),
        MetricValue::Text("UnknownBrand".to_string()),
    );
    (engine, base, snap, other)
}

fn brand_gate_eval(
    engine: &GateEngine,
    policy: &SelectionPolicy,
    snap: &MarketSnapshot,
    deal_price_cny: Money,
    deal: &DealPriceResolution,
) -> GateVerdict {
    engine.evaluate_stage(
        GateStage::PreSource,
        policy,
        &GateContext {
            snapshot: snap,
            deal,
            deal_price_cny: Some(deal_price_cny),
            zero_source_breakeven_cny: Some(cny(150, 0)),
            post_source: None,
        },
    )
}

#[test]
fn test_brand_gate_whitelist() {
    let (engine, mut base, snap, other) = brand_gate_fixture();
    let deal_price_cny = cny(400, 0);
    let whitelist = GateRuleSpec {
        id: "brand_whitelist".to_string(),
        stage: GateStage::PreSource,
        enabled: true,
        metric: Some("brand".to_string()),
        op: Some(GateOp::In),
        value: Some(MetricValue::StringList(vec![
            "Bosch".to_string(),
            "Makita".to_string(),
        ])),
        plugin: None,
        params: BTreeMap::new(),
        reject_code: "brand_not_allowed".to_string(),
        reason_template: "品牌不在白名单".to_string(),
    };
    base.gates.push(whitelist);
    let deal = resolve_deal_price(&snap, &base.pricing_basis_chain);
    assert!(brand_gate_eval(&engine, &base, &snap, deal_price_cny, &deal).is_pass());
    assert!(matches!(
        brand_gate_eval(&engine, &base, &other, deal_price_cny, &deal),
        GateVerdict::Reject { ref reject_code, .. } if reject_code == "brand_not_allowed"
    ));
}

#[test]
fn test_brand_gate_blacklist() {
    let (engine, mut base, snap, other) = brand_gate_fixture();
    let deal_price_cny = cny(400, 0);
    base.gates.push(GateRuleSpec {
        id: "brand_blacklist".to_string(),
        stage: GateStage::PreSource,
        enabled: true,
        metric: Some("brand".to_string()),
        op: Some(GateOp::Neq),
        value: Some(MetricValue::Text("Bosch".to_string())),
        plugin: None,
        params: BTreeMap::new(),
        reject_code: "brand_blacklisted".to_string(),
        reason_template: "品牌在黑名单".to_string(),
    });
    let deal = resolve_deal_price(&snap, &base.pricing_basis_chain);
    assert!(matches!(
        brand_gate_eval(&engine, &base, &snap, deal_price_cny, &deal),
        GateVerdict::Reject { ref reject_code, .. } if reject_code == "brand_blacklisted"
    ));
    assert!(brand_gate_eval(&engine, &base, &other, deal_price_cny, &deal).is_pass());
}
