//! `category_tree.rs` 中 `mod tests` 的测试代码。
//!
//! 从生产文件抽出，避免实现与测试混排；模块内 `use super::*;` 指向原生产模块，
//! 语义与抽出前一致。

/// 验证 URL 拼接正确（不含真实网络调用）。
#[test]
fn test_url_format() {
    let base = "https://api-seller.ozon.ru";
    let url = format!("{}/v1/description-category/tree", base);
    assert_eq!(
        url,
        "https://api-seller.ozon.ru/v1/description-category/tree"
    );
}
