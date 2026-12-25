//! `ozon_port.rs` 中 `mod ozon_error_tests` 的测试代码。
//!
//! 从生产文件抽出，避免实现与测试混排；模块内 `use super::*;` 指向原生产模块，
//! 语义与抽出前一致。

use super::*;
use serde_json::json;

#[test]
fn code_7_is_credential_error() {
    let body = json!({"code":7,"message":"Api access disabled, please contact support"});
    assert!(is_credential_error(&body));
    assert_eq!(ozon_error_code(&body), Some(7));
    assert!(ozon_code_hint(7).unwrap().contains("账户"));
    // Display 必须带上诊断，否则用户只看到一串 JSON。
    let s = OzonError::Api(body).to_string();
    assert!(s.contains("诊断"), "实际: {}", s);
    assert!(OzonError::Api(json!({"code":7})).is_credential());
}

#[test]
fn code_16_is_credential_error_but_distinct_hint() {
    let body = json!({"code":16,"message":"Invalid Api-Key, please check the key and try again"});
    assert!(is_credential_error(&body));
    let h7 = ozon_code_hint(7).unwrap();
    let h16 = ozon_code_hint(16).unwrap();
    assert_ne!(h7, h16, "7 与 16 必须给出不同处置建议");
}

/// 实测 2026-11-09：同一个 code 7，Ozon 可能返回「密钥停用」而非「账户 API 被关」。
/// 诊断必须按 message 细分，否则会把可自行重生成的密钥问题误判成账户侧工单问题。
#[test]
fn code_7_deactivated_key_has_distinct_hint() {
    let body = json!({
        "code": 7,
        "message": "Api-key is deactivated, use another one or generate a new one"
    });
    assert!(is_credential_error(&body));
    let hint = ozon_api_error_hint(&body).unwrap();
    assert!(hint.contains("密钥已停用"), "实际: {}", hint);
    assert!(!hint.contains("已关闭该卖家账户"), "实际: {}", hint);
    assert!(hint.contains("重新生成"), "实际: {}", hint);

    // Display 也必须带的是密钥停用诊断，而不是账户级诊断。
    let rendered = OzonError::Api(body).to_string();
    assert!(rendered.contains("密钥已停用"), "实际: {}", rendered);

    // 只拿到 code、没有 message 的旧调用点仍按账户级禁用兜底。
    assert!(ozon_code_hint(7).unwrap().contains("账户"));
    assert!(
        ozon_code_hint_for(7, "Api access disabled, please contact support")
            .unwrap()
            .contains("账户")
    );
}

#[test]
fn code_3_is_not_credential_error() {
    let body = json!({"code":3,"message":"proto: invalid value for string field old_price"});
    assert!(!is_credential_error(&body));
    assert!(!OzonError::Api(body).is_credential());
    assert!(ozon_code_hint(3).unwrap().contains("参数"));
}

#[test]
fn credential_error_text_detection() {
    // 类目同步链路上错误已被 to_string() 抹平，必须能靠文本识别。
    assert!(is_credential_error_text(
        "description_category_tree(DEFAULT): Ozon API 错误: {\"code\":7,\"message\":\"Api access disabled\"}"
    ));
    assert!(is_credential_error_text(
        "Ozon API 错误: {\"code\": 16} | 诊断: ..."
    ));
    assert!(is_credential_error_text(
        "Api access disabled, please contact support"
    ));
    assert!(is_credential_error_text(
        "Ozon API 错误: Api-key is deactivated, use another one or generate a new one"
    ));
    assert!(!is_credential_error_text(
        "Ozon API 错误: {\"code\":3,\"message\":\"proto: ...\"}"
    ));
    assert!(!is_credential_error_text("网络请求失败: timeout"));
    assert_eq!(ozon_code_hint(999), None);
}
