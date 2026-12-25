//! P3 · 埋点下沉 L2（设计 §4.2「日志」/ §E 可观测）。
//!
//! # P3 前的问题
//!
//! `ai_prompt_logs` 的写入只发生在 `application/ai_service.rs` 的 **2 处**，
//! 覆盖 `/api/llm/optimize`、`/api/ai/text/optimize`、`/api/ai/image/edit` 三个入口；
//! 属性填充、参数填充、评论摘要、类目推荐这 **4 个入口完全没有埋点**——
//! 线上出问题时既查不到调用记录，也算不出 token 成本。
//!
//! # P3 的做法
//!
//! 把埋点从 L3（业务服务，靠人自觉调用）下沉到 **L2（capability 层，自动执行）**：
//! 任何一次经 `OpenAiCompatProvider` 发出的 HTTP 调用都会写一条日志，
//! **7 个入口零遗漏**，且新增入口天然带埋点。
//!
//! # 字段补齐
//!
//! `ai_prompt_logs` 新增 6 列（`db.rs` 已做幂等 ALTER）：
//! `prompt_id` / `capability` / `prompt_tokens` / `completion_tokens` /
//! `estimated_cost` / `trace_id`。
//!
//! # 业务上下文怎么带下来
//!
//! L1/L2 只知道 provider 与 model，不知道 `product_id` / `field` / `prompt_id`。
//! 这些信息用 **tokio task-local**（[`with_call_context`]）从 L3 透传下来，
//! 而不是把它们塞进 provider 的方法签名污染 L1 契约。未设置上下文时字段落默认值，
//! 日志照样写——「拿不到业务上下文」绝不能变成「不记日志」。

use std::future::Future;
use std::sync::Arc;
use std::time::Instant;

use async_trait::async_trait;
use serde_json::{json, Value};

use crate::ai::config::Capability;
use crate::ai::error::AiError;
use crate::ai::provider::{extract_image_urls, extract_message_content, unwrap_response};

/// 单个日志文本字段的最大保留长度（字符）。
///
/// 视觉请求可能带 base64 data URL，整包可达数 MB；不截断会把 SQLite 撑爆。
pub const MAX_LOG_TEXT_CHARS: usize = 4000;

/// 调用状态：成功。
pub const STATUS_SUCCESS: &str = "success";
/// 调用状态：失败。
pub const STATUS_ERROR: &str = "error";

// ─────────────────────────── 业务调用上下文 ───────────────────────────

/// 一次业务调用的上下文（由 L3 设置，L2 埋点时读取）。
#[derive(Debug, Clone)]
pub struct CallContext {
    /// 商品 ID；无关联商品时为 0。
    pub product_id: i64,
    /// 业务字段名（title / description / image / review_summary ...）。
    pub field: String,
    /// 本次调用使用的 `prompt_id`（来自 [`crate::ai::prompt`] 注册表）。
    pub prompt_id: Option<String>,
    /// 链路 ID：同一业务请求内的多次 AI 调用共享同一个 trace_id。
    pub trace_id: String,
}

impl Default for CallContext {
    fn default() -> Self {
        Self::new()
    }
}

impl CallContext {
    /// 新建上下文并自动生成 trace_id。
    pub fn new() -> Self {
        Self {
            product_id: 0,
            field: String::new(),
            prompt_id: None,
            trace_id: new_trace_id(),
        }
    }

    /// 设置商品 ID。
    pub fn with_product_id(mut self, product_id: i64) -> Self {
        self.product_id = product_id;
        self
    }

    /// 设置业务字段名。
    pub fn with_field(mut self, field: impl Into<String>) -> Self {
        self.field = field.into();
        self
    }

    /// 设置 `prompt_id`。
    pub fn with_prompt_id(mut self, prompt_id: impl Into<String>) -> Self {
        self.prompt_id = Some(prompt_id.into());
        self
    }

    /// 复用一个既有 trace_id（**P4 多段链路必需**）。
    ///
    /// 卖点图是「vision → reason → image」三段独立的 AI 调用，各段需要各自的
    /// `field` / `prompt_id`，但必须挂在同一条链路上；image 段单独重跑时也要
    /// 落回原来的 trace_id，否则 `ai_prompt_logs` 里查不出「这张图重试过几次」。
    ///
    /// 空串会被忽略（保留自动生成的 trace_id），避免一个漏传的参数把整条链路
    /// 的 trace_id 洗成空。
    pub fn with_trace_id(mut self, trace_id: impl Into<String>) -> Self {
        let id = trace_id.into();
        if !id.trim().is_empty() {
            self.trace_id = id;
        }
        self
    }
}

tokio::task_local! {
    /// 当前任务的业务调用上下文。
    static CALL_CONTEXT: CallContext;
}

/// 在 `ctx` 上下文中执行 `fut`，期间 L2 埋点会自动带上这些业务字段。
///
/// 注意：task-local **不会**传播到 `tokio::spawn` 出去的子任务
/// （包括 [`super::concurrency::run_batch`] 的子任务）。批量场景如需带上下文，
/// 应在每个子任务内部再包一层本函数。
pub async fn with_call_context<F, T>(ctx: CallContext, fut: F) -> T
where
    F: Future<Output = T>,
{
    CALL_CONTEXT.scope(ctx, fut).await
}

/// 读取当前任务的业务调用上下文；未设置时返回 `None`。
pub fn current_context() -> Option<CallContext> {
    CALL_CONTEXT.try_with(|c| c.clone()).ok()
}

/// 生成链路 ID：`<毫秒时间戳16进制>-<随机32位16进制>`。
///
/// 只用 `chrono` + `rand`（均为既有依赖），不引 uuid。
pub fn new_trace_id() -> String {
    use rand::Rng;
    let ts = chrono::Local::now().timestamp_millis().max(0) as u64;
    let salt: u32 = rand::thread_rng().gen();
    format!("{:x}-{:08x}", ts, salt)
}

// ─────────────────────────── 日志记录 ───────────────────────────

/// 一条 AI 调用日志（与 `ai_prompt_logs` 表字段一一对应）。
#[derive(Debug, Clone)]
pub struct AiCallLog {
    /// 商品 ID。
    pub product_id: i64,
    /// 业务字段名。
    pub field: String,
    /// 供应商标识。
    pub provider: String,
    /// 模型名。
    pub model: String,
    /// 请求内容摘要（已截断）。
    pub request_prompt: String,
    /// 响应文本（已截断）。
    pub response_text: String,
    /// 响应图片 URL。
    pub response_image_urls: Vec<String>,
    /// 耗时（毫秒）。
    pub duration_ms: i64,
    /// success / error。
    pub status: String,
    /// 失败原因（成功时为空串）。
    pub error: String,
    /// P3 新增：prompt 主键。
    pub prompt_id: String,
    /// P3 新增：能力通道（text / vision / image）。
    pub capability: String,
    /// P3 新增：输入 token 数。
    pub prompt_tokens: i64,
    /// P3 新增：输出 token 数。
    pub completion_tokens: i64,
    /// P3 新增：估算成本（美元，尽力而为）。
    pub estimated_cost: f64,
    /// P3 新增：链路 ID。
    pub trace_id: String,
}

impl AiCallLog {
    /// 序列化为 Repository 可消费的 `Value`。
    pub fn to_value(&self) -> Value {
        json!({
            "product_id": self.product_id,
            "field": self.field,
            "provider": self.provider,
            "model": self.model,
            "request_prompt": self.request_prompt,
            "response_text": self.response_text,
            "response_image_urls": self.response_image_urls,
            "duration_ms": self.duration_ms,
            "status": self.status,
            "error": self.error,
            "prompt_id": self.prompt_id,
            "capability": self.capability,
            "prompt_tokens": self.prompt_tokens,
            "completion_tokens": self.completion_tokens,
            "estimated_cost": self.estimated_cost,
            "trace_id": self.trace_id,
        })
    }
}

/// 日志落地通道。
///
/// 抽成 trait 的唯一目的是**可测**：契约测试注入 [`RecordingLogSink`]
/// 断言字段，无需起 SQLite、无需网络。
#[async_trait]
pub trait AiLogSink: Send + Sync {
    /// 写入一条日志。实现必须自行吞掉错误——埋点失败绝不能影响主链路。
    async fn write(&self, record: Value);
}

/// 生产实现：写入 `ai_prompt_logs` 表。
pub struct SqliteLogSink;

#[async_trait]
impl AiLogSink for SqliteLogSink {
    async fn write(&self, record: Value) {
        use crate::persistence::repositories::ai_prompt_log_repository::{
            AiPromptLogRepository, RusqliteAiPromptLogRepository,
        };
        if let Err(e) = RusqliteAiPromptLogRepository::insert(&record).await {
            log::warn!("[AI][log] 写入 ai_prompt_logs 失败（不影响主链路）: {}", e);
        }
    }
}

/// 测试用实现：把记录攒在内存里供断言。
#[derive(Default)]
pub struct RecordingLogSink {
    records: std::sync::Mutex<Vec<Value>>,
}

impl RecordingLogSink {
    /// 新建空记录器。
    pub fn new() -> Self {
        Self::default()
    }

    /// 已记录的条数。
    pub fn len(&self) -> usize {
        self.records.lock().map(|g| g.len()).unwrap_or(0)
    }

    /// 是否一条都没有。
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// 取全部记录的快照。
    pub fn records(&self) -> Vec<Value> {
        self.records.lock().map(|g| g.clone()).unwrap_or_default()
    }

    /// 取最后一条记录。
    pub fn last(&self) -> Option<Value> {
        self.records.lock().ok().and_then(|g| g.last().cloned())
    }
}

#[async_trait]
impl AiLogSink for RecordingLogSink {
    async fn write(&self, record: Value) {
        if let Ok(mut guard) = self.records.lock() {
            guard.push(record);
        }
    }
}

/// 日志通道注册表：决定这一批埋点写到哪里。
pub struct LogRegistry {
    sink: Arc<dyn AiLogSink>,
}

impl LogRegistry {
    /// 用指定 sink 构造。
    pub fn new(sink: Arc<dyn AiLogSink>) -> Self {
        Self { sink }
    }

    /// 当前 sink。
    pub fn sink(&self) -> Arc<dyn AiLogSink> {
        self.sink.clone()
    }
}

impl Default for LogRegistry {
    fn default() -> Self {
        Self::new(Arc::new(SqliteLogSink))
    }
}

static GLOBAL_LOG_REGISTRY: std::sync::OnceLock<LogRegistry> = std::sync::OnceLock::new();

/// 进程级日志注册表（生产路径：写 SQLite）。
pub fn log_registry() -> &'static LogRegistry {
    GLOBAL_LOG_REGISTRY.get_or_init(LogRegistry::default)
}

// ─────────────────────────── 埋点主函数 ───────────────────────────

/// 记录一次 AI 调用。**永不返回错误、永不 panic**——埋点不得影响主链路。
///
/// 业务字段（`product_id` / `field`）来自 [`current_context`]；
/// `prompt_id` 优先取显式入参，其次取上下文；`trace_id` 同理。
///
/// # 参数
///
/// - `registry`：日志通道（生产传 [`log_registry`]，测试传注入 sink 的实例）；
/// - `capability`：能力通道，用于分通道统计；
/// - `prompt_id`：本次调用使用的 prompt 主键（provider 层通常为 `None`，由上下文补）；
/// - `provider` / `model`：供应商与模型；
/// - `trace_id`：链路 ID，空串表示由上下文或本函数生成；
/// - `started_at`：请求开始时刻，用于算耗时；
/// - `result`：provider 的原始返回（成功时是完整响应体，便于抽 usage）。
#[allow(clippy::too_many_arguments)]
pub async fn log_ai_call(
    registry: &LogRegistry,
    capability: Capability,
    prompt_id: Option<&str>,
    provider: &str,
    model: &str,
    trace_id: &str,
    started_at: Instant,
    result: &Result<Value, AiError>,
) {
    log_ai_call_with_request(
        registry, capability, prompt_id, provider, model, trace_id, "", started_at, result,
    )
    .await;
}

/// 与 [`log_ai_call`] 相同，但额外带上请求内容摘要（provider 层手里有 payload 时用）。
///
/// 这是**唯一**的埋点实现，[`log_ai_call`] 只是它 `request_digest = ""` 的薄封装。
#[allow(clippy::too_many_arguments)]
pub async fn log_ai_call_with_request(
    registry: &LogRegistry,
    capability: Capability,
    prompt_id: Option<&str>,
    provider: &str,
    model: &str,
    trace_id: &str,
    request_digest: &str,
    started_at: Instant,
    result: &Result<Value, AiError>,
) {
    let ctx = current_context();
    let duration_ms = started_at.elapsed().as_millis() as i64;

    let resolved_prompt_id = prompt_id
        .map(|s| s.to_string())
        .or_else(|| ctx.as_ref().and_then(|c| c.prompt_id.clone()))
        .unwrap_or_default();
    let resolved_trace_id = if !trace_id.is_empty() {
        trace_id.to_string()
    } else {
        ctx.as_ref()
            .map(|c| c.trace_id.clone())
            .unwrap_or_else(new_trace_id)
    };

    let (status, response_text, image_urls, error, prompt_tokens, completion_tokens) = match result
    {
        Ok(body) => {
            let (pt, ct) = extract_usage(body);
            (
                STATUS_SUCCESS.to_string(),
                extract_message_content(body).unwrap_or_default(),
                extract_image_urls(body),
                String::new(),
                pt,
                ct,
            )
        }
        Err(e) => (
            STATUS_ERROR.to_string(),
            String::new(),
            Vec::new(),
            e.to_string(),
            0,
            0,
        ),
    };

    let estimated_cost = estimate_cost(
        capability,
        model,
        prompt_tokens,
        completion_tokens,
        image_urls.len(),
    );

    let record = AiCallLog {
        product_id: ctx.as_ref().map(|c| c.product_id).unwrap_or(0),
        field: ctx
            .as_ref()
            .map(|c| c.field.clone())
            .filter(|f| !f.is_empty())
            .unwrap_or_else(|| capability.as_str().to_string()),
        provider: provider.to_string(),
        model: model.to_string(),
        request_prompt: truncate(request_digest),
        response_text: truncate(&response_text),
        response_image_urls: image_urls,
        duration_ms,
        status,
        error: truncate(&error),
        prompt_id: resolved_prompt_id,
        capability: capability.as_str().to_string(),
        prompt_tokens,
        completion_tokens,
        estimated_cost,
        trace_id: resolved_trace_id,
    };

    emit(registry, record).await;
}

/// 落地一条记录并打一行结构化日志。
async fn emit(registry: &LogRegistry, record: AiCallLog) {
    log::info!(
        "[AI][log] capability={} provider={} model={} prompt_id={} trace_id={} status={} 耗时{}ms tokens={}+{} cost≈${:.6}",
        record.capability,
        record.provider,
        record.model,
        if record.prompt_id.is_empty() { "-" } else { &record.prompt_id },
        record.trace_id,
        record.status,
        record.duration_ms,
        record.prompt_tokens,
        record.completion_tokens,
        record.estimated_cost
    );
    registry.sink().write(record.to_value()).await;
}

// ─────────────────────────── 辅助函数 ───────────────────────────

/// 从响应体的 `usage` 段抽取 token 数；缺失时为 `(0, 0)`。
///
/// 兼容部分中转网关把响应再包一层 `data` 的形态（见
/// [`crate::ai::provider::unwrap_response`]）。
pub fn extract_usage(body: &Value) -> (i64, i64) {
    let usage = &unwrap_response(body)["usage"];
    let prompt = usage["prompt_tokens"].as_i64().unwrap_or(0).max(0);
    let completion = usage["completion_tokens"].as_i64().unwrap_or(0).max(0);
    (prompt, completion)
}

/// 每千 token 单价（美元）：`(输入价, 输出价)`。
///
/// **尽力而为的估算**，不是账单。命中规则为模型名前缀匹配（小写）；
/// 未知模型返回 `(0.0, 0.0)`，即成本记 0 而不是瞎猜。
fn token_price_per_1k(model: &str) -> (f64, f64) {
    let m = model.to_ascii_lowercase();
    // 顺序敏感：更长的前缀必须排在更短的前面（gpt-4o-mini 在 gpt-4o 之前）。
    const TABLE: &[(&str, f64, f64)] = &[
        ("gpt-4o-mini", 0.000_15, 0.000_60),
        ("gpt-4o", 0.002_50, 0.010_00),
        ("gpt-4-turbo", 0.010_00, 0.030_00),
        ("gpt-4", 0.030_00, 0.060_00),
        ("gpt-3.5", 0.000_50, 0.001_50),
        ("deepseek-reasoner", 0.000_55, 0.002_19),
        ("deepseek-chat", 0.000_27, 0.001_10),
        ("qwen-max", 0.001_60, 0.006_40),
        ("qwen-plus", 0.000_80, 0.002_00),
        ("qwen-turbo", 0.000_30, 0.000_60),
    ];
    for (prefix, input, output) in TABLE {
        if m.starts_with(prefix) {
            return (*input, *output);
        }
    }
    (0.0, 0.0)
}

/// 单张图片单价（美元）。未知模型返回 0。
fn image_price_per_item(model: &str) -> f64 {
    let m = model.to_ascii_lowercase();
    const TABLE: &[(&str, f64)] = &[
        ("dall-e-3", 0.040),
        ("dall-e-2", 0.020),
        ("gpt-image-1", 0.040),
    ];
    for (prefix, price) in TABLE {
        if m.starts_with(prefix) {
            return *price;
        }
    }
    0.0
}

/// 估算本次调用成本（美元）。
///
/// - text / vision：按 token 单价折算；
/// - image：按出图张数 × 单图价折算（图像响应没有 `usage`）。
pub fn estimate_cost(
    capability: Capability,
    model: &str,
    prompt_tokens: i64,
    completion_tokens: i64,
    image_count: usize,
) -> f64 {
    if capability == Capability::Image {
        return image_price_per_item(model) * image_count as f64;
    }
    let (input_price, output_price) = token_price_per_1k(model);
    let cost = (prompt_tokens.max(0) as f64) / 1000.0 * input_price
        + (completion_tokens.max(0) as f64) / 1000.0 * output_price;
    // 归一到 6 位小数，避免浮点尾巴污染 DB。
    (cost * 1_000_000.0).round() / 1_000_000.0
}

/// 把请求体压成可入库的摘要：只取 messages 的 content / prompt，并截断。
///
/// 直接存整个 payload 是不可行的——视觉请求里的 base64 图片能有几 MB。
pub fn digest_payload(payload: &Value) -> String {
    if let Some(messages) = payload.get("messages").and_then(|v| v.as_array()) {
        let mut parts: Vec<String> = Vec::with_capacity(messages.len());
        for msg in messages {
            let role = msg.get("role").and_then(|v| v.as_str()).unwrap_or("");
            let content = match msg.get("content") {
                Some(Value::String(s)) => s.clone(),
                Some(Value::Array(items)) => items
                    .iter()
                    .map(|part| match part.get("type").and_then(|v| v.as_str()) {
                        Some("text") => part
                            .get("text")
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .to_string(),
                        // 图片 part 只记 URL 前缀，绝不把 base64 灌进日志。
                        Some("image_url") => {
                            let url = part["image_url"]["url"].as_str().unwrap_or("");
                            format!("[image_url:{}]", truncate_to(url, 120))
                        }
                        _ => String::new(),
                    })
                    .filter(|s| !s.is_empty())
                    .collect::<Vec<_>>()
                    .join(" "),
                _ => String::new(),
            };
            parts.push(format!("{}: {}", role, content));
        }
        return truncate(&parts.join("\n"));
    }
    if let Some(prompt) = payload.get("prompt").and_then(|v| v.as_str()) {
        return truncate(prompt);
    }
    truncate(&payload.to_string())
}

/// 按 [`MAX_LOG_TEXT_CHARS`] 截断（字符边界安全）。
pub fn truncate(text: &str) -> String {
    truncate_to(text, MAX_LOG_TEXT_CHARS)
}

/// 按指定字符数截断，超长时追加省略标记。
fn truncate_to(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_string();
    }
    let head: String = text.chars().take(max_chars).collect();
    format!("{}…[truncated]", head)
}

#[cfg(test)]
#[path = "tests_logging.rs"]
mod tests_logging;
