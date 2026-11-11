//! AI 模块统一错误契约（设计 §5.1）。
//!
//! 全部 AI 调用（文本 / 视觉 / 图像）统一抛出 [`AiError`]，取代此前散落在各适配器里的
//! 「吞异常返回 `json!({"source":"error"})`」软失败。
//!
//! 对外有三条消费路径：
//! 1. HTTP 直出：`impl IntoResponse`，输出 `{ "ok": false, "code": "...", "message": "..." }`；
//! 2. 结构化取值：[`AiError::to_error_value`]，供 application 层拼装既有 `Value` 返回形态；
//! 3. 旧契约桥接：`From<AiError> for adapter_port::ai_port::AiError`，
//!    保证 P1 期间 7 个原 AI 入口的错误文案逐字节不变（可回滚前提）。

use axum::http::StatusCode as HttpStatus;
use axum::response::{IntoResponse, Response};
use axum::Json;
use reqwest::StatusCode;
use serde_json::{json, Value};

use crate::adapter_port::ai_port::AiError as LegacyAiError;

/// AI 调用统一返回类型别名。
pub type AiResult<T> = Result<T, AiError>;

/// AI 调用统一错误。
#[derive(Debug, Clone)]
pub enum AiError {
    /// 配置缺失或非法（未配置 Key、供应商不支持该能力等）。
    Config(String),
    /// 网络层失败（DNS / 连接拒绝 / 连接重置），尚未拿到 HTTP 状态码。
    ///
    /// 设计 §5.1 的枚举草案未区分该场景。此处显式拆出，避免把连接失败
    /// 误报成 `ProviderHttp(502)` 而误导排查方向。
    Network(String),
    /// 供应商返回非 2xx（4xx / 5xx 分级，保留原始状态码与服务商原文）。
    ProviderHttp(StatusCode, String),
    /// 请求超时（已达 `ProviderConfig::timeout_secs`）。
    Timeout,
    /// 被限流（HTTP 429），携带服务商原文。
    RateLimited(String),
    /// 响应解析失败（`_extract_json` 三级容错仍失败 / 缺少 content）。
    ParseJson(String),
    /// 图床上传失败。
    ImageHost(String),
    /// 能力被 feature flag 关闭。
    Disabled(String),
}

impl AiError {
    /// 稳定错误码，供前端按 code 分支处理（不随文案变化）。
    pub fn code(&self) -> &'static str {
        match self {
            AiError::Config(_) => "CONFIG",
            AiError::Network(_) => "NETWORK",
            AiError::ProviderHttp(_, _) => "PROVIDER_HTTP",
            AiError::Timeout => "TIMEOUT",
            AiError::RateLimited(_) => "RATE_LIMITED",
            AiError::ParseJson(_) => "PARSE_JSON",
            AiError::ImageHost(_) => "IMAGE_HOST",
            AiError::Disabled(_) => "DISABLED",
        }
    }

    /// 可直接展示给用户的中文消息（HTTP 错误会附带可操作的排查提示）。
    pub fn message(&self) -> String {
        match self {
            AiError::Config(s) => s.clone(),
            AiError::Network(s) => s.clone(),
            AiError::ProviderHttp(status, msg) => classify_http_error(status.as_u16(), msg),
            AiError::Timeout => {
                "AI 请求超时：已达配置的 timeout_secs 上限，请稍后重试或调大超时时间。".to_string()
            }
            AiError::RateLimited(msg) => classify_http_error(429, msg),
            AiError::ParseJson(s) => s.clone(),
            AiError::ImageHost(s) => s.clone(),
            AiError::Disabled(s) => s.clone(),
        }
    }

    /// 映射为对外 HTTP 状态码。
    pub fn http_status(&self) -> u16 {
        match self {
            AiError::Config(_) => 500,
            AiError::Network(_) => 502,
            AiError::ProviderHttp(status, _) => status.as_u16(),
            AiError::Timeout => 504,
            AiError::RateLimited(_) => 429,
            AiError::ParseJson(_) => 502,
            AiError::ImageHost(_) => 502,
            AiError::Disabled(_) => 403,
        }
    }

    /// 统一错误 JSON 形态：`{ "ok": false, "code": "...", "message": "..." }`。
    pub fn to_error_value(&self) -> Value {
        json!({
            "ok": false,
            "code": self.code(),
            "message": self.message(),
        })
    }

    /// 按 HTTP 状态码归类：429 单列为 [`AiError::RateLimited`]，其余落 [`AiError::ProviderHttp`]。
    pub fn from_http(status: StatusCode, provider_msg: impl Into<String>) -> Self {
        let msg = provider_msg.into();
        if status.as_u16() == 429 {
            AiError::RateLimited(msg)
        } else {
            AiError::ProviderHttp(status, msg)
        }
    }
}

impl std::fmt::Display for AiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.message())
    }
}

impl std::error::Error for AiError {}

impl From<reqwest::Error> for AiError {
    fn from(e: reqwest::Error) -> Self {
        if e.is_timeout() {
            AiError::Timeout
        } else {
            AiError::Network(e.to_string())
        }
    }
}

impl IntoResponse for AiError {
    fn into_response(self) -> Response {
        let status =
            HttpStatus::from_u16(self.http_status()).unwrap_or(HttpStatus::INTERNAL_SERVER_ERROR);
        (status, Json(self.to_error_value())).into_response()
    }
}

/// 桥接到既有 [`adapter_port::ai_port::AiError`]（P1 兼容层）。
///
/// 7 个原 AI 入口仍以 `AiPort` 为业务接口，其错误文案已被现有测试锁定
/// （如「AI 请求失败: HTTP 402: 额度不足...」）。此处逐分支对齐旧文案，
/// 保证 P1 对外行为零差异。P2 起 UseCase 层直接消费 [`AiError`]，本桥接可移除。
///
/// [`adapter_port::ai_port::AiError`]: crate::adapter_port::ai_port::AiError
impl From<AiError> for LegacyAiError {
    fn from(e: AiError) -> Self {
        match e {
            AiError::Config(s)
            | AiError::Network(s)
            | AiError::ParseJson(s)
            | AiError::ImageHost(s)
            | AiError::Disabled(s) => LegacyAiError::RequestFailed(s),
            AiError::ProviderHttp(status, msg) => {
                LegacyAiError::RequestFailed(classify_http_error(status.as_u16(), &msg))
            }
            AiError::RateLimited(msg) => {
                LegacyAiError::RequestFailed(classify_http_error(429, &msg))
            }
            AiError::Timeout => LegacyAiError::RequestFailed(
                "AI 请求超时：已达配置的 timeout_secs 上限，请稍后重试或调大超时时间。".to_string(),
            ),
        }
    }
}

/// 将 LLM 服务商的 HTTP 失败状态码翻译成「可诊断」的中文提示。
///
/// 始终保留原始状态码与服务商返回的错误消息 `provider_msg`，便于排查。
/// 原位于 `adapter_port::ai_port`，P1 随协议层一并迁入 `ai` 模块（该处保留 re-export）。
pub fn classify_http_error(status: u16, provider_msg: &str) -> String {
    let hint = match status {
        401 | 403 => "鉴权失败：API Key 无效、缺失或格式错误。请检查设置里的 api_key。",
        402 | 429 => "额度不足/被限流：你的 LLM 服务商返回了该状态，通常是账户余额不足或被限流。这不是代码 bug——请到该服务商（即当前 base_url 指向的服务商）充值额度，或确认 base_url 是否指向了正确的服务商。",
        404 => "接口或模型不存在：检查 base_url 路径是否正确、model 名称是否在服务商处存在（注意不同服务商模型名不同）。",
        400 | 422 => "请求格式被拒：检查 model / messages 等字段是否符合该服务商的 OpenAI 兼容规范。",
        500..=599 => "服务商服务端错误：请稍后重试，或查看服务商状态页。",
        _ => "未知错误。",
    };
    format!("HTTP {}: {} | 服务商原文: {}", status, hint, provider_msg)
}

#[cfg(test)]
#[path = "tests_error.rs"]
mod tests_error;
