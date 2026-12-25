//! 蓝海评分纯函数单测：S 级高分品、红海 id=144 特征品（C 级）、
//! 全缺字段中性兜底、自定义权重归一化。

use std::collections::BTreeMap;

use platform_spi::{
    CompetitionSignal, Currency, Decimal, DemandSignal, FulfillmentSignal, MarketSnapshot, Money,
    PlatformId, PricingSignals, RiskSignal,
};

use super::{BlueOceanGrade, BlueOceanScorer, ScoreInput};
use crate::policy::{DimensionWeight, GradeThresholds, ScoringSpec, SelectionPolicy};

fn money(amount: i64) -> Money {
    Money::new(Decimal::from(amount), Currency::Cny)
}

fn policy() -> SelectionPolicy {
    let dimensions = vec![
        DimensionWeight {
            key: "demand".to_string(),
            weight: 25,
            enabled: true,
        },
        DimensionWeight {
            key: "price_space".to_string(),
            weight: 30,
            enabled: true,
        },
        DimensionWeight {
            key: "competition".to_string(),
            weight: 25,
            enabled: true,
        },
        DimensionWeight {
            key: "fulfillment".to_string(),
            weight: 10,
            enabled: true,
        },
        DimensionWeight {
            key: "risk_health".to_string(),
            weight: 10,
            enabled: true,
        },
    ];
    SelectionPolicy {
        schema_version: "1.0".to_string(),
        policy_id: "test-scoring".to_string(),
        name: "评分测试策略".to_string(),
        platform: PlatformId::Ozon,
        builtin: false,
        description: String::new(),
        pricing_basis_chain: vec!["deal_price".to_string()],
        gates: vec![],
        scoring: ScoringSpec {
            plugin: "blue_ocean_v1".to_string(),
            missing_data_neutral_score: 50,
            grade_thresholds: GradeThresholds {
                s: 80,
                a: 65,
                b: 50,
            },
            dimensions,
        },
    }
}

fn snapshot() -> MarketSnapshot {
    MarketSnapshot {
        platform: PlatformId::Ozon,
        site: "ru".to_string(),
        item_id: "test-item".to_string(),
        intel_provider: "test".to_string(),
        title: "测试商品".to_string(),
        category_ref: String::new(),
        listing_price: money(100),
        demand: DemandSignal {
            monthly_sales: 0,
            monthly_sales_revenue: None,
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
            seller_count: 0,
            cross_border_ratio: None,
            cross_border_followable: false,
        },
        fulfillment: FulfillmentSignal {
            weight_g: None,
            length_mm: None,
            width_mm: None,
            height_mm: None,
            fulfillment_mode: String::new(),
            delivery_scope: String::new(),
        },
        risk: RiskSignal {
            return_cancel_rate: None,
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

#[test]
fn test_missing_fields_neutral_fifty() {
    let policy = policy();
    let snapshot = snapshot();
    let report = BlueOceanScorer::score(&ScoreInput {
        snapshot: &snapshot,
        policy: &policy,
        deal_price_cny: None,
        breakeven_price_cny: None,
        expected_margin: None,
        intl_shipping_cny: None,
        purchase_cost_missing: false,
    });

    assert_eq!(report.score, Decimal::from(50));
    assert_eq!(report.grade, BlueOceanGrade::B);
    assert_eq!(report.estimated_dims.len(), 5);
    assert!(report
        .dimensions
        .iter()
        .all(|d| d.score == Decimal::from(50)));
    assert!(report.dimensions.iter().all(|d| !d.reason.is_empty()));
}

#[test]
fn test_high_quality_product_scores_s() {
    let mut snapshot = snapshot();
    snapshot.demand = DemandSignal {
        monthly_sales: 500,
        monthly_sales_revenue: Some(money(10000)),
        turnover_pct: Some(Decimal::new(20, 2)),
        card_views: Some(5000),
        search_views: Some(2000),
        shelf_days: Some(30),
    };
    snapshot.pricing_signals.follow_p50 = Some(money(120));
    snapshot.pricing_signals.follow_lowest = Some(money(100));
    snapshot.competition = CompetitionSignal::FollowSell {
        seller_count: 5,
        cross_border_ratio: Some(Decimal::new(80, 2)),
        cross_border_followable: true,
    };
    snapshot.fulfillment = FulfillmentSignal {
        weight_g: Some(200),
        length_mm: Some(100),
        width_mm: Some(80),
        height_mm: Some(50),
        fulfillment_mode: "fbs".to_string(),
        delivery_scope: String::new(),
    };
    snapshot.risk = RiskSignal {
        return_cancel_rate: Some(Decimal::new(2, 2)),
        ad_spend_ratio: Some(Decimal::new(5, 2)),
        promotion_days: Some(3),
        add_to_cart_rate: Some(Decimal::new(10, 2)),
        conversion_rate: Some(Decimal::new(8, 2)),
        rating: None,
        review_count: None,
    };

    let policy = policy();
    let report = BlueOceanScorer::score(&ScoreInput {
        snapshot: &snapshot,
        policy: &policy,
        deal_price_cny: Some(money(100)),
        breakeven_price_cny: Some(money(40)),
        expected_margin: Some(Decimal::new(40, 2)),
        intl_shipping_cny: Some(money(10)),
        purchase_cost_missing: false,
    });

    assert_eq!(report.grade, BlueOceanGrade::S);
    assert!(report.score >= Decimal::from(80));
    assert!(report.estimated_dims.is_empty());
    assert_eq!(report.dimensions.len(), 5);
    let fulfillment_dim = report
        .dimensions
        .iter()
        .find(|d| d.name == "fulfillment")
        .expect("fulfillment dimension");
    assert!(
        fulfillment_dim.score >= Decimal::from(90),
        "100x80x50mm / 200g 实际抛重仅 ~66.7g，不应扣分，实际得分 {}",
        fulfillment_dim.score
    );
}

#[test]
fn test_red_ocean_item_144_scores_c() {
    // 文档 id=144 红海特征：跟卖极多、价差贴成本线、退货率与广告占比高。
    let mut snapshot = snapshot();
    snapshot.demand.monthly_sales = 500;
    snapshot.competition = CompetitionSignal::FollowSell {
        seller_count: 300,
        cross_border_ratio: None,
        cross_border_followable: false,
    };
    snapshot.fulfillment.weight_g = Some(3000);
    snapshot.risk.return_cancel_rate = Some(Decimal::new(25, 2));
    snapshot.risk.ad_spend_ratio = Some(Decimal::new(20, 2));

    let policy = policy();
    let report = BlueOceanScorer::score(&ScoreInput {
        snapshot: &snapshot,
        policy: &policy,
        deal_price_cny: Some(money(100)),
        breakeven_price_cny: Some(money(95)),
        expected_margin: Some(Decimal::new(5, 2)),
        intl_shipping_cny: None,
        purchase_cost_missing: false,
    });

    assert_eq!(report.grade, BlueOceanGrade::C);
    assert!(report.score < Decimal::from(50));
    assert!(report
        .dimensions
        .iter()
        .any(|d| d.name == "competition" && d.score < Decimal::from(50)));
}

#[test]
fn test_descending_dimensions_reward_low_competition_and_light_weight() {
    let policy = policy();
    let mut snap = snapshot();
    snap.competition = CompetitionSignal::FollowSell {
        seller_count: 1,
        cross_border_ratio: None,
        cross_border_followable: false,
    };
    snap.fulfillment.weight_g = Some(50);

    let report = BlueOceanScorer::score(&ScoreInput {
        snapshot: &snap,
        policy: &policy,
        deal_price_cny: None,
        breakeven_price_cny: None,
        expected_margin: None,
        intl_shipping_cny: None,
        purchase_cost_missing: false,
    });
    let comp = report
        .dimensions
        .iter()
        .find(|d| d.name == "competition")
        .expect("competition");
    let ful = report
        .dimensions
        .iter()
        .find(|d| d.name == "fulfillment")
        .expect("fulfillment");
    assert_eq!(comp.score, Decimal::from(100), "跟卖 1 人应得满分 100");
    assert_eq!(ful.score, Decimal::from(100), "50g 超轻小件应得满分 100");
}

#[test]
fn test_volumetric_heavy_item_gets_penalized() {
    let policy = policy();
    let mut snap = snapshot();
    snap.fulfillment.weight_g = Some(500);
    // 500x400x300mm -> 抛重 10,000g（实重 20 倍），履约应显著扣分
    snap.fulfillment.length_mm = Some(500);
    snap.fulfillment.width_mm = Some(400);
    snap.fulfillment.height_mm = Some(300);

    let report = BlueOceanScorer::score(&ScoreInput {
        snapshot: &snap,
        policy: &policy,
        deal_price_cny: None,
        breakeven_price_cny: None,
        expected_margin: None,
        intl_shipping_cny: None,
        purchase_cost_missing: false,
    });
    let ful = report
        .dimensions
        .iter()
        .find(|d| d.name == "fulfillment")
        .expect("fulfillment");
    assert!(
        ful.score < Decimal::from(30),
        "严重抛重件履约应被重度扣分，实际 {}",
        ful.score
    );
}

#[test]
fn test_promotion_days_and_intl_shipping_ratio_penalize() {
    let policy = policy();
    let mut base = snapshot();
    base.fulfillment.weight_g = Some(300);
    base.risk.return_cancel_rate = Some(Decimal::new(5, 2));
    base.risk.promotion_days = Some(3);
    let low = BlueOceanScorer::score(&ScoreInput {
        snapshot: &base,
        policy: &policy,
        deal_price_cny: Some(money(100)),
        breakeven_price_cny: Some(money(40)),
        expected_margin: None,
        intl_shipping_cny: Some(money(10)),
        purchase_cost_missing: false,
    });
    base.risk.promotion_days = Some(30);
    let risky = BlueOceanScorer::score(&ScoreInput {
        snapshot: &base,
        policy: &policy,
        deal_price_cny: Some(money(100)),
        breakeven_price_cny: Some(money(40)),
        expected_margin: None,
        intl_shipping_cny: Some(money(60)),
        purchase_cost_missing: false,
    });
    let low_ful = low
        .dimensions
        .iter()
        .find(|d| d.name == "fulfillment")
        .expect("fulfillment");
    let heavy_ful = risky
        .dimensions
        .iter()
        .find(|d| d.name == "fulfillment")
        .expect("fulfillment");
    assert!(
        heavy_ful.score < low_ful.score,
        "国际运费占成交价过高应扣减履约分：{} vs {}",
        heavy_ful.score,
        low_ful.score
    );
    let low_risk = low
        .dimensions
        .iter()
        .find(|d| d.name == "risk_health")
        .expect("risk");
    let high_risk = risky
        .dimensions
        .iter()
        .find(|d| d.name == "risk_health")
        .expect("risk");
    assert!(
        high_risk.score < low_risk.score,
        "促销天数过长应扣减售后经营分：{} vs {}",
        high_risk.score,
        low_risk.score
    );
}

#[test]
fn test_custom_missing_data_neutral_score() {
    let mut custom_policy = policy();
    custom_policy.scoring.missing_data_neutral_score = 40;
    let snap = snapshot();
    let report = BlueOceanScorer::score(&ScoreInput {
        snapshot: &snap,
        policy: &custom_policy,
        deal_price_cny: None,
        breakeven_price_cny: None,
        expected_margin: None,
        intl_shipping_cny: None,
        purchase_cost_missing: false,
    });
    assert_eq!(report.score, Decimal::from(40));
    assert!(report
        .dimensions
        .iter()
        .all(|d| d.score == Decimal::from(40)));
}

#[test]
fn test_custom_weights_are_normalized() {
    let mut policy = policy();
    // 只启用 demand，权重应归一化为 1，总分等于该维度得分。
    for dimension in &mut policy.scoring.dimensions {
        dimension.enabled = dimension.key == "demand";
    }
    let mut snapshot = snapshot();
    snapshot.demand.monthly_sales = 50;

    let report = BlueOceanScorer::score(&ScoreInput {
        snapshot: &snapshot,
        policy: &policy,
        deal_price_cny: None,
        breakeven_price_cny: None,
        expected_margin: None,
        intl_shipping_cny: None,
        purchase_cost_missing: false,
    });

    assert_eq!(report.dimensions.len(), 1);
    assert_eq!(report.dimensions[0].weight, Decimal::ONE);
    assert_eq!(report.score, report.dimensions[0].score.round_dp(2));
    assert!(report.estimated_dims.is_empty());
}

#[test]
fn test_pre_source_price_space_is_marked_estimated() {
    let policy = policy();
    let mut snap = snapshot();
    snap.demand.monthly_sales = 50;
    snap.competition = CompetitionSignal::FollowSell {
        seller_count: 5,
        cross_border_ratio: None,
        cross_border_followable: false,
    };
    snap.fulfillment.weight_g = Some(200);
    snap.risk.return_cancel_rate = Some(Decimal::new(2, 2));

    let report = BlueOceanScorer::score(&ScoreInput {
        snapshot: &snap,
        policy: &policy,
        deal_price_cny: Some(money(100)),
        breakeven_price_cny: Some(money(40)),
        expected_margin: None,
        intl_shipping_cny: None,
        purchase_cost_missing: true,
    });

    let price_dim = report
        .dimensions
        .iter()
        .find(|d| d.name == "price_space")
        .expect("price_space");
    assert!(
        price_dim.estimated,
        "搜前缺采购价的 price_space 必须标记 estimated=true"
    );
    assert!(report.estimated_dims.iter().any(|d| d == "price_space"));
    assert!(price_dim.reason.contains("搜前缺采购价"));
}

#[test]
fn test_discount_depth_and_fulfillment_mode_fused() {
    let policy = policy();
    let mut base = snapshot();
    base.fulfillment.weight_g = Some(1500);
    let plain = BlueOceanScorer::score(&ScoreInput {
        snapshot: &base,
        policy: &policy,
        deal_price_cny: Some(money(60)),
        breakeven_price_cny: Some(money(40)),
        expected_margin: None,
        intl_shipping_cny: None,
        purchase_cost_missing: false,
    });
    base.pricing_signals.discount_depth_pct = Some(Decimal::new(30, 2));
    base.fulfillment.fulfillment_mode = "rfbs".to_string();
    let boosted = BlueOceanScorer::score(&ScoreInput {
        snapshot: &base,
        policy: &policy,
        deal_price_cny: Some(money(60)),
        breakeven_price_cny: Some(money(40)),
        expected_margin: None,
        intl_shipping_cny: None,
        purchase_cost_missing: false,
    });
    let price_plain = plain
        .dimensions
        .iter()
        .find(|d| d.name == "price_space")
        .expect("price");
    let price_boosted = boosted
        .dimensions
        .iter()
        .find(|d| d.name == "price_space")
        .expect("price");
    assert!(
        price_boosted.score > price_plain.score,
        "挂牌折扣深度应正向修正价格空间分：{} vs {}",
        price_boosted.score,
        price_plain.score
    );
    let ful_plain = plain
        .dimensions
        .iter()
        .find(|d| d.name == "fulfillment")
        .expect("ful");
    let ful_boosted = boosted
        .dimensions
        .iter()
        .find(|d| d.name == "fulfillment")
        .expect("ful");
    assert!(
        ful_boosted.score > ful_plain.score,
        "跨境直邮 rfbs 履约模式应加分：{} vs {}",
        ful_boosted.score,
        ful_plain.score
    );
}

#[test]
fn test_volumetric_divisor_12000_and_exempt_weight() {
    let policy = policy();
    let mut snap = snapshot();
    snap.fulfillment.weight_g = Some(1000);
    // 300x300x300mm: /6000 = 4500g (ratio=4.5); /12000 = 2250g (ratio=2.25)
    snap.fulfillment.length_mm = Some(300);
    snap.fulfillment.width_mm = Some(300);
    snap.fulfillment.height_mm = Some(300);
    snap.metrics.insert(
        "volumetric_divisor".to_string(),
        platform_spi::MetricValue::Int(12000),
    );
    let with_12000 = BlueOceanScorer::score(&ScoreInput {
        snapshot: &snap,
        policy: &policy,
        deal_price_cny: None,
        breakeven_price_cny: None,
        expected_margin: None,
        intl_shipping_cny: None,
        purchase_cost_missing: false,
    });
    snap.metrics.insert(
        "volumetric_exempt_weight_g".to_string(),
        platform_spi::MetricValue::Int(2000),
    );
    let exempt = BlueOceanScorer::score(&ScoreInput {
        snapshot: &snap,
        policy: &policy,
        deal_price_cny: None,
        breakeven_price_cny: None,
        expected_margin: None,
        intl_shipping_cny: None,
        purchase_cost_missing: false,
    });
    let f1 = with_12000
        .dimensions
        .iter()
        .find(|d| d.name == "fulfillment")
        .expect("fulfillment");
    let f2 = exempt
        .dimensions
        .iter()
        .find(|d| d.name == "fulfillment")
        .expect("fulfillment");
    assert!(
        f2.score > f1.score,
        "轻小件豁免抛重后履约得分应高于扣抛重得分：{} vs {}",
        f2.score,
        f1.score
    );
}

#[test]
fn test_gradient_normalization_curves() {
    use super::gradient::{norm_inv_log, score_inverted_u};
    // 验证修复了 +1 边界偏移：x == good 时精确返回 100
    assert_eq!(norm_inv_log(1.0, 1.0, 80.0), Decimal::from(100));
    assert_eq!(norm_inv_log(80.0, 1.0, 80.0), Decimal::ZERO);
    assert_eq!(
        score_inverted_u(50.0, 3.0, 15.0, 120.0, 450.0),
        Decimal::from(100)
    );
    assert_eq!(
        score_inverted_u(2.0, 3.0, 15.0, 120.0, 450.0),
        Decimal::ZERO
    );
    assert_eq!(
        score_inverted_u(500.0, 3.0, 15.0, 120.0, 450.0),
        Decimal::ZERO
    );
}

#[test]
fn test_gradient_plugin_penalties() {
    let mut grad_policy = policy();
    grad_policy.scoring.plugin = "blue_ocean_gradient_v2".to_string();
    let mut snap = snapshot();
    snap.demand.monthly_sales = 45;
    snap.competition = CompetitionSignal::FollowSell {
        seller_count: 8,
        cross_border_ratio: Some(Decimal::new(40, 2)),
        cross_border_followable: true,
    };
    snap.fulfillment.weight_g = Some(350);
    snap.risk.return_cancel_rate = Some(Decimal::new(3, 2));
    snap.risk.ad_spend_ratio = Some(Decimal::new(25, 2));
    snap.metrics.insert(
        "local_seller_ratio".to_string(),
        platform_spi::MetricValue::Decimal(Decimal::new(60, 2)),
    );
    snap.metrics.insert(
        "density_anomaly".to_string(),
        platform_spi::MetricValue::Bool(true),
    );

    let report = BlueOceanScorer::score(&ScoreInput {
        snapshot: &snap,
        policy: &grad_policy,
        deal_price_cny: Some(money(150)),
        breakeven_price_cny: Some(money(80)),
        expected_margin: Some(Decimal::new(30, 2)),
        intl_shipping_cny: Some(money(18)),
        purchase_cost_missing: false,
    });
    for expected in [
        "local_fulfillment_pressure",
        "density_anomaly",
        "high_ad_dependency",
    ] {
        assert!(
            report.penalties.iter().any(|p| p.code == expected),
            "应输出扣分明细 {expected}：{:?}",
            report.penalties
        );
    }
}

#[test]
fn test_gradient_plugin_penalizes_negative_turnover() {
    let mut grad_policy = policy();
    grad_policy.scoring.plugin = "blue_ocean_gradient_v2".to_string();
    let mut snap = snapshot();
    snap.demand.monthly_sales = 60;
    snap.demand.turnover_pct = Some(Decimal::new(-57, 2)); // -57%

    let neg_report = BlueOceanScorer::score(&ScoreInput {
        snapshot: &snap,
        policy: &grad_policy,
        deal_price_cny: Some(money(150)),
        breakeven_price_cny: Some(money(80)),
        expected_margin: Some(Decimal::new(30, 2)),
        intl_shipping_cny: Some(money(18)),
        purchase_cost_missing: false,
    });
    assert!(
        neg_report
            .penalties
            .iter()
            .any(|p| p.code == "negative_turnover_trend"),
        "负周转必须触发 negative_turnover_trend 扣分：{:?}",
        neg_report.penalties
    );

    let mut pos_snap = snap;
    pos_snap.demand.turnover_pct = Some(Decimal::new(15, 2));
    let pos_report = BlueOceanScorer::score(&ScoreInput {
        snapshot: &pos_snap,
        policy: &grad_policy,
        deal_price_cny: Some(money(150)),
        breakeven_price_cny: Some(money(80)),
        expected_margin: Some(Decimal::new(30, 2)),
        intl_shipping_cny: Some(money(18)),
        purchase_cost_missing: false,
    });
    assert!(pos_report.score > neg_report.score);
}
