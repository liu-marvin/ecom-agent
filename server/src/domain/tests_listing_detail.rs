//! `listing_detail.rs` 中 `mod tests` 的测试代码。
//!
//! 从生产文件抽出，避免实现与测试混排；模块内 `use super::*;` 指向原生产模块，
//! 语义与抽出前一致。

use super::*;
use serde_json::json;

#[test]
fn from_value_roundtrip() {
    let v = json!({
        "product_id": 7,
        "platform": "ozon",
        "data": {"brand": "Acme", "breadcrumbs": ["A", "B"]},
        "raw": {"extra": 1}
    });
    let d = ListingDetail::from_value(&v);
    assert_eq!(d.product_id, 7);
    assert_eq!(d.platform, "ozon");
    assert_eq!(d.data.get("brand").and_then(|x| x.as_str()), Some("Acme"));
    let back = d.to_value();
    assert_eq!(back.get("product_id").and_then(|x| x.as_i64()), Some(7));
    assert_eq!(back.get("platform").and_then(|x| x.as_str()), Some("ozon"));
}

#[test]
fn default_platform_empty() {
    let d = ListingDetail::default();
    assert_eq!(d.platform, "");
    assert!(d.data.is_object());
}
