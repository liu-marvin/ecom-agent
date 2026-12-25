//! `mod.rs` 中 `mod tests` 的测试代码。
//!
//! 从生产文件抽出，避免实现与测试混排；模块内 `use super::*;` 指向原生产模块，
//! 语义与抽出前一致。

use super::*;

#[test]
fn test_unwrap_response_drills_into_object_data() {
    let wrapped = json!({ "data": { "choices": [{ "message": { "content": "hi" } }] } });
    assert_eq!(extract_message_content(&wrapped).unwrap(), "hi");
}

#[test]
fn test_unwrap_response_keeps_standard_shape() {
    let plain = json!({ "choices": [{ "message": { "content": " hi " } }] });
    assert_eq!(
        extract_message_content(&plain).unwrap(),
        "hi",
        "content 应被 trim"
    );
}

#[test]
fn test_extract_message_content_missing_returns_parse_error() {
    let err = extract_message_content(&json!({})).unwrap_err();
    assert!(matches!(err, AiError::ParseJson(_)));
    assert_eq!(err.message(), "响应缺少 content");
}

#[test]
fn test_extract_message_content_ignores_reasoning_only() {
    // thinking 模型 token 不足时 content 为 null、reasoning_content 只是半截思考；
    // 不能把思考过程当答案返回（否则会被当作 JSON 响应静默降级），应判为失败
    // 让上层 fallback 切换到下一个候选模型。
    let body = json!({
        "choices": [{
            "message": {
                "content": null,
                "reasoning_content": "  这是 thinking 的思考过程  "
            }
        }]
    });
    assert!(extract_message_content(&body).is_err());
}

#[test]
fn test_extract_image_urls_standard_and_wrapped() {
    let plain = json!({ "data": [{ "url": "https://a/1.png" }] });
    assert_eq!(
        extract_image_urls(&plain),
        vec!["https://a/1.png".to_string()]
    );

    let wrapped = json!({ "data": { "data": [{ "url": "https://a/2.png" }] } });
    assert_eq!(
        extract_image_urls(&wrapped),
        vec!["https://a/2.png".to_string()]
    );
}

#[test]
fn test_multimodal_message_carries_image_url_parts() {
    let msg = ChatMessage::user_multimodal("看图", &["https://a/x.png".to_string()]);
    let parts = msg
        .content
        .as_array()
        .expect("多模态消息应为 content parts 数组");
    assert_eq!(parts[0]["type"].as_str(), Some("text"));
    assert_eq!(parts[1]["type"].as_str(), Some("image_url"));
    assert_eq!(
        parts[1]["image_url"]["url"].as_str(),
        Some("https://a/x.png")
    );
}
