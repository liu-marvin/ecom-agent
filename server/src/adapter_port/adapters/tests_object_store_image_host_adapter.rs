//! `object_store_image_host_adapter.rs` 中 `mod tests` 的测试代码。
//!
//! 从生产文件抽出，避免实现与测试混排；模块内 `use super::*;` 指向原生产模块，
//! 语义与抽出前一致。

use super::*;

#[test]
fn test_public_template_falls_back_to_put_template() {
    let a = ObjectStoreAdapter::new("https://bucket/{key}?sig=x".to_string(), String::new());
    assert_eq!(a.public_url_template, "https://bucket/{key}?sig=x");
}

#[test]
fn test_make_key_keeps_extension_and_is_unique() {
    let a = ObjectStoreAdapter::new("https://bucket/{key}".to_string(), String::new());
    let k1 = a.make_key("cover.png");
    let k2 = a.make_key("cover.png");
    assert!(k1.starts_with("ai/"), "key should be namespaced: {}", k1);
    assert!(k1.ends_with(".png"), "extension must be preserved: {}", k1);
    assert_ne!(k1, k2, "keys must not collide");
}

#[test]
fn test_make_key_defaults_extension_when_absent() {
    let a = ObjectStoreAdapter::new("https://bucket/{key}".to_string(), String::new());
    assert!(a.make_key("noext").ends_with(".jpg"));
}

#[test]
fn test_is_configured_requires_key_placeholder() {
    assert!(ObjectStoreAdapter::is_configured("https://bucket/{key}"));
    assert!(!ObjectStoreAdapter::is_configured(
        "https://bucket/fixed.jpg"
    ));
    assert!(!ObjectStoreAdapter::is_configured("   "));
}
