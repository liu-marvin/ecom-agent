//! `fixed_attribute_binder.rs` 中 `mod tests` 的测试代码。
//!
//! 从生产文件抽出，避免实现与测试混排；模块内 `use super::*;` 指向原生产模块，
//! 语义与抽出前一致。

use super::*;

#[test]
fn test_bind_brand_from_product_column() {
    let product = json!({ "brand": "MICHELIN" });
    let (out, stat) = bind(&product, &[]);
    assert_eq!(stat.bound_fixed, 1);
    let a = &out[0];
    assert_eq!(a.get("id").unwrap(), &json!(85));
    assert_eq!(a.get("complex_id").unwrap(), &json!(0));
    assert_eq!(a["values"][0]["value"], "MICHELIN");
    assert!(is_bound(a));
}

#[test]
fn test_bind_brand_from_characteristics_mapped() {
    let product = json!({ "characteristics_mapped": { "brand": "Ворлд Комфорт" } });
    let (out, stat) = bind(&product, &[]);
    assert_eq!(stat.bound_fixed, 1);
    assert_eq!(out[0]["values"][0]["value"], "Ворлд Комфорт");
}

/// AI fallback 的 `Бренд`（id=-3）必须被绑回 85 —— 这是「6 条属性全不可提交」的转折点。
#[test]
fn test_bind_ai_fallback_brand_by_name() {
    let ai = vec![json!({
        "_fallback": true, "_fallback_name": "Бренд", "complex_id": 0, "id": -3,
        "values": [{ "value": "Ворлд Комфорт" }]
    })];
    let (out, stat) = bind(&json!({}), &ai);
    assert_eq!(stat.bound_by_name, 1, "Бренд 应命中 85");
    assert_eq!(stat.unbound, 0);
    assert_eq!(out[0].get("id").unwrap(), &json!(85));
    assert_eq!(out[0]["values"][0]["value"], "Ворлд Комфорт");
}

#[test]
fn test_bind_ai_fallback_chinese_brand_name() {
    let ai = vec![json!({
        "id": -3, "name": "品牌", "values": [{ "value": "GP" }]
    })];
    let (out, stat) = bind(&json!({}), &ai);
    assert_eq!(stat.bound_by_name, 1, "中文「品牌」也应命中 85");
    assert_eq!(out[0].get("id").unwrap(), &json!(85));
}

/// 未命中的 fallback 必须保留原值但标记不可提交 —— 不能静默丢弃（人工还要看），
/// 也不能放进 payload（会被 Ozon 拒）。
#[test]
fn test_unmatched_fallback_marked_unbound() {
    let ai = vec![json!({
        "id": -1, "name": "Тип", "values": [{ "value": "Головной убор" }]
    })];
    let (out, stat) = bind(&json!({}), &ai);
    assert_eq!(stat.unbound, 1);
    assert_eq!(out[0].get("_unbound").unwrap(), &json!(true));
    assert_eq!(
        out[0]["values"][0]["value"], "Головной убор",
        "原值必须保留"
    );
    assert!(strip_unbound(&out).is_empty(), "提交前必须被剥离");
}

/// 已有真属性优先：绑定器不得覆盖人工/AI 已绑定的结果。
#[test]
fn test_existing_real_attribute_wins() {
    let ai = vec![
        json!({ "id": 85, "complex_id": 0, "values": [{ "value": "人工指定" }] }),
        json!({ "id": -3, "name": "Бренд", "values": [{ "value": "AI 猜的" }] }),
    ];
    let product = json!({ "brand": "采集品牌" });
    let (out, stat) = bind(&product, &ai);
    assert_eq!(stat.kept, 1);
    assert_eq!(stat.bound_fixed, 0, "85 已被占用，不应再构造");
    // 同 ID 被占用时 fallback 也应让位，而不是强行追加
    assert_eq!(out.len(), 2);
    assert_eq!(out[0]["values"][0]["value"], "人工指定");
}

#[test]
fn test_blank_brand_not_emitted() {
    let (out, stat) = bind(&json!({ "brand": "  " }), &[]);
    assert_eq!(stat.bound_fixed, 0);
    assert!(out.is_empty());
}

#[test]
fn test_strip_unbound_keeps_only_real_ids() {
    let attrs = vec![
        json!({ "id": 85, "values": [{ "value": "GP" }] }),
        json!({ "id": -1, "values": [{ "value": "x" }] }),
        json!({ "id": 0, "values": [{ "value": "y" }] }),
        json!({ "id": 90, "_unbound": true, "values": [{ "value": "z" }] }),
    ];
    let kept = strip_unbound(&attrs);
    assert_eq!(kept.len(), 1);
    assert_eq!(kept[0].get("id").unwrap(), &json!(85));
}

#[test]
fn test_stat_submittable() {
    let s = BindStat {
        kept: 2,
        bound_fixed: 1,
        bound_by_name: 1,
        unbound: 3,
    };
    assert_eq!(s.submittable(), 4);
}

///  guarding：SUBMITTABLE 只允许 85。
///  将来若有人往里加 9454/4497，这条会失败 —— 那些是物流核算 ID，
///  且已有顶层字段，写进 attributes 会引发冲突。
#[test]
fn test_only_brand_is_submittable() {
    assert_eq!(SUBMITTABLE, &[attr_id::BRAND]);
}
