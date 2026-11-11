//! 面板金额解析单测：币种归一与数量单位（万 / 千分位空格）。

use super::{parse_rmb, parse_rub, parse_rub_amount};

/// 面板只给人民币时，必须按汇率折算成卢布，不能把 5323.11 当卢布入库。
/// 真实样例：Ozon 页「от 64 844 ₽」，毛子面板「跟卖最低价: ¥5323.11」。
#[test]
fn test_parse_rub_amount_cny_only_converts_to_rub() {
    let rate = 0.08209; // 1 RUB ≈ 0.08209 CNY
    let rub = parse_rub_amount("¥5323.11", rate);
    assert!(
        (rub - 64844.0).abs() < 2.0,
        "¥5323.11 应按汇率折算为约 64844 卢布, got {}",
        rub
    );
}

/// 汇率未知时不返回猜测值：宁可「未采到」，也不能写一个偏小约 12 倍的假价格。
#[test]
fn test_parse_rub_amount_returns_zero_when_rate_missing() {
    assert_eq!(parse_rub_amount("¥5323.11", 0.0), 0.0);
}

/// 带卢布符号的金额按原样解析，千分位空格不能被截断成 64。
#[test]
fn test_parse_rub_amount_with_rub_symbol_keeps_thousand_sep() {
    assert_eq!(parse_rub_amount("₽64 844", 0.08209), 64844.0);
    // 双币种文案：以卢布为准，且不被后面的 ¥ 干扰
    assert_eq!(parse_rub_amount("₽64 844 ≈ ¥5 323.11", 0.08209), 64844.0);
}

/// 「万」单位：卢布与人民币两侧都要展开，否则 9.57万 会被读成 9.57。
#[test]
fn test_parse_amount_expands_wan_for_both_currencies() {
    assert_eq!(parse_rub("₽116.74万 ≈ ¥9.57万"), 1167400.0);
    assert_eq!(parse_rmb("₽116.74万 ≈ ¥9.57万"), 95700.0);
    // 无「万」时行为不变
    assert_eq!(parse_rmb("₽9.01万 ≈ ¥7815.74"), 7815.74);
}
