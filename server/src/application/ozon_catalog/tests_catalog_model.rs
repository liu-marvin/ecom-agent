//! [`super::model`] 的单元测试：宽松类型解析与两源属性归一化。

use super::*;
use serde_json::json;

#[test]
fn as_i64_loose_accepts_number_and_string() {
    assert_eq!(as_i64_loose(Some(&json!(8292))), Some(8292));
    // Cookie 源实测：id / dictionary_id / sort_order 全是字符串。
    assert_eq!(as_i64_loose(Some(&json!("8292"))), Some(8292));
    assert_eq!(as_i64_loose(Some(&json!(" 40 "))), Some(40));
    assert_eq!(as_i64_loose(Some(&json!("0"))), Some(0));
}

#[test]
fn as_i64_loose_rejects_non_numeric() {
    assert_eq!(as_i64_loose(Some(&json!("abc"))), None);
    assert_eq!(as_i64_loose(Some(&json!(true))), None);
    assert_eq!(as_i64_loose(Some(&json!(null))), None);
    assert_eq!(as_i64_loose(Some(&json!({}))), None);
    assert_eq!(as_i64_loose(None), None);
}

#[test]
fn as_f64_loose_handles_comma_decimal() {
    assert_eq!(as_f64_loose(Some(&json!(1.5))), Some(1.5));
    assert_eq!(as_f64_loose(Some(&json!("1.5"))), Some(1.5));
    assert_eq!(as_f64_loose(Some(&json!("1,5"))), Some(1.5));
    assert_eq!(as_f64_loose(Some(&json!("x"))), None);
}

#[test]
fn as_bool_loose_accepts_three_forms() {
    assert_eq!(as_bool_loose(Some(&json!(true))), Some(true));
    assert_eq!(as_bool_loose(Some(&json!(1))), Some(true));
    assert_eq!(as_bool_loose(Some(&json!(0))), Some(false));
    assert_eq!(as_bool_loose(Some(&json!("true"))), Some(true));
    assert_eq!(as_bool_loose(Some(&json!("0"))), Some(false));
    assert_eq!(as_bool_loose(Some(&json!("maybe"))), None);
}

#[test]
fn as_string_loose_keeps_numbers_as_text() {
    assert_eq!(as_string_loose(Some(&json!("ru"))), "ru");
    assert_eq!(as_string_loose(Some(&json!(42))), "42");
    assert_eq!(as_string_loose(Some(&json!(true))), "true");
    assert_eq!(as_string_loose(Some(&json!(null))), "");
    assert_eq!(as_string_loose(None), "");
}

/// Cookie 源属性：字符串数值必须被正确解析，不能静默变 0。
#[test]
fn cookie_attribute_parses_string_numbers() {
    let raw = json!({
        "id": "8292",
        "name": "Объединить на одной карточке",
        "key": "ModelName",
        "type": "Boolean",
        "is_required": false,
        "is_collection": false,
        "dictionary_id": "0",
        "sort_order": "40",
        "max_length": "0",
        "attribute_complex_id": "0",
        "unit_id": "0",
        "bool_flags": { "affects_price": false },
        "valid_symbols_mask": "",
    });
    let a = CatalogAttribute::from_seller_cookie(&raw);
    assert_eq!(a.id, 8292, "字符串 id 必须解析为整数，否则属性 id 全变 0");
    assert_eq!(a.sort_order, 40);
    assert_eq!(a.key, "ModelName");
    assert_eq!(a.attr_type, "Boolean");
    assert!(!a.is_required);
    // Cookie 源无 is_important，必须恒 false。
    assert!(!a.is_important);
    assert_eq!(a.bool_flags, json!({ "affects_price": false }));
}

/// Seller API 源属性：`complex_id` 命名不同，且独有 `is_important`。
#[test]
fn seller_api_attribute_maps_complex_id_and_important() {
    let raw = json!({
        "id": 4295,
        "name": "Российский размер",
        "key": "RussianSizeClothes",
        "is_required": true,
        "is_collection": true,
        "is_important": true,
        "dictionary_id": 835,
        "complex_id": 7,
        "complex_name": "Размер",
    });
    let a = CatalogAttribute::from_seller_api(&raw);
    assert_eq!(a.id, 4295);
    assert_eq!(a.complex_id, 7);
    assert_eq!(a.complex_name, "Размер");
    assert!(a.is_required);
    assert!(a.is_collection);
    assert!(a.is_important);
    assert_eq!(a.dictionary_id, 835);
}

/// 两源归一化后，除 `is_important` 外结构必须一致。
#[test]
fn both_sources_normalize_to_same_shape() {
    let api = CatalogAttribute::from_seller_api(&json!({
        "id": 85, "name": "Бренд", "key": "Brand", "is_required": true,
    }));
    let cookie = CatalogAttribute::from_seller_cookie(&json!({
        "id": "85", "name": "Бренд", "key": "Brand", "is_required": "true",
    }));
    assert_eq!(api.id, cookie.id);
    assert_eq!(api.name, cookie.name);
    assert_eq!(api.key, cookie.key);
    assert_eq!(api.is_required, cookie.is_required);
    // 序列化后的字段集合必须完全相同（仅取值可不同）。
    let api_keys = field_keys(&api.to_value());
    let cookie_keys = field_keys(&cookie.to_value());
    assert_eq!(api_keys, cookie_keys);
}

fn field_keys(v: &Value) -> Vec<String> {
    let mut keys: Vec<String> = v
        .as_object()
        .map(|o| o.keys().cloned().collect())
        .unwrap_or_default();
    keys.sort();
    keys
}

/// `to_value` 必须同时输出两个 complex_id 别名，兼容既有读方。
#[test]
fn to_value_exposes_both_complex_id_aliases() {
    let a = CatalogAttribute::from_seller_api(&json!({ "id": 1, "complex_id": 9 }));
    let v = a.to_value();
    assert_eq!(v.get("complex_id").and_then(|x| x.as_i64()), Some(9));
    assert_eq!(
        v.get("attribute_complex_id").and_then(|x| x.as_i64()),
        Some(9)
    );
}

#[test]
fn dictionary_values_normalized_across_sources() {
    let cookie = CatalogAttribute::from_seller_cookie(&json!({
        "id": 1,
        "dictionary_values": [
            { "id": "100", "value": "Красный", "extra": "drop" },
            { "id": 200, "value": "Синий" },
            { "value": "no id" },
        ],
    }));
    assert_eq!(cookie.dictionary_values.len(), 2, "缺 id 的字典值应被丢弃");
    assert_eq!(
        cookie.dictionary_values[0],
        json!({ "id": 100, "value": "Красный" })
    );
    assert_eq!(cookie.dictionary_values[1]["id"], json!(200));
}

#[test]
fn extract_attributes_handles_all_response_shapes() {
    let shape1 = json!({ "result": { "attributes": [{ "id": 1 }] } });
    assert_eq!(extract_attributes(&shape1).len(), 1);

    let shape2 = json!({ "result": [{ "attributes": [{ "id": 1 }, { "id": 2 }] }] });
    assert_eq!(extract_attributes(&shape2).len(), 2);

    let shape3 = json!({ "result": [{ "id": 1 }, { "id": 2 }] });
    assert_eq!(extract_attributes(&shape3).len(), 2);

    let shape4 = json!({ "attributes": [{ "id": 1 }] });
    assert_eq!(extract_attributes(&shape4).len(), 1);

    assert!(extract_attributes(&json!({ "result": {} })).is_empty());
    assert!(extract_attributes(&json!({})).is_empty());
}

#[test]
fn catalog_node_display_name_falls_back_across_languages() {
    let mut n = CatalogNode {
        name_ru: "Одежда".into(),
        ..Default::default()
    };
    assert_eq!(n.display_name("ru"), "Одежда");
    // zh 缺失时回退 ru，避免编辑页显示空白。
    assert_eq!(n.display_name("zh"), "Одежда");

    n.name_zh = "服装".into();
    assert_eq!(n.display_name("zh"), "服装");
    assert_eq!(n.display_name("ru"), "Одежда");
}

#[test]
fn catalog_node_selectable_requires_type_id() {
    let mut n = CatalogNode::default();
    assert!(!n.is_selectable(), "中间节点 type_id=0 不可选");
    n.type_id = 971010854;
    assert!(n.is_selectable());
}
