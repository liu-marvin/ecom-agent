//! 存量草稿回填不能丢字段（`extra_data` 读出形态兼容）。
//!
//! 事故背景：`db::to_json` 会把以 `{` 开头的文本自动反序列化成 `Value::Object`，
//! 而回填曾只用 `as_str()` 取原值 → 拿到 `None` → before 退化成 `{}` →
//! 回填后整块 `UPDATE` 把草稿原有字段全部抹掉（实测 29 个键被压成 4 个，
//! `brand` / `package_weight_g` / `tnved_code` 等一次性丢失）。

use serde_json::{json, Value};

use super::product_enrich::{enrich_draft_from_product, parse_extra_data};

/// 对象形态：直接可用，不能被吞成空对象。
#[test]
fn parse_extra_data_keeps_object() {
    let obj = json!({"brand": "Rye Field Model", "tnved_code": "9503009900"});
    let parsed = parse_extra_data(Some(&obj));
    assert_eq!(parsed, obj);
}

/// 字符串形态：按 JSON 解析。
#[test]
fn parse_extra_data_parses_string() {
    let raw = Value::String(r#"{"brand":"RFM"}"#.to_string());
    assert_eq!(parse_extra_data(Some(&raw)), json!({"brand": "RFM"}));
}

/// 缺失 / Null / 非法字符串一律退化为空对象，不 panic。
#[test]
fn parse_extra_data_handles_empty() {
    assert_eq!(parse_extra_data(None), json!({}));
    assert_eq!(parse_extra_data(Some(&Value::Null)), json!({}));
    assert_eq!(
        parse_extra_data(Some(&Value::String("not json".into()))),
        json!({})
    );
}

/// 回填只补空缺：已有 29 个键的草稿，回填后键集合不缩小。
#[test]
fn backfill_does_not_drop_existing_keys() {
    let existing = json!({
        "brand": "Rye Field Model",
        "category_name": "Военная техника и оружие",
        "model_name": "5792081929",
        "seller_code": "RM-5165",
        "target_audience": "Взрослые",
        "shelf_life_days": "",
        "configuration": "Без клея в комплекте",
        "warranty_period": "12",
        "ozon_video": "",
        "pdf_file_name": "",
        "tnved_code": "9503009900",
        "product_weight_g": 1500,
        "items_per_package": 1,
        "original_factory_quantity": 1,
        "uei_quantity": 1,
        "group_name": "Танки",
        "material": "ABS пластик",
        "uv_feature": "",
        "child_max_age": 18,
        "child_min_age": 14,
        "country_of_origin": "Китай",
        "pdf_file": "",
        "dangerous_goods_class": "",
        "source_notes": "",
        "package_weight_g": 1600,
        "subject_tags": ["модель"],
        "package_dimensions": {"length": 38, "width": 26, "height": 12},
        "rich_content": "",
        "source_address": "https://detail.1688.com/offer/123.html"
    });
    let key_count = existing.as_object().unwrap().len();
    assert_eq!(key_count, 29);

    let product = json!({
        "id": 759,
        "sku": 5792081929_i64,
        "characteristics": {
            "configuration": "Без клея в комплекте",
            "country_of_origin": "Китай",
            "material": "ABS пластик"
        },
        "rich_description": "{\"kind\":\"images\",\"images\":[\"https://ir-20.ozonstatic.cn/s3/a.jpg\"],\"html\":\"<img src=\\\"https://ir-20.ozonstatic.cn/s3/a.jpg\\\" />\"}"
    });

    let mut work = existing.clone();
    enrich_draft_from_product(&mut work, &product);

    let after = work.as_object().unwrap();
    // 键一个都不能少
    for key in existing.as_object().unwrap().keys() {
        assert!(after.contains_key(key), "回填后丢失字段: {}", key);
    }
    // 已有非空值不被覆盖
    assert_eq!(work["brand"], json!("Rye Field Model"));
    assert_eq!(work["package_weight_g"], json!(1600));
    // 空缺字段被补上
    assert!(!work["rich_content"].as_str().unwrap_or("x").is_empty());
}
