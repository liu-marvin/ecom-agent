//! `offer_stats` 单测：分位数口径、分类过滤、回退语义、核价基准统一与脏数据容错。

use super::*;
use serde_json::json;

fn offers(prices: &[(f64, DeliveryScope)]) -> Vec<FollowOffer> {
    prices
        .iter()
        .map(|(p, s)| FollowOffer::new(*p, *s))
        .collect()
}

#[test]
fn percentile_matches_excel_inc() {
    let v = vec![1.0, 2.0, 3.0, 4.0];
    assert_eq!(percentile(&v, 0.25), 1.75);
    assert_eq!(percentile(&v, 0.5), 2.5);
    assert_eq!(percentile(&v, 0.0), 1.0);
    assert_eq!(percentile(&v, 1.0), 4.0);
    assert_eq!(percentile(&[], 0.25), 0.0);
    assert_eq!(percentile(&[7.0], 0.25), 7.0);
}

#[test]
fn stats_all_four_values() {
    let o = offers(&[
        (100.0, DeliveryScope::CrossBorder),
        (200.0, DeliveryScope::CrossBorder),
        (300.0, DeliveryScope::CrossBorder),
        (400.0, DeliveryScope::CrossBorder),
    ]);
    let s = stats(&o, ScopeFilter::All);
    assert_eq!(s.sample, 4);
    assert_eq!(s.lowest, 100.0);
    assert_eq!(s.p25, 175.0);
    assert_eq!(s.p50, 250.0);
    assert_eq!(s.mean, 250.0);
    assert_eq!(s.max, 400.0);
    assert!(!s.fallback);
}

#[test]
fn scope_filter_excludes_other_delivery() {
    let o = offers(&[
        (502.0, DeliveryScope::CrossBorder),
        (601.0, DeliveryScope::CrossBorder),
        (700.0, DeliveryScope::CrossBorder),
        (900.0, DeliveryScope::CrossBorder),
        (861.0, DeliveryScope::Local),
        (1192.0, DeliveryScope::Local),
        (777.0, DeliveryScope::Unknown),
    ]);
    let cross = stats(&o, ScopeFilter::CrossBorder);
    assert_eq!(cross.total, 7);
    assert_eq!(cross.cross_border, 4);
    assert_eq!(cross.local, 2);
    assert_eq!(cross.unknown, 1);
    assert_eq!(cross.sample, 4);
    assert_eq!(cross.lowest, 502.0);
    assert_eq!(cross.max, 900.0);

    let local = stats(&o, ScopeFilter::Local);
    assert_eq!(local.sample, 2);
    assert_eq!(local.lowest, 861.0);

    let all = stats(&o, ScopeFilter::All);
    assert_eq!(all.sample, 7);
}

#[test]
fn empty_scope_falls_back_to_all_with_reason() {
    let o = offers(&[
        (100.0, DeliveryScope::CrossBorder),
        (200.0, DeliveryScope::CrossBorder),
    ]);
    let s = stats(&o, ScopeFilter::Local);
    assert_eq!(s.sample, 2, "本地无报价时应放宽到全部报价");
    assert_eq!(s.scope, "all");
    assert!(s.reason.contains("放宽"));
    assert!(!s.fallback, "放宽后能算出基准，不应判为旧口径回退");
}

#[test]
fn no_offers_falls_back_to_legacy_ceiling() {
    let (basis, s) = resolve_basis_rub(
        &[],
        1242.0,
        534.0,
        PricingStat::P25,
        ScopeFilter::CrossBorder,
    );
    assert_eq!(basis, 888.0, "(1242 + 534) / 2");
    assert!(s.fallback);
    assert!(s.reason.contains("回退"));
}

#[test]
fn parse_stat_default_is_p25() {
    assert_eq!(PricingStat::parse(""), PricingStat::P25);
    assert_eq!(PricingStat::parse("collection_price"), PricingStat::P25);
    assert_eq!(PricingStat::parse("p25"), PricingStat::P25);
    assert_eq!(PricingStat::parse("P50"), PricingStat::P50);
    assert_eq!(PricingStat::parse("mean"), PricingStat::Mean);
    assert_eq!(PricingStat::parse("lowest"), PricingStat::Lowest);
}

#[test]
fn scope_filter_default_is_cross_border() {
    assert_eq!(ScopeFilter::parse(""), ScopeFilter::CrossBorder);
    assert_eq!(ScopeFilter::parse("nonsense"), ScopeFilter::CrossBorder);
    assert_eq!(ScopeFilter::parse("cross_border"), ScopeFilter::CrossBorder);
    assert_eq!(ScopeFilter::parse("local"), ScopeFilter::Local);
}

#[test]
fn parse_offers_tolerates_string_double_encoded_and_bad_rows() {
    let raw = json!([
        {"price": 601.5, "scope": "cross_border", "seller": "A"},
        {"p": "1 242 ₽", "s": "local"},
        {"price": "12,97", "scope": "cross_border"},
        999.0,
        {"price": 0},
        {"price": "abc"},
        "garbage"
    ]);
    let out = parse_offers(Some(&raw));
    assert_eq!(out.len(), 4);
    assert_eq!(out[0].price, 601.5);
    assert_eq!(out[0].scope, DeliveryScope::CrossBorder);
    assert_eq!(out[1].price, 1242.0);
    assert_eq!(out[1].scope, DeliveryScope::Local);
    assert!((out[2].price - 12.97).abs() < 1e-9, "逗号小数位应正确解析");
    assert_eq!(out[3].scope, DeliveryScope::Unknown);

    let as_text = json!(serde_json::to_string(&raw).unwrap());
    assert_eq!(
        parse_offers(Some(&as_text)).len(),
        4,
        "TEXT 双重转义也要能读"
    );
    assert!(parse_offers(Some(&json!("[]"))).is_empty());
    assert!(parse_offers(None).is_empty());
}

#[test]
fn resolve_uses_picked_stat_not_mean() {
    // 离群高价把均值抬到 1633，P25 才是可用基准。
    let o = offers(&[
        (502.0, DeliveryScope::CrossBorder),
        (601.0, DeliveryScope::CrossBorder),
        (779.0, DeliveryScope::CrossBorder),
        (37894.0, DeliveryScope::CrossBorder),
    ]);
    let (p25, _) = resolve_basis_rub(
        &o,
        1242.0,
        534.0,
        PricingStat::P25,
        ScopeFilter::CrossBorder,
    );
    let (mean, _) = resolve_basis_rub(
        &o,
        1242.0,
        534.0,
        PricingStat::Mean,
        ScopeFilter::CrossBorder,
    );
    assert!(p25 < 700.0, "P25 不应被离群价污染: {}", p25);
    assert!(mean > 9000.0, "均值确实被污染，仅作对照: {}", mean);
}

/// 旧核价口径 collection_price / follow_lowest 不能被静默当成 P25：
/// 入库 / 实时核价 / 货源重算现在共用 resolve_basis_for。
#[test]
fn legacy_basis_is_not_silently_treated_as_p25() {
    let o = offers(&[
        (100.0, DeliveryScope::CrossBorder),
        (200.0, DeliveryScope::CrossBorder),
        (300.0, DeliveryScope::CrossBorder),
        (400.0, DeliveryScope::CrossBorder),
    ]);
    let (by_collection, _) =
        resolve_basis_for("collection_price", &o, 999.0, 502.0, ScopeFilter::All);
    assert_eq!(by_collection, 999.0, "按采集价必须直取采集价");
    let (by_follow, _) = resolve_basis_for("follow_lowest", &o, 999.0, 502.0, ScopeFilter::All);
    assert_eq!(by_follow, 100.0, "逐条报价更低时必须使用实际最低报价");
    let (p25, st) = resolve_basis_for("p25", &o, 999.0, 502.0, ScopeFilter::All);
    assert_eq!(p25, 175.0, "p25 口径仍走报价分布");
    assert!(!st.fallback);
}

/// 无报价分布时统计口径回退平均天花板，legacy 口径不受影响。
#[test]
fn no_offers_falls_back_to_average_ceiling() {
    let (basis, st) = resolve_basis_for("p25", &[], 1234.0, 502.0, ScopeFilter::CrossBorder);
    assert_eq!(basis, 868.0);
    assert!(st.fallback);
    let (legacy, _) =
        resolve_basis_for("follow_lowest", &[], 1234.0, 0.0, ScopeFilter::CrossBorder);
    assert_eq!(legacy, 0.0, "跟卖最低价缺失时禁止回退采集价");
}
