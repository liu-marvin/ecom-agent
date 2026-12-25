//! `openai_compat.rs` 中 `mod tests` 的测试代码。
//!
//! 从生产文件抽出，避免实现与测试混排；模块内 `use super::*;` 指向原生产模块，
//! 语义与抽出前一致。

use super::*;
use crate::ai::config::Capability;
use crate::ai::provider::ChatMessage;

fn provider_with(section: Value) -> OpenAiCompatProvider {
    let cfg = ProviderConfig::from_value(&section, Capability::Text);
    OpenAiCompatProvider::new(Client::new(), cfg)
}

#[test]
fn test_build_chat_payload_uses_configured_model_and_messages() {
    let p = provider_with(json!({ "provider": "openai", "model": "gpt-4o" }));
    let req = ChatRequest::new(vec![
        ChatMessage::system("你是专家"),
        ChatMessage::user("优化标题"),
    ]);
    let payload = p.build_chat_payload(&req);

    assert_eq!(payload["model"].as_str(), Some("gpt-4o"));
    let msgs = payload["messages"].as_array().expect("应含 messages");
    assert_eq!(msgs.len(), 2);
    assert_eq!(msgs[0]["role"].as_str(), Some("system"));
    assert_eq!(msgs[1]["role"].as_str(), Some("user"));
    assert!(
        payload.get("response_format").is_none(),
        "默认不应带 response_format"
    );
}

#[test]
fn test_build_chat_payload_json_object_and_model_override() {
    let p = provider_with(json!({ "provider": "deepseek" }));
    let req = ChatRequest::new(vec![ChatMessage::user("x")])
        .with_temperature(0.1)
        .with_json_object(true);
    let payload = p.build_chat_payload(&req);

    assert_eq!(
        payload["model"].as_str(),
        Some("deepseek-chat"),
        "应落供应商默认模型"
    );
    assert_eq!(
        payload["response_format"]["type"].as_str(),
        Some("json_object")
    );
    assert!((payload["temperature"].as_f64().unwrap_or(0.0) - 0.1).abs() < 1e-6);
}

#[test]
fn test_endpoints_are_provider_scoped() {
    let p = provider_with(json!({ "provider": "openai", "base_url": "http://127.0.0.1:8080/v1" }));
    assert_eq!(
        p.config().endpoint(PATH_CHAT_COMPLETIONS),
        "http://127.0.0.1:8080/v1/chat/completions"
    );
    assert_eq!(
        p.config().endpoint(PATH_IMAGE_GENERATIONS),
        "http://127.0.0.1:8080/v1/images/generations"
    );
    assert_eq!(
        p.config().endpoint(PATH_IMAGE_EDITS),
        "http://127.0.0.1:8080/v1/images/edits"
    );
}

#[tokio::test]
async fn test_llm_disabled_blocks_text_and_vision_but_keeps_image_allowed() {
    let p = provider_with(json!({
        "provider": "openai",
        "base_url": "http://127.0.0.1:1/v1",
        "api_key": "sk-test",
        "model": "gpt-4o"
    }))
    .with_llm_enabled_override(Some(false));

    let chat_err = p
        .chat_completions(json!({ "model": "gpt-4o" }))
        .await
        .unwrap_err();
    assert!(matches!(chat_err, AiError::Disabled(_)));
    assert!(chat_err.message().contains("LLM 请求已在系统设置中关闭"));

    let vision_err = p
        .vision_completions(json!({ "model": "gpt-4o" }))
        .await
        .unwrap_err();
    assert!(matches!(vision_err, AiError::Disabled(_)));
    assert!(vision_err.message().contains("LLM 请求已在系统设置中关闭"));

    let emb_err = p
        .embeddings(json!({ "model": "text-embedding-3-small" }))
        .await
        .unwrap_err();
    assert!(matches!(emb_err, AiError::Disabled(_)));

    let complete_err = p
        .complete(ChatRequest::new(vec![ChatMessage::user("hi")]))
        .await
        .unwrap_err();
    assert!(matches!(complete_err, AiError::Disabled(_)));

    assert!(
        p.ensure_llm_enabled(Capability::Image).await.is_ok(),
        "独立图片生成通道不应受 LLM 总开关阻断"
    );
}
