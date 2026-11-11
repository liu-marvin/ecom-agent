//! `vision.rs` 中 `mod tests` 的测试代码。
//!
//! 从生产文件抽出，避免实现与测试混排；模块内 `use super::*;` 指向原生产模块，
//! 语义与抽出前一致。

use super::*;
use crate::ai::config::Capability;
use reqwest::Client;
use serde_json::Value;

fn vision_with(section: Value) -> OpenAiVisionProvider {
    let cfg = ProviderConfig::from_value(&section, Capability::Vision);
    OpenAiVisionProvider::new(OpenAiCompatProvider::new(Client::new(), cfg))
}

#[tokio::test]
async fn test_deepseek_vision_rejected_before_network() {
    let p = vision_with(json!({ "provider": "deepseek" }));
    let err = p
        .analyze(VisionRequest::new(
            "看图",
            vec!["https://a/x.png".to_string()],
        ))
        .await
        .unwrap_err();
    assert!(matches!(err, AiError::Config(_)));
    assert!(
        err.message().contains("DeepSeek"),
        "错误应点名供应商: {}",
        err.message()
    );
}

#[tokio::test]
async fn test_empty_image_urls_rejected_before_network() {
    let p = vision_with(json!({ "provider": "openai" }));
    let err = p
        .analyze(VisionRequest::new("看图", vec![]))
        .await
        .unwrap_err();
    assert!(matches!(err, AiError::Config(_)));
}

#[test]
fn test_vision_channel_defaults_to_multimodal_model() {
    let p = vision_with(json!({ "provider": "openai" }));
    assert_eq!(p.config().model, "gpt-4o");
    assert_eq!(p.config().timeout_secs, 90);
}
