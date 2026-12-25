//! S0 契约：编辑保存的发布字段，经 extra_data round-trip 后，
//! build_ozon_items 必须原样进入 /v3/product/import payload。
//!
//! 防止「编辑页改了 rich_content / keywords / 价格策略，但发布 payload 没带」的回归。

use super::*;
use serde_json::{json, Value};

/// 发布 payload 顶层字段：编辑后必须体现在 import item 里。
#[test]
fn edited_publish_fields_reach_import_payload() {
    let draft = json!({
        "offer_id": "SKU-CONTRACT-1",
        "name": "契约测试商品",
        "description": "описание",
        "description_category_id": 17028981,
        "type_id": 970988171,
        "price": 1000.0,
        "currency_code": "RUB",
        "barcode": "4600000000000",
        "images": ["https://ir-20.ozonstatic.cn/s3/a.jpg"],
        "attributes": [{"id": 85, "complex_id": 0, "values": [{"value": "BrandX"}]}],
        "description_source": "supplier",
        "rich_content": [{"kind": "text", "html": "<p>edited</p>"}],
        "keywords": ["новый", "ключ"],
        "promotions": [{"key": "p1"}],
        // 注：pdf_list 的 URL 会被 pre_publish_guard 作为文档链接清洗（S3 合规策略待办），
        // 故本契约测试不覆盖 pdf_list 的值传递。
        "fbo_enabled": false,
        "sno": "УСН"
    });

    let items = ListingDraftService::build_ozon_items(&draft);
    assert_eq!(items.len(), 1, "单 SKU 应产出 1 个 import item");
    let item = &items[0];

    assert_eq!(item["description_source"], json!("supplier"));
    assert_eq!(item["rich_content"], draft["rich_content"]);
    assert_eq!(item["keywords"], draft["keywords"]);
    assert_eq!(item["promotions"], draft["promotions"]);
    assert_eq!(item["fbo_enabled"], json!(false));
    assert_eq!(item["sno"], json!("УСН"));
}

/// extra_data 里的后备发布字段也应被读取（编辑保存会把非核心字段收进 extra_data）。
#[test]
fn extra_data_fallback_fields_reach_payload() {
    let draft = json!({
        "offer_id": "SKU-CONTRACT-2",
        "name": "后备字段测试",
        "price": 500.0,
        "attributes": [{"id": 85, "complex_id": 0, "values": [{"value": "B"}]}],
        "extra_data": {
            "commercial": {
                "description_source": "supplier",
                "promotions": [{"key": "from_extra"}],
                "sno": "УСН",
                "fbs_enabled": true
            },
            "keywords": ["后备关键词"]
        }
    });
    let items = ListingDraftService::build_ozon_items(&draft);
    let item = &items[0];
    assert_eq!(
        item["promotions"],
        json!([{"key": "from_extra"}]),
        "promotions 应读 commercial 后备"
    );
    assert_eq!(item["sno"], json!("УСН"));
    assert_eq!(
        item["keywords"],
        json!(["后备关键词"]),
        "keywords 应读 extra_data 后备"
    );
}

/// 空 attributes 时 build_ozon_items 仍产出合规结构（供 S1 死锁修复对照）。
#[test]
fn build_items_with_only_attributes_still_has_all_required_keys() {
    let draft: Value = json!({
        "offer_id": "SKU-CONTRACT-3",
        "name": "最小草稿",
        "price": 10.0,
        "attributes": [{"id": 85, "complex_id": 0, "values": [{"value": "B"}]}]
    });
    let item = &ListingDraftService::build_ozon_items(&draft)[0];
    for key in [
        "offer_id",
        "name",
        "price",
        "attributes",
        "images",
        "description_source",
        "rich_content",
        "keywords",
        "promotions",
        "sno",
    ] {
        assert!(item.get(key).is_some(), "import item 缺少必需 key: {}", key);
    }
}

/// S1 死锁：属性全是 AI fallback（id<=0）被守卫剥离后，必须注入最小可提交集，
/// 不能让 build_ozon_items 产出空 attributes（Ozon 必拒）。
#[test]
fn fallback_only_attributes_get_minimal_submit_set() {
    // 无任何可绑定信息（无 brand、无 extra_data.country）：纯 fallback 被剥离后应触发兜底。
    let draft = json!({
        "offer_id": "SKU-S1-1",
        "name": "降级属性测试",
        "price": 100.0,
        "attributes": [
            {"name": "材质", "value": "塑料", "_fallback": true},
            {"name": "颜色", "value": "红", "_fallback": true}
        ]
    });
    let item = &ListingDraftService::build_ozon_items(&draft)[0];
    let attrs = item["attributes"].as_array().unwrap();
    assert!(
        !attrs.is_empty(),
        "降级属性被剥离后必须注入最小集，不能为空"
    );
    let ids: Vec<i64> = attrs
        .iter()
        .map(|a| a["id"].as_i64().unwrap_or(0))
        .collect();
    assert!(ids.contains(&85), "必须含 brand(85)，实际 {:?}", ids);
    assert!(ids.contains(&4389), "必须含 country(4389)，实际 {:?}", ids);
    // 兜底品牌用占位值"Нет бренда"，不是空
    let brand_attr = attrs.iter().find(|a| a["id"] == 85).unwrap();
    assert_eq!(brand_attr["values"][0]["value"], json!("Нет бренда"));
}

/// 有 schema 且不含 85/4389 时仍保证非空（避免过滤后又空）。
#[test]
fn minimal_set_not_emptied_by_schema_filter() {
    let draft = json!({
        "offer_id": "SKU-S1-2",
        "name": "schema过滤测试",
        "price": 100.0,
        "attributes": [{"name": "材质", "value": "塑料", "_fallback": true}],
        "_ozon_schema_ids": [9001, 9002]
    });
    let item = &ListingDraftService::build_ozon_items(&draft)[0];
    let attrs = item["attributes"].as_array().unwrap();
    assert!(
        !attrs.is_empty(),
        "schema 不含通用 ID 时也应保留最小集，不能为空"
    );
}

/// S1：import 字段级错误摘要应保留 Ozon 原始错误对象（field/attribute_id/level/message）。
#[test]
fn import_error_summary_keeps_field_level_detail() {
    let item = json!({
        "offer_id": "SKU-ERR",
        "status": "failed",
        "errors": [
            {"field": "attributes", "attribute_id": 4389, "level": "error", "message": "Значение вне справочника"},
            {"code": "MISSING_REQUIRED", "message": "Не заполнен бренд"}
        ]
    });
    let summary = ListingDraftService::build_import_error_summary(&item, "SKU-ERR").unwrap();
    assert_eq!(summary["offer_id"], json!("SKU-ERR"));
    assert_eq!(summary["status"], json!("failed"));
    let errors = summary["errors"].as_array().unwrap();
    assert_eq!(errors.len(), 2);
    assert_eq!(errors[0]["attribute_id"], json!(4389));
    assert_eq!(errors[0]["field"], json!("attributes"));
    assert_eq!(errors[1]["code"], json!("MISSING_REQUIRED"));
}

#[test]
fn import_error_summary_none_when_no_errors() {
    let item = json!({"offer_id": "SKU-OK", "status": "imported", "errors": []});
    assert!(ListingDraftService::build_import_error_summary(&item, "SKU-OK").is_none());
}

/// S2：库存就近优先——商品级配置覆盖店铺默认；均未配则 0。
#[test]
fn stock_resolution_prefers_item_then_shop() {
    let shop = json!({"default_warehouse_id": 111, "default_initial_stock": 50});
    // 商品级覆盖
    let draft = json!({"warehouse_id": 222, "initial_stock": 10});
    assert_eq!(
        ListingDraftService::resolve_initial_stock(&draft, &shop),
        (222, 10)
    );
    // 商品级留空 → 店铺默认
    let draft2 = json!({"warehouse_id": 0, "initial_stock": null});
    assert_eq!(
        ListingDraftService::resolve_initial_stock(&draft2, &shop),
        (111, 50)
    );
    // 都未配 → 0（触发防呆）
    let shop2 = json!({});
    assert_eq!(
        ListingDraftService::resolve_initial_stock(&json!({}), &shop2),
        (0, 0)
    );
    // 商品级负数/无效 → 视为未配，回落店铺
    let draft3 = json!({"warehouse_id": -1, "initial_stock": -5});
    assert_eq!(
        ListingDraftService::resolve_initial_stock(&draft3, &shop),
        (111, 50)
    );
}
