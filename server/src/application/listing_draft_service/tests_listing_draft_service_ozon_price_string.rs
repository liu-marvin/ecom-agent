//! `listing_draft_service.rs` 中 `mod ozon_price_string_tests` 的测试代码。
//!
//! 从生产文件抽出，避免实现与测试混排；模块内 `use super::*;` 指向原生产模块，
//! 语义与抽出前一致。

use super::*;

/// Ozon 的 price/old_price 是 proto string 字段：草稿里存的是 f64，
/// 直接透传会生成 `1630.0`（JSON number）→ `invalid value for string field`。
#[test]
fn prices_are_serialized_as_strings() {
    let draft = json!({
        "offer_id": "APT-1",
        "name": "test",
        "price": 1200.0,
        "old_price": 1630.0,
        "vat": 20.0,
        "barcode": "2000000000009",
        "images": ["https://cdn/1.jpg"],
        "primary_image": "https://cdn/1.jpg",
        "description_category_id": 1,
        "type_id": 1,
        "dimensions": { "length_mm": 100.0, "width_mm": 50.0, "height_mm": 20.0, "weight_g": 300.0 },
        "country_of_origin": "中国"
    });
    let items = ListingDraftService::build_ozon_items(&draft);
    let item = &items[0];
    assert_eq!(item["price"], json!("1200"));
    assert_eq!(item["old_price"], json!("1630"));
    assert!(item["price"].is_string(), "price 必须是字符串");
    assert!(item["old_price"].is_string(), "old_price 必须是字符串");
    assert!(item["marketing_price"].is_string());
    assert!(item["premium_price"].is_string());
    assert!(item["min_ozon_price"].is_string());
    assert!(item["old_ozon_price"].is_string());
    // 序列化后不得出现裸数字（proto 会拒）。
    let raw = serde_json::to_string(item).unwrap();
    assert!(raw.contains("\"old_price\":\"1630\""), "实际输出: {}", raw);
}

#[test]
fn old_price_below_price_falls_back_to_zero() {
    // 采集价低于售价：Ozon 会整批拒，回落 "0"（不展示划线价）。
    assert_eq!(ozon_old_price_string(Some(&json!(900.0)), 1200.0), "0");
    assert_eq!(ozon_old_price_string(Some(&json!(1200.0)), 1200.0), "0");
    assert_eq!(ozon_old_price_string(Some(&json!(0.0)), 1200.0), "0");
    assert_eq!(ozon_old_price_string(None, 1200.0), "0");
    assert_eq!(ozon_old_price_string(Some(&json!(1630.0)), 1200.0), "1630");
}

#[test]
fn price_string_normalization() {
    assert_eq!(ozon_price_string(Some(&json!(1630.0))), "1630");
    assert_eq!(ozon_price_string(Some(&json!(1630))), "1630");
    assert_eq!(ozon_price_string(Some(&json!("1630.00"))), "1630");
    assert_eq!(ozon_price_string(Some(&json!("1630,50"))), "1630.5");
    assert_eq!(ozon_price_string(Some(&json!(1234.567))), "1234.57");
    assert_eq!(ozon_price_string(Some(&json!(0.0))), "0");
    assert_eq!(ozon_price_string(Some(&json!(""))), "0");
    assert_eq!(ozon_price_string(None), "0");
    assert_eq!(ozon_price_string(Some(&json!(-5.0))), "0");
}

#[test]
fn variant_prices_are_strings() {
    let draft = json!({
        "offer_id": "APT-2",
        "price": 1000.0,
        "old_price": 1500.0,
        "variants": [
            { "price": 1100.0, "old_price": 1600.0 },
            { "price": 900.0, "old_price": 800.0 }
        ]
    });
    // ★ 2026-11-07：Ozon 没有 `item.variants` 字段，变体必须展开成多个独立 item。
    let items = ListingDraftService::build_ozon_items(&draft);
    assert_eq!(items.len(), 2, "两个 SKU 应展开成两个 item");
    assert!(items[0].get("variants").is_none());
    assert_eq!(items[0]["price"], json!("1100"));
    assert_eq!(items[0]["old_price"], json!("1600"));
    // 划线价低于该 SKU 售价 → "0"
    assert_eq!(items[1]["price"], json!("900"));
    assert_eq!(items[1]["old_price"], json!("0"));
    assert_ne!(items[0]["offer_id"], items[1]["offer_id"]);
}
