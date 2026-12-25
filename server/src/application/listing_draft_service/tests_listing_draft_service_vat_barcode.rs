//! `listing_draft_service.rs` 中 `mod vat_barcode_tests` 的测试代码。
//!
//! 从生产文件抽出，避免实现与测试混排；模块内 `use super::*;` 指向原生产模块，
//! 语义与抽出前一致。

use super::*;

#[test]
fn test_generate_ean13_checksum_valid() {
    for _ in 0..50 {
        let code = generate_ean13();
        assert_eq!(code.len(), 13);
        assert!(code.starts_with("200"));
        assert!(code.chars().all(|c| c.is_ascii_digit()));
        // 校验：全部 13 位按 1/3 权重求和必须整除 10。
        let sum: u32 = code
            .chars()
            .enumerate()
            .map(|(i, c)| c.to_digit(10).unwrap() * if i % 2 == 0 { 1 } else { 3 })
            .sum();
        assert_eq!(sum % 10, 0, "EAN-13 校验位错误: {}", code);
    }
}

#[test]
fn test_ozon_vat_string_percent_and_fraction() {
    assert_eq!(ozon_vat_string(Some(&json!(0))), "0");
    assert_eq!(ozon_vat_string(Some(&json!(0.0))), "0");
    assert_eq!(ozon_vat_string(Some(&json!(10))), "0.1");
    assert_eq!(ozon_vat_string(Some(&json!(20))), "0.2");
    assert_eq!(ozon_vat_string(Some(&json!(20.0))), "0.2");
    assert_eq!(ozon_vat_string(Some(&json!(0.1))), "0.1");
    assert_eq!(ozon_vat_string(Some(&json!(0.2))), "0.2");
    assert_eq!(ozon_vat_string(Some(&json!("0.1"))), "0.1");
    assert_eq!(ozon_vat_string(Some(&json!("20"))), "0.2");
    assert_eq!(ozon_vat_string(Some(&json!(5))), "0.05");
    assert_eq!(ozon_vat_string(Some(&Value::Null)), "0");
    assert_eq!(ozon_vat_string(None), "0");
    assert_eq!(ozon_vat_string(Some(&json!(""))), "0");
}

/// bullets 分类标签必须全俄文（上架文案不得出现中文）。
#[test]
fn test_bullet_type_label_ru() {
    assert_eq!(bullet_type_label_ru("selling_point"), "продажа");
    assert_eq!(bullet_type_label_ru("advantage"), "преимущество");
    assert_eq!(bullet_type_label_ru("target_audience"), "аудитория");
    // 未知 type 回落卖点标签，绝不回退成中文。
    assert_eq!(bullet_type_label_ru("卖点"), "продажа");
    assert_eq!(bullet_type_label_ru(""), "продажа");
    for t in ["selling_point", "advantage", "target_audience", "未知"] {
        assert!(!contains_cjk(bullet_type_label_ru(t)));
    }
}
