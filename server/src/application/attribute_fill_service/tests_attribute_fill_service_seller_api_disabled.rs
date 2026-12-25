//! `attribute_fill_service.rs` 中 `mod seller_api_disabled_tests` 的测试代码。
//!
//! 从生产文件抽出，避免实现与测试混排；模块内 `use super::*;` 指向原生产模块，
//! 语义与抽出前一致。

use super::*;

/// 403 + code 7 必须被识别为「Seller API 权限被关闭」。
/// 实测（2026-10-30）店铺 ozon-01 调 `/v1/description-category/attribute`
/// 返回 `403 {"code":7,"message":"Api access disabled, please contact support"}`。
#[test]
fn test_detects_403_code7() {
    let schema = json!({
        "ok": false,
        "error": "HTTP 403",
        "ozon_response": { "code": 7, "message": "Api access disabled, please contact support" }
    });
    assert!(AttributeFillService::is_seller_api_disabled(&schema));
}

/// 401 + code 16（凭证无效）**不是** API 关闭 —— 改配置就能好，不能混为一谈。
#[test]
fn test_401_code16_is_not_api_disabled() {
    let schema = json!({
        "ok": false,
        "error": "HTTP 401",
        "ozon_response": { "code": 16, "message": "Invalid credentials" }
    });
    assert!(!AttributeFillService::is_seller_api_disabled(&schema));
}

/// 404（类目无效）也不是 API 关闭 —— 这类应该触发 AI 重推荐类目。
#[test]
fn test_404_is_not_api_disabled() {
    let schema = json!({ "ok": false, "error": "HTTP 404", "ozon_response": {} });
    assert!(!AttributeFillService::is_seller_api_disabled(&schema));
}

/// 403 但没有 code 7（其他原因的 403）不应误判。
#[test]
fn test_403_without_code7_is_not_api_disabled() {
    let schema = json!({ "ok": false, "error": "HTTP 403", "ozon_response": { "code": 3 } });
    assert!(!AttributeFillService::is_seller_api_disabled(&schema));
}

/// 缺 ozon_response 时不得崩溃。
#[test]
fn test_missing_ozon_response_is_safe() {
    assert!(!AttributeFillService::is_seller_api_disabled(
        &json!({ "ok": false })
    ));
    assert!(!AttributeFillService::is_seller_api_disabled(&json!({})));
}

/// LLM 可能直接返回数组，也可能包一层 `{"attributes": [...]}`，两种都要认。
#[test]
fn test_normalize_extracted_both_shapes() {
    let bare = json!([{ "id": 1, "value": "a" }]);
    assert_eq!(normalize_extracted(&bare), bare);

    let wrapped = json!({ "attributes": [{ "id": 2, "value": "b" }] });
    assert_eq!(
        normalize_extracted(&wrapped),
        json!([{ "id": 2, "value": "b" }])
    );
}

/// 无法识别的形态退化为空数组，不 panic（缺 attributes 键 / 值非数组 / 标量）。
#[test]
fn test_normalize_extracted_falls_back_to_empty() {
    let empty = json!([]);
    assert_eq!(normalize_extracted(&json!({})), empty);
    assert_eq!(normalize_extracted(&json!({ "attributes": "x" })), empty);
    assert_eq!(normalize_extracted(&json!(null)), empty);
    assert_eq!(normalize_extracted(&json!(42)), empty);
}

/// schema 成功判定：仅 `ok: true` 算成功，缺失/false/非布尔都不算。
#[test]
fn test_schema_ok() {
    assert!(AttributeFillService::schema_ok(&json!({ "ok": true })));
    assert!(!AttributeFillService::schema_ok(&json!({ "ok": false })));
    assert!(!AttributeFillService::schema_ok(&json!({})));
    assert!(!AttributeFillService::schema_ok(&json!({ "ok": "true" })));
}
