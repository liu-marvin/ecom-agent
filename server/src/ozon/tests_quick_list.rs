//! `quick_list.rs` 中 `mod tests` 的测试代码。
//!
//! 从生产文件抽出，避免实现与测试混排；模块内 `use super::*;` 指向原生产模块，
//! 语义与抽出前一致。

use super::*;

/// 护栏：确保 build_quick_list_payload 的字段映射与 vat 固定值不被破坏。
#[test]
fn test_build_quick_list_payload_shape() {
    let p = build_quick_list_payload(
        123,
        "测试商品",
        "99.00",
        "99.00",
        "APT123",
        "RUB",
    );
    let item = &p["items"][0];
    assert_eq!(item["sku"], json!(123));
    assert_eq!(item["name"], json!("测试商品"));
    assert_eq!(item["offer_id"], json!("APT123"));
    assert_eq!(item["currency_code"], json!("RUB"));
    assert_eq!(item["price"], json!("99.00"));
    assert_eq!(item["old_price"], json!("99.00"));
    assert_eq!(item["vat"], json!("0.2"));
}
