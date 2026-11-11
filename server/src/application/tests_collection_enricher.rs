//! `collection_enricher.rs` 中 `mod tests` 的测试代码。
//!
//! 从生产文件抽出，避免实现与测试混排；模块内 `use super::*;` 指向原生产模块，
//! 语义与抽出前一致。

use super::looks_like_url;

#[test]
fn looks_like_url_recognises_http_and_https() {
    assert!(looks_like_url("https://www.ozon.ru/product/abc"));
    assert!(looks_like_url("http://example.com"));
    assert!(!looks_like_url("Аккумуляторы AA, 12 шт."));
    assert!(!looks_like_url(""));
    assert!(!looks_like_url("ftp://x"));
}
