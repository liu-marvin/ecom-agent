//! `config.rs` 中 `mod tests` 的测试代码。
//!
//! 从生产文件抽出，避免实现与测试混排；模块内 `use super::*;` 指向原生产模块，
//! 语义与抽出前一致。

use super::*;

#[test]
fn test_legacy_openai_section_maps_text_and_image_models() {
    let section = json!({
        "provider": "openai",
        "api_key": "sk-test",
        "base_url": "https://api.openai.com/v1",
        "model": "gpt-4o",
        "image_model": "dall-e-3"
    });
    let cfg = AiConfig::from_legacy_section(&section);
    assert_eq!(cfg.text.model, "gpt-4o", "文本模型应取 model");
    assert_eq!(cfg.image.model, "dall-e-3", "图像模型应优先取 image_model");
    assert!(cfg.image.supports_image_generation());
}

#[test]
fn test_legacy_deepseek_defaults_and_capability_flags() {
    let section = json!({ "provider": "deepseek", "api_key": "sk-x" });
    let cfg = AiConfig::from_legacy_section(&section);
    assert_eq!(cfg.text.base_url, "https://api.deepseek.com/v1");
    assert_eq!(cfg.text.model, "deepseek-chat");
    assert!(
        !cfg.image.supports_image_generation(),
        "DeepSeek 不支持图片生成"
    );
    assert!(!cfg.vision.supports_vision(), "DeepSeek 无视觉能力");
}

#[test]
fn test_image_channel_forces_zero_retry() {
    let section = json!({ "provider": "openai", "retry": true });
    let cfg = AiConfig::from_legacy_section(&section);
    assert!(!cfg.image.retry, "图像通道必须零重试，配置不可覆盖");
    assert!(cfg.text.retry, "文本通道默认允许重试");
}

#[test]
fn test_channel_default_timeouts_and_concurrency() {
    let cfg = AiConfig::default();
    assert_eq!(cfg.text.timeout_secs, DEFAULT_TEXT_TIMEOUT_SECS);
    assert_eq!(cfg.vision.timeout_secs, DEFAULT_VISION_TIMEOUT_SECS);
    assert_eq!(cfg.image.timeout_secs, DEFAULT_IMAGE_TIMEOUT_SECS);
    assert_eq!(cfg.text.max_concurrency, 8);
    assert_eq!(cfg.image.max_concurrency, 2);
}

#[test]
fn test_endpoint_normalizes_trailing_slash() {
    let section = json!({ "provider": "openai", "base_url": "https://gw.example.com/v1/" });
    let cfg = ProviderConfig::from_value(&section, Capability::Text);
    assert_eq!(
        cfg.endpoint("/chat/completions"),
        "https://gw.example.com/v1/chat/completions"
    );
}

#[test]
fn test_model_candidates_and_circuit_breaker_parse_from_ai_section() {
    let runtime = json!({
        "ai": {
            "text": {
                "provider": "openai",
                "base_url": "http://127.0.0.1:8082/v1",
                "model": "primary-model",
                "model_candidates": ["primary-model", "backup-a", "backup-b"]
            },
            "circuit_breaker": {
                "enabled": true,
                "failure_threshold": 2,
                "cooldown_secs": 30
            }
        }
    });
    let cfg = AiConfig::from_runtime(&runtime);
    assert_eq!(
        cfg.text.model_candidates,
        vec!["primary-model", "backup-a", "backup-b"],
        "候选模型链应按配置顺序解析"
    );
    assert_eq!(cfg.text.model, "primary-model");
    assert_eq!(cfg.circuit_breaker.failure_threshold, 2);
    assert_eq!(cfg.circuit_breaker.cooldown.as_secs(), 30);
    assert!(cfg.circuit_breaker.enabled);
}

#[test]
fn test_circuit_breaker_config_defaults_when_missing() {
    let cfg = AiConfig::from_runtime(&json!({}));
    assert!(cfg.circuit_breaker.enabled, "熔断默认开启");
    assert_eq!(cfg.circuit_breaker.failure_threshold, 3);
    assert_eq!(cfg.circuit_breaker.cooldown.as_secs(), 60);
}

/// 向后兼容主路径：只有存量 `llm` / `image_provider` 段时，三路应自动映射。
#[test]
fn test_from_runtime_falls_back_to_legacy_sections() {
    let runtime = json!({
        "llm": { "provider": "deepseek", "api_key": "sk-t", "model": "deepseek-chat" },
        "image_provider": { "provider": "openai", "api_key": "sk-i", "image_model": "dall-e-3" }
    });
    let cfg = AiConfig::from_runtime(&runtime);
    assert_eq!(cfg.text.provider, "deepseek", "llm 段应映射到 text 通道");
    assert_eq!(cfg.text.model, "deepseek-chat");
    assert_eq!(
        cfg.vision.provider, "deepseek",
        "缺 ai.vision 时由 llm 段兜底"
    );
    assert_eq!(
        cfg.image.provider, "openai",
        "image_provider 段应映射到 image 通道"
    );
    assert_eq!(cfg.image.model, "dall-e-3");
}

/// 新形态 `ai.*` 段存在时优先生效，且逐通道独立回退。
#[test]
fn test_from_runtime_prefers_new_ai_section_per_channel() {
    let runtime = json!({
        "ai": {
            "vision": { "provider": "openai", "api_key": "sk-v", "model": "gpt-4o" }
        },
        "llm": { "provider": "deepseek", "api_key": "sk-t" },
        "image_provider": { "provider": "openai", "image_model": "gpt-image-1" }
    });
    let cfg = AiConfig::from_runtime(&runtime);
    assert_eq!(cfg.vision.provider, "openai", "ai.vision 应优先于 llm 兜底");
    assert_eq!(cfg.vision.model, "gpt-4o");
    assert_eq!(
        cfg.text.provider, "deepseek",
        "未配 ai.text 时仍回退 llm 段"
    );
    assert_eq!(cfg.image.model, "gpt-image-1");
}

/// feature flag 默认行为：旧版高费用能力默认关闭，LLM 总开关默认开启，显式配置优先。
#[test]
fn test_flags_default_off_and_explicit_on() {
    assert_eq!(AiConfig::default().flags, AiFlags::default());
    assert!(!AiFlags::default().selling_point_image_enabled);
    assert!(!AiFlags::default().vision_enabled);
    assert!(AiFlags::default().llm_enabled);

    let runtime = json!({ "ai": { "flags": { "vision_enabled": true, "llm_enabled": false } } });
    let cfg = AiConfig::from_runtime(&runtime);
    assert!(cfg.flags.vision_enabled);
    assert!(!cfg.flags.llm_enabled, "显式关闭 llm_enabled 应生效");
    assert!(
        !cfg.flags.selling_point_image_enabled,
        "未显式开启的 flag 仍应关闭"
    );

    let missing_llm = json!({ "ai": { "flags": { "vision_enabled": true } } });
    assert!(
        AiConfig::from_runtime(&missing_llm).flags.llm_enabled,
        "旧配置缺失 llm_enabled 字段时应默认开启"
    );
}

#[test]
fn test_resolve_api_key_prefers_plaintext_then_env() {
    let mut cfg = ProviderConfig::defaults_for(Capability::Text);
    cfg.api_key = "plain".to_string();
    cfg.api_key_env = "AI_CFG_TEST_KEY_UNUSED".to_string();
    assert_eq!(cfg.resolve_api_key(), "plain");

    cfg.api_key = String::new();
    cfg.api_key_env = "AI_CFG_TEST_KEY_PRESENT".to_string();
    std::env::set_var("AI_CFG_TEST_KEY_PRESENT", "from-env");
    assert_eq!(cfg.resolve_api_key(), "from-env");
    std::env::remove_var("AI_CFG_TEST_KEY_PRESENT");
}
