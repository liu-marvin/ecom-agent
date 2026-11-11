//! 实时核价「我的定价 / 竞品利润」的纯计算单测（无 DB / 无 async）。
//!
//! 复现 bug：切换「核价方式」后，列表里「我的定价」恒定不变、反而是「竞品利润」在动。

use super::*;
use crate::profit::PricingInput;

fn sample_input(target_margin: f64) -> PricingInput {
    PricingInput {
        source_price: 60.0,
        domestic_logistics: 5.0,
        intl_logistics: 20.0,
        agent_fee: 2.0,
        other_fee: 3.0,
        category_commission_rate: 0.10,
        ad_fee_rate: 0.05,
        withdrawal_fee_rate: 0.02,
        target_margin,
    }
}

/// 复现：P25 与「最低价」给出不同基准售价，但旧实现只按成本反推，价格相同。
#[test]
fn switching_pricing_basis_changes_my_price() {
    let input = sample_input(0.30);
    let (p25, ..) = resolve_my_price(180.0, &input);
    let (lowest, ..) = resolve_my_price(100.0, &input);
    assert_ne!(
        p25, lowest,
        "切换核价方式后「我的定价」必须变化，实际两种口径都得到 {}",
        p25
    );
}

/// 有市场基准时售价即基准价，利润率按该售价正算，而非等于目标利润率。
#[test]
fn my_price_follows_selected_basis_and_margin_is_actual() {
    let input = sample_input(0.30);
    let (price, margin, valid, _) = resolve_my_price(180.0, &input);
    assert!(valid, "有基准售价时定价应有效");
    assert_eq!(price, 180.0, "售价应取所选核价基准价");
    // (180 - 90 - 18 - 9 - 3.6) / 180 = 0.33
    assert!(
        (margin - 0.33).abs() < 1e-6,
        "利润率应为按售价正算的实际值，得到 {}",
        margin
    );
}

/// 无汇率 / 无基准价时回退成本反推定价，保持旧行为。
#[test]
fn missing_basis_falls_back_to_cost_pricing() {
    let input = sample_input(0.30);
    let (price, _, valid, _) = resolve_my_price(0.0, &input);
    assert!(valid);
    // 90 / (1 - 0.1 - 0.05 - 0.02 - 0.3) = 169.81
    assert!(
        (price - 169.81).abs() < 0.01,
        "应回退到成本反推价 169.81，得到 {}",
        price
    );
}

/// 用户指正：切换「核价方式」应只重算「我的定价」，竞品利润必须保持不动。
/// 竞品利润是采集/增强时的快照，重算不允许改写它（哪怕参照价已变）。
#[test]
fn switching_pricing_basis_must_not_change_competitor_profit() {
    let input = sample_input(0.30);
    let reference = profit::competitor_reference_rmb(600.0, 400.0, 0.08);
    let stored = 71.94;
    let p25 = reprice_outcome(180.0, reference, stored, &input);
    let lowest = reprice_outcome(100.0, reference, stored, &input);
    assert_ne!(
        p25.my_price, lowest.my_price,
        "核价方式必须改变「我的定价」"
    );
    assert_eq!(p25.competitor_profit, stored, "竞品利润必须沿用库中快照");
    assert_eq!(
        lowest.competitor_profit, stored,
        "同一次切换不得改写竞品利润"
    );
}

/// 历史行竞品利润为 0（缺值）时才补算一次，避免永久空白。
#[test]
fn missing_competitor_profit_is_backfilled_once() {
    let input = sample_input(0.30);
    let reference = profit::competitor_reference_rmb(600.0, 400.0, 0.08);
    let out = reprice_outcome(180.0, reference, 0.0, &input);
    assert_eq!(out.competitor_profit, profit::competitor_profit_at(reference, &input));
    assert_ne!(out.competitor_profit, 0.0);
}

/// 竞品参照售价：跟卖最低价优先，否则采集价；缺汇率 / 缺价时为 0。
#[test]
fn competitor_reference_prefers_follow_lowest_price() {
    assert_eq!(profit::competitor_reference_rmb(600.0, 400.0, 0.08), 32.0);
    assert_eq!(profit::competitor_reference_rmb(600.0, 0.0, 0.08), 48.0);
    assert_eq!(profit::competitor_reference_rmb(0.0, 0.0, 0.08), 0.0);
    assert_eq!(profit::competitor_reference_rmb(600.0, 400.0, 0.0), 0.0);
}

/// 门槛恢复：费率上调后实际毛利率可能跌破目标利润率，此时必须拦截并说明原因。
/// 被拦截时仍返回计算出的售价/毛利率供界面展示，只是不写库。
#[test]
fn below_target_margin_is_blocked_with_reason() {
    let input = sample_input(0.95);
    let (price, margin, valid, reason) = resolve_my_price(180.0, &input);
    assert!(!valid, "实际毛利率 {:.4} 低于门槛 0.95，应被拦截", margin);
    assert_eq!(price, 180.0, "被拦截时仍应返回售价供界面展示");
    assert!(
        reason.as_str().unwrap_or("").contains("低于目标利润率"),
        "应给出拦截原因，实际 {:?}",
        reason
    );
    let (_, _, fallback_valid, _) = resolve_my_price(0.0, &input);
    assert!(!fallback_valid, "无基准且费率 + 门槛 >= 100% 时仍应判无效");
}

/// 实际毛利率达到门槛时正常放行，且不带拦截原因。
#[test]
fn qualified_margin_is_accepted() {
    let input = sample_input(0.30);
    let (_, margin, valid, reason) = resolve_my_price(180.0, &input);
    assert!(valid, "margin {:.4} >= 0.30 应放行", margin);
    assert!(
        reason.as_str().unwrap_or("").is_empty(),
        "达标时不应有拦截原因，实际 {:?}",
        reason
    );
}
