//! S0：编辑保存字段 round-trip 契约 —— 发布字段不能丢。

use super::{collect_extra_data, merge_extra_data, CORE_FIELDS};
use serde_json::{json, Value};

/// 模拟 update→get：非核心字段进 extra_data，再展开回顶层。
fn roundtrip(draft: &Value) -> Value {
    let extra = collect_extra_data(draft);
    let mut stored = draft.clone();
    stored["extra_data"] = extra.clone();
    // 模拟 get：顶层核心字段 + extra_data 展开
    let mut result = Value::Object(serde_json::Map::new());
    for (k, v) in stored.as_object().unwrap() {
        if CORE_FIELDS.contains(&k.as_str()) {
            result[k.clone()] = v.clone();
        }
    }
    merge_extra_data(&mut result, &extra);
    result
}

#[test]
fn publish_fields_survive_edit_roundtrip() {
    let draft = json!({
        "offer_id": "SKU-1",
        "name": "测试商品",
        "description": "desc",
        "price": 100.0,
        // 这些是 build_ozon_items 读取、但编辑页可能保存的发布字段
        "description_source": "supplier",
        "rich_content": [{"kind": "text", "html": "<p>x</p>"}],
        "keywords": ["ключ1", "ключ2"],
        "promotions": [{"key": "promo"}],
        "video": "https://www.youtube.com/watch?v=x",
        "pdf_list": [{"name": "cert", "url": "https://x/cert.pdf"}],
        "marketing_price": 90.0,
        "fbo_enabled": true,
        "sno": "ОСН"
    });
    let out = roundtrip(&draft);
    for key in [
        "description_source",
        "rich_content",
        "keywords",
        "promotions",
        "video",
        "pdf_list",
        "marketing_price",
        "fbo_enabled",
        "sno",
    ] {
        assert_eq!(out[key], draft[key], "round-trip 丢失字段: {}", key);
    }
}

#[test]
fn existing_extra_data_is_preserved_and_merged() {
    // DB 原始形态：extra_data 里存着 brand/commercial（未展开）。
    let db_row = json!({
        "offer_id": "SKU-2",
        "extra_data": {"brand": "RFM", "commercial": {"sno": "УСН"}},
    });
    // 真实 get 流程：merge_extra_data 把 extra_data 展开到顶层。
    let mut loaded = db_row.clone();
    let extra = loaded["extra_data"].clone();
    merge_extra_data(&mut loaded, &extra);
    assert_eq!(loaded["brand"], json!("RFM"), "get 后 brand 应展开到顶层");
    // 前端编辑后保存：collect_extra_data 把非核心字段（含 brand/commercial）收回 extra_data。
    // 注意真实编辑保存时前端会把 loaded 整体回传，因此 brand/commercial 在顶层。
    let out = roundtrip(&loaded);
    assert_eq!(out["brand"], json!("RFM"), "保存后 brand 不应丢失");
    assert_eq!(
        out["commercial"]["sno"],
        json!("УСН"),
        "保存后 commercial 不应丢失"
    );
}
