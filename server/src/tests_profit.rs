//! `profit.rs` 中 `mod tests` 的测试代码。
//!
//! 从生产文件抽出，避免实现与测试混排；模块内 `use super::*;` 指向原生产模块，
//! 语义与抽出前一致。

use super::*;

/// 构造一组明确数字的测试输入；withdrawal_fee_rate 由参数控制。
fn sample_input(withdrawal_fee_rate: f64) -> PricingInput {
    PricingInput {
        source_price: 10.0,
        domestic_logistics: 2.0,
        intl_logistics: 3.0,
        agent_fee: 1.0,
        other_fee: 0.0,
        category_commission_rate: 0.1,
        ad_fee_rate: 0.05,
        withdrawal_fee_rate,
        target_margin: 0.2,
    }
}

/// 与源码一致的 round2，用于计算期望值。
fn r2(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

const COST_FIXED: f64 = 10.0 + 2.0 + 3.0 + 1.0 + 0.0; // 16.0

/// 场景1：向后兼容。withdrawal_fee_rate = 0 时，profit_at_price 的利润
/// 应等于不扣提现的旧公式：price - cost_fixed - price*commission - price*ad。
#[test]
fn backward_compat_withdrawal_zero_matches_old_formula() {
    let i = sample_input(0.0);
    let price = 100.0;
    let expected_old = r2(price - COST_FIXED - price * 0.1 - price * 0.05);
    let out = profit_at_price(price, &i);
    let profit = out["profit"].as_f64().unwrap();
    // 与旧公式一致
    assert_eq!(profit, expected_old, "profit 应与不扣提现的旧公式一致");
    // 提现金额为 0
    assert_eq!(out["withdrawal_amt"].as_f64().unwrap(), 0.0);
}

/// 场景2：费率扣减正确。明确数字断言 profit = 67，withdrawal_amt = 2.0。
#[test]
fn fee_deduction_correct() {
    let i = sample_input(0.02);
    let price = 100.0;
    let out = profit_at_price(price, &i);
    let profit = out["profit"].as_f64().unwrap();
    // 100 - 16 - 10 - 5 - 2 = 67
    assert_eq!(profit, 67.0, "profit 应为 67");
    // round2(100 * 0.02) = 2.0
    assert_eq!(
        out["withdrawal_amt"].as_f64().unwrap(),
        2.0,
        "withdrawal_amt 应为 2.0"
    );
}

/// 场景3：compute_pricing 定价推导。withdrawal_fee_rate > 0 时，
/// denom 应包含提现率（= 1 - 0.1 - 0.05 - 0.02 - 0.2 = 0.63），
/// my_price = cost_fixed / denom，且 withdrawal_amt ≈ my_price * 0.02（误差 ≤ 0.01）。
#[test]
fn compute_pricing_includes_withdrawal_rate_in_denom() {
    let i = sample_input(0.02);
    let out = compute_pricing(&i);
    assert!(out["valid"].as_bool().unwrap(), "定价应有效");

    let denom = 1.0 - 0.1 - 0.05 - 0.02 - 0.2; // 0.63
    let expected_my_price = r2(COST_FIXED / denom);
    let my_price = out["my_price"].as_f64().unwrap();
    assert!(
        (my_price - expected_my_price).abs() < 0.001,
        "my_price {} 应等于 cost_fixed/0.63 = {}",
        my_price,
        expected_my_price
    );

    // withdrawal_amt ≈ my_price * 0.02，允许 0.01 误差（round2 引入）
    let w_amt = out["withdrawal_amt"].as_f64().unwrap();
    assert!(
        (w_amt - my_price * 0.02).abs() <= 0.01,
        "withdrawal_amt {} 应近似等于 my_price*0.02 = {}",
        w_amt,
        my_price * 0.02
    );
}

/// 场景4：费率为 0 不影响定价。withdrawal = 0 时，
/// my_price = cost_fixed / (1 - 0.1 - 0.05 - 0 - 0.2) = cost_fixed / 0.65，且提现金额为 0。
#[test]
fn fee_zero_does_not_affect_pricing() {
    let i = sample_input(0.0);
    let out = compute_pricing(&i);
    assert!(out["valid"].as_bool().unwrap(), "定价应有效");

    let denom = 1.0 - 0.1 - 0.05 - 0.0 - 0.2; // 0.65
    let expected_my_price = r2(COST_FIXED / denom);
    let my_price = out["my_price"].as_f64().unwrap();
    assert!(
        (my_price - expected_my_price).abs() < 0.001,
        "withdrawal=0 时 my_price {} 应等于 cost_fixed/0.65 = {}",
        my_price,
        expected_my_price
    );
    assert_eq!(
        out["withdrawal_amt"].as_f64().unwrap(),
        0.0,
        "withdrawal=0 时提现金额应为 0"
    );
}

// —— 市场天花板定价（30% 只作门槛，不参与售价推导） ——

/// 售价贴市场天花板，利润率由售价正算；目标利润率 20% 不再把售价压到 25.4。
#[test]
fn price_at_ceiling_keeps_market_price_and_higher_margin() {
    let i = sample_input(0.02); // 固定成本 16，费率合计 0.17，门槛 0.2
    let out = price_at_ceiling(100.0, &i);
    assert_eq!(out.my_price, 100.0, "售价应等于市场天花板，而非按 20% 反推");
    // (100 - 16 - 10 - 5 - 2) / 100 = 0.67
    assert!(
        (out.margin - 0.67).abs() < 0.0001,
        "实际毛利率应为 67%，得到 {}",
        out.margin
    );
    assert!(out.qualifies, "67% 应通过 20% 门槛");
    assert!(!out.fallback, "有市场基准时不应回退");
    assert!(out.my_price > 25.4, "旧公式会定 25.4，新规则必须高于此值");
}

/// 天花板过低 → 实际毛利率不足门槛，商品应判不达标（丢弃）。
#[test]
fn price_at_ceiling_below_threshold_is_rejected() {
    let i = sample_input(0.02);
    let out = price_at_ceiling(20.0, &i);
    assert_eq!(out.my_price, 20.0);
    // 20 - 16 - 2 - 1 - 0.4 = 0.6 → 3%
    assert!(
        !out.qualifies,
        "margin {} 不足 20% 门槛，应判不达标",
        out.margin
    );
}

/// 缺市场基准 → 不丢弃，回退按门槛利润率反推成本定价。
#[test]
fn price_at_ceiling_missing_market_falls_back_without_discard() {
    let i = sample_input(0.02);
    let out = price_at_ceiling(0.0, &i);
    assert!(out.fallback, "应标记为回退定价");
    assert!(out.qualifies, "基准缺失时不应丢弃");
    // 16 / (1 - 0.1 - 0.05 - 0.02 - 0.2) = 25.4
    assert!(
        (out.my_price - 25.4).abs() < 0.01,
        "应回退到成本反推价 25.4，得到 {}",
        out.my_price
    );
}

/// 天花板口径：两个有效价取算术平均。
#[test]
fn market_ceiling_average_of_two_prices() {
    assert_eq!(market_ceiling_rub(300.0, 200.0), 250.0);
    assert_eq!(market_ceiling_rub(299.0, 318.0), 308.5);
}

/// 只有一个有效价时取该价；未采到哨兵 -1 与 0 都视为无效。
#[test]
fn market_ceiling_single_or_no_valid_price() {
    assert_eq!(market_ceiling_rub(300.0, 0.0), 300.0);
    assert_eq!(market_ceiling_rub(0.0, 200.0), 200.0);
    assert_eq!(market_ceiling_rub(300.0, -1.0), 300.0);
    assert_eq!(market_ceiling_rub(-1.0, -1.0), 0.0);
}

/// 竞品参照售价：跟卖最低价优先，否则采集价；缺汇率 / 缺价时为 0。
/// 该口径是市场属性，与「核价方式」无关。
#[test]
fn competitor_reference_prefers_follow_lowest_then_collection() {
    assert_eq!(competitor_reference_rmb(600.0, 400.0, 0.08), 32.0);
    assert_eq!(competitor_reference_rmb(600.0, 0.0, 0.08), 48.0);
    assert_eq!(competitor_reference_rmb(0.0, 0.0, 0.08), 0.0);
    assert_eq!(competitor_reference_rmb(600.0, 400.0, 0.0), 0.0);
}

/// 竞品利润只由竞品参照售价与我方成本决定：同一参照价下结果恒定。
#[test]
fn competitor_profit_depends_only_on_reference_price() {
    let input = PricingInput {
        source_price: 60.0,
        domestic_logistics: 5.0,
        intl_logistics: 20.0,
        agent_fee: 2.0,
        other_fee: 3.0,
        category_commission_rate: 0.10,
        ad_fee_rate: 0.05,
        withdrawal_fee_rate: 0.02,
        target_margin: 0.30,
    };
    // 93.6 - 90 - 93.6*(0.10+0.05+0.02) = -12.312
    assert_eq!(competitor_profit_at(93.6, &input), -12.31);
    assert!(competitor_profit_at(150.0, &input) > 0.0, "参照价高于成本时应为正利润");
    assert_eq!(competitor_profit_at(0.0, &input), 0.0);
}
