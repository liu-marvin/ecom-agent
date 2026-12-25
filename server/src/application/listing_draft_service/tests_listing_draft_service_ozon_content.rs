//! 回归（2026-11-07）：编辑页已有的数据没上传 Ozon、变体 SKU 缺失、SKU 价格币种混用。
//!
//! 事故根因：
//! 1. `/v3/product/import` 的 item **没有** `description` / `variants` / `rich_content`
//!    这些字段；商品描述必须走属性 `4191 Аннотация`（Rich 走 `11254`），
//!    变体必须展开成多个 item（相同 `9048` + 不同的 `10096 Цвет товара`）。
//! 2. `extra_data` 里的原产国 / HS / 保修 / 数量等中文键从未映射成 Ozon 属性 ID，
//!    因此后台「隐藏特征」全空、内容评级 0 分。
//! 3. SKU 子表价格回落用了人民币 `my_price`，与主草稿的卢布口径混用。

use serde_json::{json, Value};

use super::draft_payload::draft_price_rub_with_rate;
use super::ozon_content::{
    content_attributes, variant_color_id, ATTR_ANNOTATION, ATTR_COLOR, ATTR_COUNTRY,
    ATTR_MODEL_GROUP, ATTR_RICH_JSON,
};
use super::ozon_variants::expand_variant_items;
use super::ListingDraftService;

fn sample_draft() -> Value {
    json!({
        "id": 1,
        "offer_id": "3740778074",
        "name": "радиоконструктор fm радио diy набор",
        "description": "Подходит для начинающих радиолюбителей.",
        "description_category_id": 17028981,
        "type_id": 970988171,
        "price": 101.97,
        "old_price": 0,
        "currency_code": "CNY",
        "vat": 0,
        "images": ["https://example.com/1.jpg"],
        "primary_image": "https://example.com/1.jpg",
        "dimensions": {"length_mm": 180.0, "width_mm": 150.0, "height_mm": 50.0, "weight_g": 120.0},
        "attributes": [
            {"complex_id": 0, "id": 85, "values": [{"dictionary_value_id": 5674197, "value": "OEM"}]},
            {"complex_id": 0, "id": 8229, "values": [{"value": "Радиоконструктор"}]},
            {"complex_id": 0, "id": 9048, "values": [{"value": "FM-KIT-87-108"}]}
        ],
        "extra_data": {
            "country_of_origin": "中国",
            "tnved_code": "8543709000",
            "warranty_period": "12 месяцев",
            "shelf_life_days": "",
            "uei_quantity": "",
            "items_per_package": 1,
            "seller_code": "",
            "model_name": "FM-KIT-87-108",
            "package_weight_g": 120,
            "rich_content": {"content": [{"text": "блок"}]},
            "subject_tags": ["пайка", "радио"]
        }
    })
}

fn attr_ids(attrs: &[Value]) -> Vec<i64> {
    attrs
        .iter()
        .filter_map(|a| a.get("id").and_then(|v| v.as_i64()))
        .collect()
}

/// 描述与 Rich 内容必须变成属性（顶层 description 被 Ozon 忽略）。
#[test]
fn test_description_and_rich_content_become_attributes() {
    let draft = sample_draft();
    let attrs = content_attributes(&draft, None);
    let ids = attr_ids(&attrs);
    assert!(
        ids.contains(&ATTR_ANNOTATION),
        "描述未映射到 4191: {:?}",
        ids
    );
    assert!(
        ids.contains(&ATTR_RICH_JSON),
        "Rich 未映射到 11254: {:?}",
        ids
    );
    let ann = attrs.iter().find(|a| a["id"] == ATTR_ANNOTATION).unwrap();
    assert_eq!(
        ann["values"][0]["value"],
        "Подходит для начинающих радиолюбителей."
    );
    let rich = attrs.iter().find(|a| a["id"] == ATTR_RICH_JSON).unwrap();
    let v = rich["values"][0]["value"].as_str().unwrap();
    assert!(v.contains("content"), "Rich JSON 应序列化为字符串: {}", v);
}

/// 隐藏特征：中文键映射到真属性 ID，且「中国」要转成 Ozon 字典值 Китай。
#[test]
fn test_hidden_characteristics_map_to_ozon_ids() {
    let draft = sample_draft();
    let attrs = content_attributes(&draft, None);
    let ids = attr_ids(&attrs);
    assert!(ids.contains(&ATTR_COUNTRY), "原产国未映射: {:?}", ids);
    assert!(ids.contains(&4381), "Партномер 未映射: {:?}", ids);
    assert!(ids.contains(&4497), "包装重量未映射: {:?}", ids);
    assert!(ids.contains(&11650), "原厂包装数量未映射: {:?}", ids);
    assert!(ids.contains(&23171), "Хештеги 未映射: {:?}", ids);
    let country = attrs.iter().find(|a| a["id"] == ATTR_COUNTRY).unwrap();
    assert_eq!(country["values"][0]["value"], "Китай");
    assert_eq!(country["values"][0]["dictionary_value_id"], 90296);
    let tags = attrs.iter().find(|a| a["id"] == 23171).unwrap();
    let hashtags = tags["values"][0]["value"].as_str().unwrap();
    assert!(hashtags.starts_with('#'));
    // 实测 Ozon `BR_hashtags_symbols_validation`：逗号/连字符会被拒，必须空格分隔。
    assert!(!hashtags.contains(','));
    assert_eq!(hashtags, "#пайка #радио");
}

/// 类目 schema 里不存在的属性绝不能提交（Ozon 会拒或静默丢弃）。
#[test]
fn test_schema_filters_unavailable_attributes() {
    let draft = sample_draft();
    let allowed = vec![ATTR_ANNOTATION, ATTR_COUNTRY];
    let attrs = content_attributes(&draft, Some(&allowed));
    let ids = attr_ids(&attrs);
    assert_eq!(ids, vec![ATTR_ANNOTATION, ATTR_COUNTRY]);
}

/// 草稿里历史遗留的无效 ID（23487 中文「中国」）必须被类目 schema 挡掉。
#[test]
fn test_schema_drops_invalid_legacy_attribute_ids() {
    let mut draft = sample_draft();
    draft["attributes"] = json!([
        {"complex_id": 0, "id": 85, "values": [{"dictionary_value_id": 5674197, "value": "OEM"}]},
        {"complex_id": 0, "id": 9048, "values": [{"value": "FM-KIT-87-108"}]},
        {"complex_id": 0, "id": 23487, "values": [{"value": "中国"}]}
    ]);
    draft["_ozon_schema_ids"] = json!([85, 9048, 8229, 4191, 11254, 4389, 10096]);
    let items = ListingDraftService::build_ozon_items(&draft);
    let ids = attr_ids(items[0]["attributes"].as_array().unwrap());
    assert!(!ids.contains(&23487), "无效 ID 必须被剔除: {:?}", ids);
    assert!(ids.contains(&85), "真属性不能被误删: {:?}", ids);
    assert!(ids.contains(&4191), "描述属性应保留: {:?}", ids);
}

/// 颜色名 → Ozon 字典 ID（实测 /v1/description-category/attribute/values）。
#[test]
fn test_variant_color_dictionary_lookup() {
    assert_eq!(variant_color_id("фиолетовый"), Some(61586));
    assert_eq!(variant_color_id("Цвет: разноцветный"), Some(369939085));
    assert_eq!(variant_color_id("неведомый цвет"), None);
}

/// 变体必须展开成多个 item：每个有自己的 offer_id / 颜色，且 9048 相同。
#[test]
fn test_variants_expand_into_multiple_items() {
    let draft = sample_draft();
    let mut with_skus = draft.clone();
    with_skus["variants"] = json!([
        {"offer_id": "3740778074", "color_name": "фиолетовый", "price": 100.33, "old_price": 500.81,
         "barcode": "2007263350383", "image": "https://example.com/1.jpg", "sku_name": "Цвет: фиолетовый"},
        {"offer_id": "3557785851", "color_name": "разноцветный", "price": 100.33, "old_price": 500.81,
         "barcode": "2008011414708", "image": "https://example.com/2.jpg", "sku_name": "Цвет: разноцветный"}
    ]);
    let items = ListingDraftService::build_ozon_items(&with_skus);
    assert_eq!(items.len(), 2, "两个变体应展开成两个 item");
    assert!(
        items[0].get("variants").is_none(),
        "不能再塞无效的 variants 顶层字段"
    );

    let mut models: Vec<String> = Vec::new();
    let mut colors: Vec<i64> = Vec::new();
    for item in &items {
        let attrs = item["attributes"].as_array().unwrap();
        let model = attrs.iter().find(|a| a["id"] == ATTR_MODEL_GROUP).unwrap();
        models.push(model["values"][0]["value"].as_str().unwrap().to_string());
        let color = attrs.iter().find(|a| a["id"] == ATTR_COLOR).unwrap();
        colors.push(color["values"][0]["dictionary_value_id"].as_i64().unwrap());
    }
    assert_eq!(models[0], models[1], "合并到同一张卡片要求 9048 相同");
    assert_ne!(colors[0], colors[1], "变体属性必须不同才会被 Ozon 合并");
    assert_eq!(items[0]["offer_id"], "3740778074");
    assert_eq!(items[1]["offer_id"], "3557785851");
    assert_eq!(items[1]["price"], "100.33");
}

/// 无变体时仍是单 item（不能因为重构把普通商品弄丢）。
#[test]
fn test_no_variants_keeps_one_item() {
    let draft = sample_draft();
    let items = ListingDraftService::build_ozon_items(&draft);
    assert_eq!(items.len(), 1);
    assert!(items[0].get("variants").is_none());
    let base = json!({"offer_id": "x", "attributes": []});
    assert_eq!(expand_variant_items(&base, &[]).len(), 1);
}

/// SKU 回落价必须与主草稿同币种（卢布），且汇率未就绪时不能变成 0。
#[test]
fn test_draft_price_rub_is_consistent_and_falls_back_safely() {
    let product = json!({"my_price": 101.72, "collection_price": 1242.0});
    // 101.72 CNY ÷ 0.0821 ≈ 1238.98 RUB（保留两位）。
    assert_eq!(draft_price_rub_with_rate(&product, 0.0821), 1238.98);
    // 汇率 0：必须回落到卢布采集价，不能写 0 价。
    assert_eq!(draft_price_rub_with_rate(&product, 0.0), 1242.0);
    // 无 my_price：直接用卢布采集价。
    assert_eq!(
        draft_price_rub_with_rate(&json!({"collection_price": 1242.0}), 0.0821),
        1242.0
    );
}
