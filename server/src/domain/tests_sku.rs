//! `sku.rs` 中 `mod tests` 的测试代码。
//!
//! 从生产文件抽出，避免实现与测试混排；模块内 `use super::*;` 指向原生产模块，
//! 语义与抽出前一致。

use super::*;
use serde_json::json;

#[test]
fn from_value_roundtrip() {
    let v = json!({
        "sku_id": "offer-123",
        "sku_name": "红 M",
        "barcode": "69012345",
        "image": "http://x/a.png",
        "images": "[\"http://x/a.png\",\"http://x/b.png\"]",
        "purchase_price": 10.5,
        "price": 20.0,
        "old_price": 25.0,
        "color_name": "红",
        "color": "#ff0000",
        "size": "M",
        "weight_g": 100.0,
        "length_mm": 10.0,
        "width_mm": 20.0,
        "height_mm": 30.0,
        "stock": 42,
        "attributes": {"material": "cotton"}
    });
    let s = Sku::from_value(&v);
    assert_eq!(s.sku_id, "offer-123");
    assert_eq!(s.images.len(), 2);
    assert_eq!(s.stock, 42);
    let back = s.to_value();
    assert_eq!(
        back.get("sku_id").and_then(|x| x.as_str()),
        Some("offer-123")
    );
    assert_eq!(back.get("stock").and_then(|x| x.as_i64()), Some(42));
}

#[test]
fn default_is_empty() {
    let s = Sku::default();
    assert_eq!(s.sku_id, "");
    assert_eq!(s.stock, 0);
    assert!(s.attributes.is_array());
}
