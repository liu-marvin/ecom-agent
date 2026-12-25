//! `error.rs` 中 `mod tests` 的测试代码。
//!
//! 从生产文件抽出，避免实现与测试混排；模块内 `use super::*;` 指向原生产模块，
//! 语义与抽出前一致。

use super::*;

#[test]
fn test_code_is_stable_per_variant() {
    assert_eq!(AiError::Timeout.code(), "TIMEOUT");
    assert_eq!(AiError::RateLimited("x".into()).code(), "RATE_LIMITED");
    assert_eq!(AiError::Config("x".into()).code(), "CONFIG");
    assert_eq!(AiError::Disabled("x".into()).code(), "DISABLED");
}

#[test]
fn test_from_http_429_maps_to_rate_limited() {
    let e = AiError::from_http(StatusCode::TOO_MANY_REQUESTS, "slow down");
    assert!(
        matches!(e, AiError::RateLimited(_)),
        "429 应归类为 RateLimited"
    );
    assert_eq!(e.http_status(), 429);
}

#[test]
fn test_from_http_500_keeps_status_and_provider_message() {
    let e = AiError::from_http(StatusCode::INTERNAL_SERVER_ERROR, "boom");
    assert!(matches!(e, AiError::ProviderHttp(_, _)));
    assert!(
        e.message().contains("boom"),
        "应保留服务商原文: {}",
        e.message()
    );
    assert!(e.message().contains("500"), "应保留状态码: {}", e.message());
}

/// 旧契约桥接：402 必须保持既有「额度不足 / 不是代码 bug」文案（被现有测试锁定）。
#[test]
fn test_legacy_bridge_keeps_402_wording() {
    let e = AiError::from_http(StatusCode::PAYMENT_REQUIRED, "insufficient balance");
    let legacy: LegacyAiError = e.into();
    let text = legacy.to_string();
    assert!(text.contains("AI 请求失败"), "旧契约前缀应保留: {}", text);
    assert!(text.contains("402"), "应保留状态码: {}", text);
    assert!(text.contains("额度不足"), "应保留额度不足提示: {}", text);
    assert!(text.contains("不是代码 bug"), "应保留归因提示: {}", text);
}

/// 网络层失败必须逐字透传原始错误串（与改造前 `RequestFailed(e.to_string())` 等价）。
#[test]
fn test_legacy_bridge_network_passthrough() {
    let legacy: LegacyAiError = AiError::Network("connection refused".to_string()).into();
    assert_eq!(legacy.to_string(), "AI 请求失败: connection refused");
}

#[test]
fn test_to_error_value_shape() {
    let v = AiError::Timeout.to_error_value();
    assert_eq!(v["ok"].as_bool(), Some(false));
    assert_eq!(v["code"].as_str(), Some("TIMEOUT"));
    assert!(v["message"].as_str().unwrap_or("").contains("超时"));
}
