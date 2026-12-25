//! 视觉 Provider：在 [`OpenAiCompatProvider`] 之上封装多模态视觉能力。
//!
//! 与改造前 `llm::parse_dimensions_from_image` 的**假视觉**（把图片 URL 当纯文本
//! 拼进 prompt，模型根本看不到图，现状缺口 §1.2#6）不同，本实现按 OpenAI 多模态
//! 规范发送 `image_url` content part，是真正的读图。
//!
//! 视觉通道走独立配置（`ai.vision`）：DeepSeek 无视觉能力，与文本共用 provider
//! 会返回语义不明的 400，因此这里先做能力校验再发请求。

use async_trait::async_trait;

use crate::ai::config::ProviderConfig;
use crate::ai::error::AiError;
use crate::ai::provider::{
    extract_message_content, ChatMessage, OpenAiCompatProvider, VisionProvider, VisionRequest,
    VisionResponse,
};
use serde_json::json;

/// OpenAI 兼容视觉 Provider（如 gpt-4o）。
pub struct OpenAiVisionProvider {
    inner: OpenAiCompatProvider,
}

impl OpenAiVisionProvider {
    /// 基于底层 OpenAI 兼容 Provider 构造。
    pub fn new(inner: OpenAiCompatProvider) -> Self {
        Self { inner }
    }

    /// 只读访问视觉通道配置。
    pub fn config(&self) -> &ProviderConfig {
        self.inner.config()
    }

    /// 校验该供应商是否具备视觉能力。
    fn ensure_supported(&self) -> Result<(), AiError> {
        let cfg = self.inner.config();
        if !cfg.supports_vision() {
            return Err(AiError::Config(format!(
                "{} 不支持视觉能力，请在「AI 配置」的 ai.vision 段单独配置支持多模态的供应商（如 openai / gpt-4o）。",
                cfg.provider_display()
            )));
        }
        Ok(())
    }
}

#[async_trait]
impl VisionProvider for OpenAiVisionProvider {
    async fn analyze(&self, req: VisionRequest) -> Result<VisionResponse, AiError> {
        self.ensure_supported()?;
        if req.image_urls.is_empty() {
            return Err(AiError::Config("视觉分析至少需要一张图片 URL".to_string()));
        }

        let cfg = self.inner.config();
        let mut messages: Vec<ChatMessage> = Vec::with_capacity(2);
        if let Some(system) = req.system.as_ref() {
            messages.push(ChatMessage::system(system.clone()));
        }
        messages.push(ChatMessage::user_multimodal(
            req.prompt.clone(),
            &req.image_urls,
        ));

        let mut payload = json!({
            "model": cfg.model,
            "messages": messages.iter().map(|m| m.to_value()).collect::<Vec<_>>(),
            "temperature": req.temperature,
        });
        if req.json_object {
            payload["response_format"] = json!({ "type": "json_object" });
        }

        log::info!(
            "[AI] vision 请求开始 | provider={} model={} images={}",
            cfg.provider,
            cfg.model,
            req.image_urls.len()
        );

        let data = self.inner.vision_completions(payload).await?;
        let content = extract_message_content(&data)?;
        Ok(VisionResponse { content, raw: data })
    }
}

#[cfg(test)]
#[path = "tests_vision.rs"]
mod tests_vision;
