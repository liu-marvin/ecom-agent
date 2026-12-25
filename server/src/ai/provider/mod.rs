//! L1 Provider 层：只管 HTTP 协议与鉴权，不含任何业务语义。
//!
//! 设计 §2.1 的三层抽象中最底一层。上层（L2 Capability / L3 UseCase）只依赖本层
//! 的 trait，不感知具体厂商差异。
//!
//! - [`OpenAiCompatProvider`]：参数化的 OpenAI 兼容协议实现，一份代码覆盖
//!   OpenAI / DeepSeek / Qwen / 自建中转网关，替代改造前
//!   `OpenAiAdapter`(214 行) + `DeepSeekTextAdapter`(132 行) 中 90% 重复的 HTTP 逻辑。
//! - [`OpenAiVisionProvider`]：多模态视觉（真正带 `image_url` content part）。
//! - [`OpenAiImageProvider`]：图像生成 / 编辑。
//!
//! 三者共用同一个进程级 `reqwest::Client` 单例（由 [`crate::ai::AiModule`] 持有并下发），
//! 连接池复用，不再每请求 `Client::new()`。

pub mod image;
pub mod multipart;
pub mod openai_compat;
pub mod vision;

use async_trait::async_trait;
use serde_json::{json, Value};

pub use image::OpenAiImageProvider;
pub use multipart::{guess_image_mime, MultipartForm};
pub use openai_compat::OpenAiCompatProvider;
pub use vision::OpenAiVisionProvider;

use crate::ai::error::AiError;

/// 一条 chat 消息。`content` 用 [`Value`] 以同时承载纯文本与多模态 content parts。
#[derive(Debug, Clone)]
pub struct ChatMessage {
    /// system / user / assistant。
    pub role: String,
    /// 文本消息为字符串；多模态为 content part 数组。
    pub content: Value,
}

impl ChatMessage {
    /// 构造 system 消息。
    pub fn system(content: impl Into<String>) -> Self {
        Self {
            role: "system".to_string(),
            content: Value::String(content.into()),
        }
    }

    /// 构造纯文本 user 消息。
    pub fn user(content: impl Into<String>) -> Self {
        Self {
            role: "user".to_string(),
            content: Value::String(content.into()),
        }
    }

    /// 构造多模态 user 消息（文本 + 若干图片 URL）。
    pub fn user_multimodal(text: impl Into<String>, image_urls: &[String]) -> Self {
        let mut parts: Vec<Value> = vec![json!({ "type": "text", "text": text.into() })];
        for url in image_urls {
            parts.push(json!({ "type": "image_url", "image_url": { "url": url } }));
        }
        Self {
            role: "user".to_string(),
            content: Value::Array(parts),
        }
    }

    /// 序列化为 OpenAI 兼容的消息对象。
    pub fn to_value(&self) -> Value {
        json!({ "role": self.role, "content": self.content })
    }
}

/// 文本补全请求。
#[derive(Debug, Clone)]
pub struct ChatRequest {
    /// 消息列表（含 system）。
    pub messages: Vec<ChatMessage>,
    /// 采样温度。
    pub temperature: f32,
    /// 是否要求 `response_format = json_object`。
    pub json_object: bool,
    /// 覆盖配置里的模型名（不传则用 `ProviderConfig::model`）。
    pub model_override: Option<String>,
}

impl ChatRequest {
    /// 以默认参数（temperature 0.7、非 JSON 模式）构造。
    pub fn new(messages: Vec<ChatMessage>) -> Self {
        Self {
            messages,
            temperature: 0.7,
            json_object: false,
            model_override: None,
        }
    }

    /// 设置采样温度。
    pub fn with_temperature(mut self, temperature: f32) -> Self {
        self.temperature = temperature;
        self
    }

    /// 要求模型输出 JSON 对象。
    pub fn with_json_object(mut self, json_object: bool) -> Self {
        self.json_object = json_object;
        self
    }
}

/// 文本补全响应。
#[derive(Debug, Clone)]
pub struct ChatResponse {
    /// 首个 assistant content（已 trim）。
    pub content: String,
    /// 原始响应体，供上层取 usage / 埋点（P3 使用）。
    pub raw: Value,
}

/// 视觉理解请求。
#[derive(Debug, Clone)]
pub struct VisionRequest {
    /// 可选 system 指令。
    pub system: Option<String>,
    /// 用户提示词。
    pub prompt: String,
    /// 待分析图片 URL（真正作为 `image_url` content part 发送）。
    pub image_urls: Vec<String>,
    /// 采样温度。
    pub temperature: f32,
    /// 是否要求 JSON 输出。
    pub json_object: bool,
}

impl VisionRequest {
    /// 以默认参数构造（temperature 0.1，要求 JSON 输出）。
    pub fn new(prompt: impl Into<String>, image_urls: Vec<String>) -> Self {
        Self {
            system: None,
            prompt: prompt.into(),
            image_urls,
            temperature: 0.1,
            json_object: true,
        }
    }
}

/// 视觉理解响应。
#[derive(Debug, Clone)]
pub struct VisionResponse {
    /// 模型输出文本（已 trim）。
    pub content: String,
    /// 原始响应体。
    pub raw: Value,
}

/// 图像生成请求。
#[derive(Debug, Clone)]
pub struct ImageGenRequest {
    /// 生成提示词。
    pub prompt: String,
    /// 期望张数（实际张数受模型能力钳制）。
    pub count: usize,
    /// 尺寸，如 `1024x1024`。
    pub size: String,
}

impl ImageGenRequest {
    /// 以默认尺寸 1024x1024 构造。
    pub fn new(prompt: impl Into<String>, count: usize) -> Self {
        Self {
            prompt: prompt.into(),
            count,
            size: "1024x1024".to_string(),
        }
    }
}

/// 图像编辑请求。
///
/// **P4 起三字段全部生效**：只要 `image_urls` 或 `reference_image_urls` 非空，
/// [`OpenAiImageProvider::edit`] 就会下载图片并走 `images/edits`（multipart）；
/// 一张图都没有时回落 `images/generations`（与 P1–P3 行为等价）。
#[derive(Debug, Clone)]
pub struct ImageEditRequest {
    /// 编辑模式：generate / replace / translate 等。
    pub mode: String,
    /// 编辑提示词。
    pub prompt: String,
    /// 待编辑的原图。
    pub image_urls: Vec<String>,
    /// 参考图。
    pub reference_image_urls: Vec<String>,
    /// 期望张数。
    pub count: usize,
    /// 尺寸。
    pub size: String,
}

/// L1 文本供应商。
#[async_trait]
pub trait TextProvider: Send + Sync {
    /// 发起一次 chat completion。
    async fn complete(&self, req: ChatRequest) -> Result<ChatResponse, AiError>;
}

/// L1 视觉供应商。
#[async_trait]
pub trait VisionProvider: Send + Sync {
    /// 分析图片并返回模型输出。
    async fn analyze(&self, req: VisionRequest) -> Result<VisionResponse, AiError>;
}

/// L1 图像供应商。
#[async_trait]
pub trait ImageProvider: Send + Sync {
    /// 文生图。
    async fn generate(&self, req: ImageGenRequest) -> Result<Vec<String>, AiError>;
    /// 图生图 / 编辑。
    async fn edit(&self, req: ImageEditRequest) -> Result<Vec<String>, AiError>;
}

/// 兼容部分代理（如 Cline）把标准 OpenAI 响应再包一层 `data` 的情况。
///
/// 规则：若顶层存在 object 类型的 `data` 字段，则下钻到该内层对象作为「真正的响应」；
/// 否则返回原对象。这样顶层 `choices` 与 `data.choices` 都能正确取到，
/// 而标准图片响应（`data` 是数组，非 object）不会误下钻。
pub fn unwrap_response(body: &Value) -> &Value {
    match body.get("data") {
        Some(inner) if inner.is_object() => inner,
        _ => body,
    }
}

/// 从 chat 响应中提取首个 assistant content（已 trim）。
///
/// 只认正式 `content`。本地路由的 Claude 等 thinking 模型把思考过程放在
/// `reasoning_content`、把最终答案放在 `content`；token 预算不足时 `content`
/// 为 null、`reasoning_content` 只是半截思考文字。若回退取思考过程，会被当作
/// JSON 响应喂给下游解析器并静默降级，因此这里明确**不**回退——content 为空
/// 就是失败，由上层 fallback 切换到下一个候选模型。
pub fn extract_message_content(body: &Value) -> Result<String, AiError> {
    let msg = &unwrap_response(body)["choices"][0]["message"];

    if let Some(content) = msg["content"].as_str() {
        let trimmed = content.trim();
        if !trimmed.is_empty() {
            return Ok(trimmed.to_string());
        }
    }

    Err(AiError::ParseJson("响应缺少 content".to_string()))
}

/// 从 images 响应中提取全部图片 URL。
pub fn extract_image_urls(body: &Value) -> Vec<String> {
    unwrap_response(body)["data"]
        .as_array()
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v["url"].as_str().map(|s| s.to_string()))
                .collect()
        })
        .unwrap_or_default()
}

#[cfg(test)]
mod tests_provider;
