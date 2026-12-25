//! P3 · L2 Capability 层：横切关注点的**装配根**（设计 §2.1 L2 / §4.2）。
//!
//! # 这一层解决什么
//!
//! P1 把协议收敛到了 L1（[`crate::ai::provider`]），P2 把 prompt 收敛到了
//! [`crate::ai::prompt`]。但「每次 AI 调用都要做、又与业务无关」的三件事仍然缺位：
//!
//! | 关注点 | P3 前 | P3 后 |
//! |--------|-------|-------|
//! | 重试 | 完全没有：一次 429 直接失败给用户 | [`retry`]：text/vision 退避重试 2 次，image 零重试 |
//! | 并发 | 「有闸无门」：`AiModule` 建了 3 个 `Semaphore` 却没有任何 `acquire` | [`concurrency`]：provider 每次调用真正取许可 |
//! | 埋点 | 7 个入口只有 3 个写 `ai_prompt_logs`（5/7 漏埋） | [`logging`]：下沉到 L2，**7/7 零遗漏** |
//!
//! # 装配点
//!
//! [`guarded_json_call`] 是这三件事的**唯一组合点**，被
//! [`crate::ai::provider::OpenAiCompatProvider`] 的 4 个 HTTP 方法包裹使用。
//! 执行顺序刻意如此：
//!
//! ```text
//! acquire(闸)  →  with_retry( post_json )  →  log_ai_call(一次逻辑调用一条日志)
//!    ↑ 先限流再重试：重试期间持有许可，避免「重试风暴穿透闸门」
//!                                              ↑ 埋点在重试外层：3 次尝试 = 1 条日志，
//!                                                记录的是这次业务调用的最终结果
//! ```
//!
//! # 铁律
//!
//! 埋点**永不**影响主链路：[`logging::log_ai_call_with_request`] 自行吞掉全部错误，
//! 且 `guarded_json_call` 原样返回底层 `Result`，不因日志失败而改变返回值。

pub mod circuit_breaker;
pub mod concurrency;
pub mod logging;
pub mod retry;

use std::future::Future;
use std::time::Instant;

use serde_json::Value;

use crate::ai::config::{Capability, ProviderConfig};
use crate::ai::error::AiError;

pub use circuit_breaker::{
    init_circuit_breaker, circuit_breaker_registry, CircuitBreakerConfig, CircuitState,
};
pub use concurrency::{
    acquire, available_permits, count_outcome, install_limits, limit_for, run_batch,
    BatchItemResult,
};
pub use logging::{
    current_context, digest_payload, log_ai_call, log_ai_call_with_request, log_registry,
    new_trace_id, with_call_context, AiCallLog, AiLogSink, CallContext, LogRegistry,
    RecordingLogSink, SqliteLogSink,
};
pub use retry::{is_retryable, with_retry, RetryPolicy};

/// 解析某次调用的重试策略。
///
/// 三重保险，确保图像通道永不重试（重复计费不可逆）：
/// 1. `ProviderConfig::from_value` 解析时对 image 强制 `retry = false`；
/// 2. [`RetryPolicy::from_config`] 对 `capability == Image` 强制零重试；
/// 3. 本函数按**调用方声明的 capability** 再判一次——即便 provider 拿的是文本配置，
///    只要走的是图像端点就零重试。
pub fn policy_for(config: &ProviderConfig, capability: Capability) -> RetryPolicy {
    if capability == Capability::Image || !config.retry {
        return RetryPolicy::none();
    }
    RetryPolicy::for_capability(capability)
}

/// 带「并发闸 + 重试 + 埋点」的 JSON 调用（生产入口，日志写 `ai_prompt_logs`）。
///
/// - `config`：通道配置，提供 provider / model / max_concurrency / retry 开关；
/// - `capability`：**按端点语义**声明的通道（chat→Text，vision→Vision，images/*→Image）；
/// - `request_digest`：入库的请求摘要（用 [`digest_payload`] 生成，已剥离 base64 图片）；
/// - `call`：每次调用必须产出全新 future 的闭包（重试需要重发请求）。
pub async fn guarded_json_call<F, Fut>(
    config: &ProviderConfig,
    capability: Capability,
    request_digest: &str,
    call: F,
) -> Result<Value, AiError>
where
    F: Fn() -> Fut,
    Fut: Future<Output = Result<Value, AiError>>,
{
    guarded_json_call_with_registry(log_registry(), config, capability, request_digest, call).await
}

/// 与 [`guarded_json_call`] 相同，但日志通道可注入（契约测试用 [`RecordingLogSink`]）。
///
/// 这是**唯一**实现；[`guarded_json_call`] 只是它绑定生产 registry 的薄封装。
pub async fn guarded_json_call_with_registry<F, Fut>(
    registry: &LogRegistry,
    config: &ProviderConfig,
    capability: Capability,
    request_digest: &str,
    call: F,
) -> Result<Value, AiError>
where
    F: Fn() -> Fut,
    Fut: Future<Output = Result<Value, AiError>>,
{
    // 许可在本函数返回时随 `_permit` 一起释放；重试期间保持持有，
    // 保证「在途请求数 ≤ 闸门容量」对重试同样成立。
    let _permit = concurrency::acquire(capability, config.max_concurrency).await;

    let started = Instant::now();
    let result = retry::with_retry(policy_for(config, capability), capability, call).await;

    // 一次逻辑调用 = 一条日志（不是一次 HTTP 尝试一条），耗时含全部重试与退避。
    logging::log_ai_call_with_request(
        registry,
        capability,
        None,
        &config.provider,
        &config.model,
        "",
        request_digest,
        started,
        &result,
    )
    .await;

    result
}

#[cfg(test)]
mod tests_capability;
