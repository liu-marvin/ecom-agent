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
        return_reserve_rate: 0.0,
        fx_buffer_rate: 0.0,
        packaging_fee: 0.0,
        ogl_electronic_service_fee_rub: 0.0,
        category_commission_rate: 0.1,
        ad_fee_rate: 0.05,
        withdrawal_fee_rate,
        payment_processing_fee_rate: 0.0,
        vat_rate: 0.0,
        target_margin: 0.2,
    }
}

/// 构造带 VAT 的测试输入
fn sample_input_with_vat(withdrawal_fee_rate: f64, vat_rate: f64) -> PricingInput {
    let mut i = sample_input(withdrawal_fee_rate);
    i.vat_rate = vat_rate;
    i
}

const COST_FIXED: f64 = 10.0 + 2.0 + 3.0 + 1.0 + 0.0; // 16.0

/// 场景1：向后兼容。withdrawal_fee_rate = 0 时，profit_at_price 的利润
/// 应等于不扣提现的旧公式：price - cost_fixed - price*commission - price*ad。
#[test]
fn backward_compat_withdrawal_zero_matches_old_formula() {
    let i = sample_input(0.0);
    let price = 100.0;
    let expected_old = price - COST_FIXED - price * 0.1 - price * 0.05;
    let out = profit_at_price(price, &i);
    let profit = out["profit"].as_f64().unwrap();
    assert_eq!(profit, expected_old, "profit 应与不扣提现的旧公式一致");
    assert_eq!(out["withdrawal_amt"].as_f64().unwrap(), 0.0);
}

/// 场景2：费率扣减正确。明确数字断言 profit = 67，withdrawal_amt = 2.0。
#[test]
fn fee_deduction_correct() {
    let i = sample_input(0.02);
    let price = 100.0;
    let out = profit_at_price(price, &i);
    let profit = out["profit"].as_f64().unwrap();
    assert_eq!(profit, 67.0, "profit 应为 67");
    assert_eq!(
        out["withdrawal_amt"].as_f64().unwrap(),
        2.0,
        "withdrawal_amt 应为 2.0"
    );
}

/// 场景3：VAT (NDS 20%) 正确计入变量费率扣减。
/// vat_rate = 0.1667 相当于售价扣减 16.67%。
#[test]
fn vat_included_in_variable_rate() {
    let i = sample_input_with_vat(0.02, 0.1667);
    let price = 100.0;
    let out = profit_at_price(price, &i);
    let profit = out["profit"].as_f64().unwrap();
    // 100 - 16 - 10 - 5 - 2 - 16.67 = 50.33
    assert!(
        (profit - 50.33).abs() < 0.01,
        "profit 应约为 50.33，实际 {}",
        profit
    );
    assert!(
        (out["vat_amt"].as_f64().unwrap() - 16.67).abs() < 0.01,
        "vat_amt 应约为 16.67"
    );
}

/// 场景4：actual_margin_at 正向算实际毛利率。
#[test]
fn actual_margin_at_forward_calculation() {
    let i = sample_input_with_vat(0.02, 0.1667);
    let price = 100.0;
    let margin = actual_margin_at(price, &i);
    // profit = 100 - 16 - 100*(0.1+0.05+0.02+0.1667) = 100 - 16 - 33.67 = 50.33
    // margin = 50.33 / 100 = 0.5033
    assert!(
        (margin - 0.5033).abs() < 0.001,
        "实际毛利率应约为 50.33%，实际 {:.4}",
        margin
    );
}

/// 场景5：breakeven_price 盈亏平衡价计算正确。
#[test]
fn breakeven_price_calculation() {
    let i = sample_input_with_vat(0.02, 0.1667);
    // cost_fixed = 16, vrate = 0.1+0.05+0.02+0.1667 = 0.3367
    // breakeven = 16 / (1 - 0.3367) = 16 / 0.6633 = 24.12
    let be = breakeven_price(&i);
    assert!(
        (be - 24.12).abs() < 0.05,
        "盈亏平衡价应约为 24.12，实际 {:.2}",
        be
    );
}

/// 场景6：decide_pricing 有天花板且达标 → MarketCeiling
#[test]
fn decide_pricing_market_ceiling_qualifies() {
    let i = sample_input_with_vat(0.02, 0.1667);
    // ceiling=100，实际毛利率 ~50% > 目标 20%
    let decision = decide_pricing(100.0, &i);
    assert_eq!(decision.decision, DecisionType::MarketCeiling);
    assert!(decision.qualifies);
    assert_eq!(decision.my_price, 100.0);
    assert!((decision.actual_margin - 0.5033).abs() < 0.001);
    assert_eq!(decision.ceiling_price, Some(100.0));
    assert!(decision.warnings.is_empty());
}

/// 场景7：decide_pricing 有天花板但不达标 → MarketCeilingBelowTarget（黄色预警）
#[test]
fn decide_pricing_market_ceiling_below_target() {
    let i = sample_input_with_vat(0.02, 0.1667);
    // ceiling=30，实际毛利率很低
    let decision = decide_pricing(30.0, &i);
    assert_eq!(decision.decision, DecisionType::MarketCeilingBelowTarget);
    assert!(!decision.qualifies);
    assert_eq!(decision.my_price, 30.0);
    assert!(!decision.warnings.is_empty());
    // 应包含偏离提示
    assert!(decision.warnings.iter().any(|w| w.contains("实际毛利率")));
}

/// 场景8：decide_pricing 有天花板但低于盈亏平衡价 → BelowBreakeven（红色拦截）
#[test]
fn decide_pricing_below_breakeven() {
    let i = sample_input_with_vat(0.02, 0.1667);
    // ceiling=20，低于盈亏平衡价 ~24
    let decision = decide_pricing(20.0, &i);
    assert_eq!(decision.decision, DecisionType::BelowBreakeven);
    assert!(!decision.qualifies);
    assert_eq!(decision.my_price, 20.0);
    assert!(decision.warnings.iter().any(|w| w.contains("盈亏平衡价")));
}

/// 场景9：decide_pricing 无天花板 → NoCeilingNeedsReview（红色需人工，my_price=0）
#[test]
fn decide_pricing_no_ceiling_needs_review() {
    let i = sample_input_with_vat(0.02, 0.1667);
    let decision = decide_pricing(0.0, &i);
    assert_eq!(decision.decision, DecisionType::NoCeilingNeedsReview);
    assert!(!decision.qualifies);
    assert_eq!(decision.my_price, 0.0);
    assert_eq!(decision.ceiling_price, None);
    assert!(decision
        .warnings
        .iter()
        .any(|w| w.contains("缺失市场基准价")));
    assert!(decision.warnings.iter().any(|w| w.contains("盈亏平衡价")));
}

/// 场景10：目标利润率仅作判定阈值，不参与定价计算。
/// 改变 target_margin 不应影响 my_price（有天花板时）。
#[test]
fn target_margin_only_affects_qualifies_not_price() {
    let mut i1 = sample_input_with_vat(0.02, 0.1667);
    i1.target_margin = 0.10; // 10%
    let d1 = decide_pricing(100.0, &i1);

    let mut i2 = sample_input_with_vat(0.02, 0.1667);
    i2.target_margin = 0.60; // 60% (高于实际毛利率 ~50.33%)
    let d2 = decide_pricing(100.0, &i2);

    // 售价必须相同（都是天花板价 100）
    assert_eq!(d1.my_price, d2.my_price);
    assert_eq!(d1.my_price, 100.0);
    // 但 qualifies 不同
    assert!(d1.qualifies, "10% 门槛应通过");
    assert!(!d2.qualifies, "60% 门槛不应通过");
}

/// 场景11：竞品利润只由竞品参照售价与我方成本决定：同一参照价下结果恒定。
#[test]
fn competitor_profit_depends_only_on_reference_price() {
    let input = PricingInput {
        source_price: 60.0,
        domestic_logistics: 5.0,
        intl_logistics: 20.0,
        agent_fee: 2.0,
        other_fee: 3.0,
        return_reserve_rate: 0.0,
        fx_buffer_rate: 0.0,
        packaging_fee: 0.0,
        ogl_electronic_service_fee_rub: 0.0,
        category_commission_rate: 0.10,
        ad_fee_rate: 0.05,
        withdrawal_fee_rate: 0.02,
        payment_processing_fee_rate: 0.0,
        vat_rate: 0.1667,
        target_margin: 0.30,
    };
    // reference=93.6，成本=90，变量费率=0.3367
    // profit = 93.6 - 90 - 93.6*0.3367 = 3.6 - 31.515 = -27.915
    let profit = competitor_profit_at(93.6, &input);
    assert!(
        (profit - (-27.92)).abs() < 0.05,
        "竞品利润应约为 -27.92，实际 {}",
        profit
    );
    assert!(
        competitor_profit_at(200.0, &input) > 0.0,
        "参照价高于成本时应为正利润"
    );
    assert_eq!(competitor_profit_at(0.0, &input), 0.0);
}

/// 场景12：市场天花板定价口径保持不变。
#[test]
fn market_ceiling_average_of_two_prices() {
    assert_eq!(market_ceiling_rub(300.0, 200.0), 250.0);
    assert_eq!(market_ceiling_rub(299.0, 318.0), 308.5);
}

#[test]
fn market_ceiling_single_or_no_valid_price() {
    assert_eq!(market_ceiling_rub(300.0, 0.0), 300.0);
    assert_eq!(market_ceiling_rub(0.0, 200.0), 200.0);
    assert_eq!(market_ceiling_rub(300.0, -1.0), 300.0);
    assert_eq!(market_ceiling_rub(-1.0, -1.0), 0.0);
}

#[test]
fn competitor_reference_prefers_follow_lowest_then_collection() {
    assert_eq!(competitor_reference_rmb(600.0, 400.0, 0.08), 32.0);
    assert_eq!(competitor_reference_rmb(600.0, 0.0, 0.08), 48.0);
    assert_eq!(competitor_reference_rmb(0.0, 0.0, 0.08), 0.0);
    assert_eq!(competitor_reference_rmb(600.0, 400.0, 0.0), 0.0);
}

/// 场景13：OGL 电子服务费计算正确
#[test]
fn ogl_electronic_service_fee_formula() {
    assert_eq!(calc_ogl_electronic_service_fee_rub(500.0), 15.0); // 500*2%=10 < 15 → 15
    assert_eq!(calc_ogl_electronic_service_fee_rub(1000.0), 20.0); // 1000*2%=20
    assert_eq!(calc_ogl_electronic_service_fee_rub(15000.0), 200.0); // 15000*2%=300 > 200 → 200
    assert_eq!(calc_ogl_electronic_service_fee_rub(750.0), 15.0); // 750*2%=15
}

/// 场景14：变量费率合计正确包含 VAT
#[test]
fn variable_rate_includes_vat() {
    let i = PricingInput {
        source_price: 0.0,
        domestic_logistics: 0.0,
        intl_logistics: 0.0,
        agent_fee: 0.0,
        other_fee: 0.0,
        packaging_fee: 0.0,
        ogl_electronic_service_fee_rub: 0.0,
        category_commission_rate: 0.10,
        ad_fee_rate: 0.05,
        withdrawal_fee_rate: 0.02,
        payment_processing_fee_rate: 0.025,
        return_reserve_rate: 0.03,
        fx_buffer_rate: 0.02,
        vat_rate: 0.1667,
        target_margin: 0.2,
    };
    let vrate = variable_rate(&i);
    // 0.10 + 0.05 + 0.02 + 0.025 + 0.03 + 0.02 + 0.1667 = 0.4117
    assert!(
        (vrate - 0.4117).abs() < 0.0001,
        "变量费率合计应为 0.4117，实际 {}",
        vrate
    );
}

// ── 建议定价 suggest_price（按目标净利率反推售价，2027 俄罗斯站点口径）──────

fn suggest_input(c: f64, s: f64, rc: f64, m: f64, loss: f64) -> SuggestPriceInput {
    SuggestPriceInput {
        cost_cny: c,
        freight_cny: s,
        commission_rate: rc,
        target_margin: m,
        loss_rate: loss,
        rub_per_cny: RUB_PER_CNY,
    }
}

fn sp(input: &SuggestPriceInput) -> f64 {
    let v = suggest_price(input);
    assert_eq!(v["ok"], true, "应成功，实际 {}", v);
    v["suggested_price"].as_f64().unwrap()
}

/// 用户文档 4 个 golden case：低价段 / 常规段×2 / 高价段。
#[test]
fn test_suggest_price_golden_cases() {
    let cases = [
        ("低价轻小件", 20.0, 7.84, 0.15, 0.15, 56.15, "low"),
        ("中价标准件", 80.0, 34.84, 0.15, 0.15, 229.83, "regular"),
        ("中价计抛件", 120.0, 84.02, 0.15, 0.15, 408.31, "regular"),
        ("高价大件", 450.0, 93.88, 0.15, 0.15, 1080.95, "high"),
    ];
    for (name, c, s, rc, m, expected, band) in cases {
        let v = suggest_price(&suggest_input(c, s, rc, m, 0.0));
        assert_eq!(v["ok"], true, "{}", name);
        let p = v["suggested_price"].as_f64().unwrap();
        // 文档示例数字经四舍五入（如高价段 1080.95 vs 公式 1080.89），容差 0.10。
        assert!(
            (p - expected).abs() <= 0.10,
            "{}: 期望 {} 实际 {}",
            name,
            expected,
            p
        );
        assert_eq!(v["band"].as_str().unwrap(), band, "{} 区间", name);
        assert_eq!(
            v["self_check"]["band_consistent"], true,
            "{} 区间自洽",
            name
        );
        assert_eq!(
            v["self_check"]["within_tolerance"], true,
            "{} 净利率自洽",
            name
        );
    }
}

/// 进口 VAT 必须用 0.1803 常量，不是 config::vat_rate 的 0.1667。
#[test]
fn test_suggest_price_uses_import_vat_constant() {
    let input = suggest_input(80.0, 34.84, 0.15, 0.15, 0.0);
    let v = suggest_price(&input);
    let p = v["suggested_price"].as_f64().unwrap();
    let vat_amt = v["breakdown"]["vat_import_amt"].as_f64().unwrap();
    assert!(
        (vat_amt - p * 0.1803).abs() < 0.02,
        "VAT 应按 18.03% 扣，实际 {}",
        vat_amt
    );
    assert!(
        (vat_amt - p * 0.1667).abs() > 1.0,
        "不得误用上架申报 VAT 16.67%"
    );
}

/// 常规段服务费 = 售价×2%（进分母）；低/高价段固定值进分子。
#[test]
fn test_suggest_price_service_fee_modes() {
    // 常规段
    let v = suggest_price(&suggest_input(80.0, 34.84, 0.15, 0.15, 0.0));
    assert_eq!(v["service_fee_mode"], "percent");
    let p = v["suggested_price"].as_f64().unwrap();
    let fee = v["service_fee_cny"].as_f64().unwrap();
    assert!((fee - p * 0.02).abs() < 0.02, "常规段服务费应为售价2%");
    // 低价段固定 15/11.2
    let v = suggest_price(&suggest_input(20.0, 7.84, 0.15, 0.15, 0.0));
    assert_eq!(v["service_fee_mode"], "fixed_low");
    assert!((v["service_fee_cny"].as_f64().unwrap() - 15.0 / 11.2).abs() < 0.01);
    // 高价段固定 200/11.2
    let v = suggest_price(&suggest_input(450.0, 93.88, 0.15, 0.15, 0.0));
    assert_eq!(v["service_fee_mode"], "fixed_high");
    assert!((v["service_fee_cny"].as_f64().unwrap() - 200.0 / 11.2).abs() < 0.01);
}

/// 分段边界：用常规试算价判定区间，67/893 为边界。
#[test]
fn test_suggest_price_band_boundaries() {
    // 常规价约 60 (<67) → low
    let v = suggest_price(&suggest_input(30.0, 0.0, 0.15, 0.15, 0.0));
    assert_eq!(v["band"], "low");
    // 常规价约 80 (67~893) → regular
    let v = suggest_price(&suggest_input(40.0, 0.0, 0.15, 0.15, 0.0));
    assert_eq!(v["band"], "regular");
    // 常规价 >893 → high
    let v = suggest_price(&suggest_input(600.0, 100.0, 0.05, 0.02, 0.0));
    assert_eq!(v["band"], "high");
}

/// 损耗预留越大，建议价越高（分母减小）。
#[test]
fn test_suggest_price_loss_monotonic() {
    let p0 = sp(&suggest_input(80.0, 34.84, 0.15, 0.15, 0.0));
    let p5 = sp(&suggest_input(80.0, 34.84, 0.15, 0.15, 0.05));
    assert!(p5 > p0, "损耗 5% 时建议价应高于 0 损耗：{} vs {}", p5, p0);
}

/// 非法参数：分母非正 / 负成本 / m>=1 → ok:false，不返回 NaN。
#[test]
fn test_suggest_price_invalid_params() {
    for input in [
        suggest_input(80.0, 34.84, 0.7, 0.2, 0.0), // rc+m+loss 逼近上限
        suggest_input(-10.0, 5.0, 0.15, 0.15, 0.0), // 负成本
        suggest_input(80.0, 34.84, 0.15, 1.0, 0.0), // m>=1
    ] {
        let v = suggest_price(&input);
        assert_eq!(v["ok"], false, "应拒绝非法输入: {:?}", input);
        assert!(v.get("error").is_some(), "应返回错误信息");
    }
}

#[test]
fn test_floor_price_at_margin_matches_actual_margin() {
    let i = sample_input_with_vat(0.02, 0.1803);
    // fixed=16, vrate=0.10+0.05+0.02+0.1803=0.3503, min_margin=0.05 -> denom=0.5997
    let floor = floor_price_at_margin(&i, 0.05);
    assert!(floor.is_finite() && floor > breakeven_price(&i));
    let actual = actual_margin_at(floor, &i);
    assert!(
        (actual - 0.05).abs() < 1e-6,
        "按保底价正算净利率应精确等于 5%，实际={actual}"
    );

    let impossible = floor_price_at_margin(&i, 0.70);
    assert!(!impossible.is_finite(), "分母<=0 应返回 INFINITY");
}

#[test]
fn test_expected_return_loss_cny_bounds() {
    assert_eq!(expected_return_loss_cny(0.0, 20.0, 5.0, 30.0, 0.5), 0.0);
    assert_eq!(expected_return_loss_cny(-0.1, 20.0, 5.0, 30.0, 0.5), 0.0);
    // r=0.10, intl=20, dom=5, src=30, beta=0.5 -> 0.1 * (20 + 5 + 15) = 4.0
    let loss = expected_return_loss_cny(0.10, 20.0, 5.0, 30.0, 0.5);
    assert!(
        (loss - 4.0).abs() < 1e-6,
        "期望退货沉没成本应为 4.0，实际={loss}"
    );
}
