//! AI 抽象端口：文本优化与图片编辑。
//!
//! 为「AI 翻译/改图」模块提供统一契约，是 L3 业务服务（`application/*_service.rs`）
//! 依赖的稳定边界。
//!
//! **P1（AI 抽象收敛）后唯一实现为 [`crate::ai::AiModule`]**：原
//! `adapters::{openai_ai_adapter, deepseek_text_adapter}` 已删除，协议细节下沉到
//! `crate::ai::provider`。本文件只保留契约（请求结构 + trait + 错误枚举），
//! 不再自带 HTTP 解析工具函数——`classify_http_error` / `unwrap_response` 的
//! **唯一实现**已迁至 `crate::ai::{error, provider}`，此处仅 re-export 保持
//! 既有导入路径可用（全仓一份实现，杜绝两处拷贝漂移）。
use async_trait::async_trait;
use serde_json::Value;

pub use crate::ai::error::classify_http_error;
pub use crate::ai::provider::unwrap_response;

/// 文本优化请求。
#[derive(Debug, Clone)]
pub struct TextOptimizeRequest {
    pub original: String,
    pub field: String,
    pub context: Value,
    pub system: Option<String>,
}

/// 图片编辑/生成请求。
#[derive(Debug, Clone)]
pub struct ImageEditRequest {
    pub mode: String,
    pub image_urls: Vec<String>,
    pub reference_image_urls: Vec<String>,
    pub prompt: String,
    pub count: usize,
}

/// AI 适配器统一错误。
#[derive(Debug)]
pub enum AiError {
    /// 上游请求失败或返回非预期形态。
    RequestFailed(String),
    /// 内容安全策略拦截。
    ContentPolicy,
    /// 图片接口未返回图片 URL。
    NoImage,
}

impl std::fmt::Display for AiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            AiError::RequestFailed(s) => write!(f, "AI 请求失败: {}", s),
            AiError::ContentPolicy => write!(f, "内容安全策略拦截"),
            AiError::NoImage => write!(f, "未返回图片"),
        }
    }
}

impl std::error::Error for AiError {}

/// AI 能力端口：文本优化 + 图片处理。
#[async_trait]
pub trait AiPort: Send + Sync {
    /// 优化/翻译文本（标题、描述、要点、类目映射等）。
    async fn optimize_text(&self, req: TextOptimizeRequest) -> Result<String, AiError>;

    /// 图片编辑/生成。MVP 走 images/generations，后续可替换为 edits。
    async fn edit_image(&self, req: ImageEditRequest) -> Result<Vec<String>, AiError>;
}
