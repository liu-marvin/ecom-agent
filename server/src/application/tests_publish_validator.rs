//! `publish_validator.rs` 中 `mod tests` 的测试代码。
//!
//! 从生产文件抽出，避免实现与测试混排；模块内 `use super::*;` 指向原生产模块，
//! 语义与抽出前一致。

use super::*;
use serde_json::json;

fn valid_draft() -> Value {
    json!({
        "name": "Термос",
        "offer_id": "APT-1",
        "price": 1500.0,
        "vat": 0.2,
        "barcode": "4611111111111",
        "description_category_id": 17027813,
        "images": ["https://img/1.jpg"],
        "depth": 100.0,
        "width": 100.0,
        "height": 200.0,
        "weight": 350.0,
        "country_of_origin": "中国",
        "attributes": [
            {"id": 85, "complex_id": 0, "values":[{"value":"Нет бренда"}]},
            {"id": 23487, "complex_id": 0, "values":[{"value":"中国"}]}
        ],
        "extra_data": {}
    })
}

#[test]
fn test_valid_draft_passes() {
    let schema = json!([
        {"id": 85, "name": "Бренд", "is_required": true},
        {"id": 23487, "name": "Страна", "is_required": true},
        {"id": 9048, "name": "Модель", "is_important": true}
    ]);
    let r = validate_for_publish(&valid_draft(), schema.as_array().unwrap(), false);
    assert!(
        r.missing_required.is_empty(),
        "硬必填不应缺失: {:?}",
        r.missing_required
    );
    // 9048 是 important 但缺失 → missing_important 非空 → ok=false（B2 阈值）。
    assert_eq!(r.missing_important, vec!["Модель".to_string()]);
    assert!(!r.ok, "B2 阈值下 important 缺失应阻断");
    // review_needed 不影响 ok。
    assert!(!r.review_needed.is_empty());
}

#[test]
fn test_missing_item_required_blocks() {
    let mut d = valid_draft();
    d["name"] = json!("");
    d["price"] = json!(0.0);
    let r = validate_for_publish(&d, &[], false);
    assert!(r.missing_required.contains(&"name".to_string()));
    assert!(r.missing_required.contains(&"price".to_string()));
    assert!(!r.ok);
}

#[test]
fn test_negative_attribute_id_blocks() {
    let mut d = valid_draft();
    d["attributes"] = json!([{"id": -1, "values":[{"value":"x"}]}]);
    let r = validate_for_publish(&d, &[], false);
    assert!(r
        .missing_required
        .iter()
        .any(|s| s.starts_with("attributes[")));
    assert!(!r.ok);
}

/// 前端 ProductEditor 保存降级属性时用的是 `_fallback_name`（不是 `name`/`_name`）。
/// 归一化必须识别该别名，否则会被当成"无属性名"而误判为真正无效（进 missing_required）。
/// 注意：占位 ID（id<=0）本身仍需暴露——进 `review_needed` 提示人工补真实 ID，
/// 但不阻断发布（否则 Ozon schema API 不可用期间正常草稿全部无法上架）。
#[test]
fn test_fallback_name_alias_not_treated_as_invalid() {
    // 形态与前端 ProductEditor 保存的一致：{_fallback, _fallback_name, id:-1, values:[{value}]}
    let mut d = valid_draft();
    d["attributes"] = json!([
        {"_fallback": true, "_fallback_name": "Бренд", "complex_id": 0, "id": -1, "values":[{"value":"ДжиПи"}]},
        {"_fallback": true, "_fallback_name": "Тип", "complex_id": 0, "id": -2, "values":[{"value":"аккумулятор"}]}
    ]);
    let r = validate_for_publish_draft(&d, &[], false);
    // ① 不应被当成"真正无效"硬阻断
    assert!(
        !r.missing_required
            .iter()
            .any(|s| s.starts_with("attributes[")),
        "带 _fallback_name 的降级属性不应进 missing_required: {:?}",
        r.missing_required
    );
    // ② 但占位 ID 必须显式提示人工复核（不静默漏检）
    assert!(
        r.review_needed.contains(&"attributes[0].id".to_string())
            && r.review_needed.contains(&"attributes[1].id".to_string()),
        "占位 ID 应进 review_needed 提示补真实属性 ID: {:?}",
        r.review_needed
    );

    // ③ 归一化后必须带上 _name 且保留真实取值（不能被抹成空串）。
    let item = normalize_draft_to_item(&d);
    let attrs = item.get("attributes").and_then(|v| v.as_array()).unwrap();
    assert_eq!(attrs.len(), 2);
    assert_eq!(attrs[0]["_name"].as_str(), Some("Бренд"));
    assert_eq!(
        attrs[0]["values"][0]["value"].as_str(),
        Some("ДжиПи"),
        "归一化必须保留前端已有的 values，不能抹成空串"
    );
    assert_eq!(attrs[1]["_name"].as_str(), Some("Тип"));
}

/// AI 降级原始形态 `{name, value}`（无 id 字段）也不能静默通过：
/// 归一化后 id 为 -1，必须进 review_needed 提示补真实 ID。
#[test]
fn test_ai_fallback_name_value_form_flagged_for_review() {
    let mut d = valid_draft();
    d["attributes"] = json!([
        {"name": "Тип", "value": "аккумулятор"},
        {"name": "Емкость", "value": "2700 мАч"}
    ]);
    let r = validate_for_publish_draft(&d, &[], false);
    assert!(
        !r.missing_required
            .iter()
            .any(|s| s.starts_with("attributes[")),
        "有 name 的降级属性不应硬阻断: {:?}",
        r.missing_required
    );
    assert!(
        r.review_needed.contains(&"attributes[0].id".to_string())
            && r.review_needed.contains(&"attributes[1].id".to_string()),
        "AI 降级 {{name,value}} 形态的占位 ID 应进 review_needed: {:?}",
        r.review_needed
    );
}

/// 真实 Ozon 属性 ID（id>0）不应产生任何提示。
#[test]
fn test_real_attribute_id_produces_no_warning() {
    let mut d = valid_draft();
    d["attributes"] = json!([
        {"id": 85, "complex_id": 0, "values":[{"value":"GP"}]},
        {"id": 23487, "complex_id": 0, "values":[{"value":"中国"}]}
    ]);
    let r = validate_for_publish_draft(&d, &[], false);
    assert!(
        !r.review_needed.iter().any(|s| s.starts_with("attributes[")),
        "真实属性 ID 不应进 review_needed: {:?}",
        r.review_needed
    );
    assert!(
        !r.missing_required
            .iter()
            .any(|s| s.starts_with("attributes[")),
        "真实属性 ID 不应进 missing_required: {:?}",
        r.missing_required
    );
}

/// 真正无效（既无 id 也无任何 name 标记）仍必须阻断。
#[test]
fn test_unnamed_negative_attribute_still_blocks() {
    let mut d = valid_draft();
    d["attributes"] = json!([{"id": -1, "complex_id": 0, "values":[{"value":"x"}]}]);
    let r = validate_for_publish_draft(&d, &[], false);
    assert!(r
        .missing_required
        .iter()
        .any(|s| s.starts_with("attributes[")));
}

#[test]
fn test_complex_attributes_count_as_present() {
    let mut d = valid_draft();
    // 把 brand(85) 移入 complex_attributes，attributes 只剩 country(23487)。
    d["attributes"] = json!([{"id": 23487, "complex_id": 0, "values":[{"value":"中国"}]}]);
    d["complex_attributes"] = json!([
        {"id": 85, "complex_id": 100001, "attributes":[{"id": 85, "values":[{"value":"Нет бренда"}]}]}
    ]);
    let schema = json!([
        {"id": 85, "name": "Бренд", "is_required": true},
        {"id": 23487, "name": "Страна", "is_required": true}
    ]);
    let r = validate_for_publish(&d, schema.as_array().unwrap(), false);
    assert!(
        r.missing_required.is_empty(),
        "complex_attributes 中的属性应被识别为已存在: {:?}",
        r.missing_required
    );
}

#[test]
fn test_pdf_cert_required_blocks_when_empty() {
    let r = validate_for_publish(&valid_draft(), &[], true);
    assert!(r
        .missing_required
        .contains(&"pdf_list(证书必填)".to_string()));
    // pdf 不要求时不应阻断（其他项齐全）。
    let r2 = validate_for_publish(&valid_draft(), &[], false);
    assert!(!r2
        .missing_required
        .contains(&"pdf_list(证书必填)".to_string()));
}

#[test]
fn test_review_fields_from_commercial_override() {
    let mut d = valid_draft();
    d["extra_data"] = json!({"commercial": {"review_fields": ["sno", "video"]}});
    let r = validate_for_publish(&d, &[], false);
    assert_eq!(
        r.review_needed,
        vec!["sno".to_string(), "video".to_string()]
    );
}

// ─────────────────── 草稿形态归一化（normalize_draft_to_item）测试 ───────────────────

/// 真实草稿形态：尺寸在 `dimensions` 子对象、country 在 `extra_data.country_of_origin`、
/// `attributes` 是 AI 降级形态 `[{name, value}, ...]`。`validate_for_publish_draft` 包装函数
/// 必须把这些「藏在子对象里的数据」当成已就绪，不再误报。
#[test]
fn test_validate_for_publish_draft_normalizes_dimensions_subobject() {
    let draft = json!({
        "name": "Термос",
        "offer_id": "APT-1",
        "price": 1500.0,
        "vat": 0.2,
        "barcode": "4611111111111",
        "description_category_id": 17027813,
        "images": ["https://img/1.jpg"],
        "dimensions": {
            "length_mm": 100.0,
            "width_mm": 100.0,
            "height_mm": 200.0,
            "weight_g": 350.0,
        },
        "extra_data": {
            "country_of_origin": "中国"
        },
        "attributes": [{"name": "Бренд", "value": "Нет бренда"}]
    });
    // 不传 schema（空 schema → 不做属性级校验），只查 item 级硬必填。
    let r = validate_for_publish_draft(&draft, &[], false);
    assert!(
        r.missing_required.is_empty(),
        "真实草稿形态下硬必填不应缺失: {:?}",
        r.missing_required
    );
    assert!(r.ok, "硬必填齐备应通过: {:?}", r);
}

/// 草稿里 cm/kg（旧单位）也必须被归一化为 mm/g 命中。
#[test]
fn test_validate_for_publish_draft_falls_back_to_cm_kg() {
    let draft = json!({
        "name": "x",
        "offer_id": "o",
        "price": 1.0,
        "vat": 0.0,
        "barcode": "b",
        "description_category_id": 1,
        "images": ["a"],
        "dimensions": {
            "length_cm": 10.0,
            "width_cm": 5.0,
            "height_cm": 20.0,
            "weight_kg": 1.2,
        },
        "attributes": [{"name": "Бренд", "value": "Нет бренда"}],
        "extra_data": {"country_of_origin": "中国"}
    });
    let r = validate_for_publish_draft(&draft, &[], false);
    assert!(r.missing_required.is_empty(), "{:?}", r.missing_required);
}

/// `country_of_origin` 写在 `extra_data.country_of_origin`（草稿实际存储）必须识别。
/// 同时 schema 降级形态下按 name 匹配判定「已存在」。
#[test]
fn test_validate_for_publish_draft_country_and_name_matching() {
    let draft = json!({
        "name": "x",
        "offer_id": "o",
        "price": 1.0,
        "vat": 0.0,
        "barcode": "b",
        "description_category_id": 1,
        "images": ["a"],
        "dimensions": {"length_mm": 1, "width_mm": 1, "height_mm": 1, "weight_g": 1},
        "extra_data": {"country_of_origin": "中国"},
        "attributes": [
            {"name": "Бренд", "value": "Нет бренда"},
            {"name": "Страна производства", "value": "中国"}
        ]
    });
    let schema = json!([
        {"id": 0, "name": "Бренд", "is_required": true},
        {"id": 0, "name": "Страна производства", "is_required": true},
        {"id": 0, "name": "Тип", "is_important": true}
    ]);
    let r = validate_for_publish_draft(&draft, schema.as_array().unwrap(), false);
    assert!(
        r.missing_required.is_empty(),
        "降级形态下按 name 匹配应识别已存在: {:?}",
        r.missing_required
    );
    // Тип 缺失 → missing_important 非空 → ok=false
    assert_eq!(r.missing_important, vec!["Тип".to_string()]);
}

/// 真正的「数据缺失」必须仍然报缺，不能被归一化误掩盖。
#[test]
fn test_validate_for_publish_draft_real_missing_still_blocks() {
    // 草稿里 dimensions 是空对象（无 length_mm/weight_g/...）
    let draft = json!({
        "name": "",
        "offer_id": "",
        "price": 0.0,
        "vat": -1.0,
        "barcode": "",
        "description_category_id": 0,
        "images": [],
        "dimensions": {},
        "extra_data": {}
    });
    let r = validate_for_publish_draft(&draft, &[], false);
    // 至少应报：name / offer_id / price / vat / barcode / cat / images / depth / width / height / weight / country
    for field in [
        "name",
        "offer_id",
        "price",
        "vat",
        "barcode",
        "description_category_id",
        "images",
        "depth",
        "width",
        "height",
        "weight",
        "country_of_origin",
    ] {
        assert!(
            r.missing_required.iter().any(|s| s == field),
            "{} 应在 missing_required 中，实际: {:?}",
            field,
            r.missing_required
        );
    }
}
