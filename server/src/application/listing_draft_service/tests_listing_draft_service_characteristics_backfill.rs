//! `listing_draft_service.rs` 中 `mod characteristics_backfill_tests` 的测试代码。
//!
//! 从生产文件抽出，避免实现与测试混排；模块内 `use super::*;` 指向原生产模块，
//! 语义与抽出前一致。

use super::*;

/// 链路守卫：`characteristics_map` 把 raw 中文键提升成 product 顶层字段后，
/// `enrich_draft_from_product` 必须能直接取到 —— 这是「库里有值、表单全空」的根治点。
#[test]
fn test_enrich_reads_mapped_top_level_fields() {
    // 模拟 merge_into_product 之后的 product 形态
    let product = json!({
        "country_of_origin": "中国",
        "items_per_package": 2.0,
        "seller_code": "311341528",
        "warranty_period": "14 天",
        "group_name": "帽子",
        "material": "棉花",
        "brand": "GP",
    });
    let mut draft = json!({});
    enrich_draft_from_product(&mut draft, &product);

    assert_eq!(draft.get("country_of_origin").unwrap(), "中国");
    assert_eq!(draft.get("seller_code").unwrap(), "311341528");
    assert_eq!(draft.get("warranty_period").unwrap(), "14 天");
    assert_eq!(draft.get("group_name").unwrap(), "帽子");
    assert_eq!(draft.get("material").unwrap(), "棉花");
    assert_eq!(draft.get("brand").unwrap(), "GP");
    assert_eq!(draft.get("items_per_package").unwrap(), &json!(2.0));
}

/// 存量草稿回填的语义是「只补空缺」，已有值必须原样保留。
#[test]
fn test_enrich_does_not_override_existing_draft_values() {
    let product = json!({ "country_of_origin": "中国", "brand": "采集品牌" });
    let mut draft = json!({ "brand": "用户手填", "country_of_origin": "" });
    enrich_draft_from_product(&mut draft, &product);

    assert_eq!(draft.get("brand").unwrap(), "用户手填", "非空值不应被覆盖");
    // 空串视为空缺，应被回填
    assert_eq!(draft.get("country_of_origin").unwrap(), "中国");
}
