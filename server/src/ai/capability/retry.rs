//! P3 · 按幂等分档的重试（设计 §4.2「重试」/ §5.2「零重试」）。
//!
//! # 为什么要分档
//!
//! 「统一重试 3 次」在本项目里是**有害**的：
//!
//! | 通道 | 幂等性 | 重试一次的代价 |
//! |------|--------|----------------|
//! | text / vision | 幂等（同 prompt 同结果，只多花 token） | 可接受 |
//! | image | **不幂等**：`images/generations` 每次调用都真实出图并**真实计费** | 重复扣费 + 产生用户没要的图 |
//!
//! 因此：
//! - text / vision：仅对 **429 / 5xx / 超时** 退避重试 **2 次**（共 3 次尝试）；
//! - image：**零重试**（[`RetryPolicy::none`]），且该策略**不可被配置覆盖**
//!   （`ProviderConfig::from_value` 已在解析层强制 `retry = false`）。
//!
//! # 为什么 4xx 不重试
//!
//! 401（Key 无效）、402（余额不足）、400（请求格式被拒）、404（模型不存在）都是
//! **确定性失败**：同样的请求再发 100 次仍然是同样的错。重试只会放大延迟、
//! 掩盖真实原因。只有 429（限流）与 5xx（服务端抖动）以及超时才是「等一会儿可能就好」。
//!
//! # 退避
//!
//! 简单指数退避：`base * 2^(attempt-1)`，base = [`RETRY_BASE_DELAY_MS`] = 400ms。
//! 即 400ms → 800ms。刻意**不引入 jitter 库**（P3 铁律：不引新依赖），
//! 且本工具是单机桌面端，不存在大规模惊群问题。

use std::future::Future;
use std::time::Duration;

use crate::ai::config::{Capability, ProviderConfig};
use crate::ai::error::AiError;

/// 退避基数（毫秒）。第 n 次重试前等待 `RETRY_BASE_DELAY_MS * 2^(n-1)`。
pub const RETRY_BASE_DELAY_MS: u64 = 400;

/// text / vision 通道的总尝试次数（1 次首发 + 2 次重试）。
pub const RETRYABLE_MAX_ATTEMPTS: u32 = 3;

/// 零重试通道的总尝试次数（只发一次）。
pub const NO_RETRY_MAX_ATTEMPTS: u32 = 1;

/// 退避等待的上限（毫秒）。防止配置了极大 base 时把请求拖成假死。
const MAX_BACKOFF_MS: u64 = 30_000;

/// 重试策略。
///
/// 刻意做成 `Copy` 的纯值类型：策略只是两个数字，不该持有任何运行期状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RetryPolicy {
    /// 总尝试次数（含首次）。`1` 表示零重试。
    pub max_attempts: u32,
    /// 退避基数（毫秒）。
    pub base_delay_ms: u64,
}

impl Default for RetryPolicy {
    fn default() -> Self {
        Self::none()
    }
}

impl RetryPolicy {
    /// 自定义策略（测试可用极小 `base_delay_ms` 以免拖慢用例）。
    pub const fn new(max_attempts: u32, base_delay_ms: u64) -> Self {
        Self {
            max_attempts,
            base_delay_ms,
        }
    }

    /// 零重试：只发一次，失败即返回。图像通道恒为此策略。
    pub const fn none() -> Self {
        Self {
            max_attempts: NO_RETRY_MAX_ATTEMPTS,
            base_delay_ms: RETRY_BASE_DELAY_MS,
        }
    }

    /// 幂等通道的标准策略：3 次尝试、400ms 起指数退避。
    pub const fn idempotent() -> Self {
        Self {
            max_attempts: RETRYABLE_MAX_ATTEMPTS,
            base_delay_ms: RETRY_BASE_DELAY_MS,
        }
    }

    /// 按能力通道取默认策略：text / vision 可重试，image 零重试。
    pub fn for_capability(capability: Capability) -> Self {
        match capability {
            Capability::Text | Capability::Vision => Self::idempotent(),
            Capability::Image => Self::none(),
        }
    }

    /// 按通道配置取策略。
    ///
    /// 双保险：既尊重 `ProviderConfig::retry` 开关，又对 image 通道强制零重试
    /// ——即使某天有人绕过 `from_value` 手工把 `retry` 置 true 也不会重复计费。
    pub fn from_config(config: &ProviderConfig) -> Self {
        if config.capability == Capability::Image || !config.retry {
            return Self::none();
        }
        Self::for_capability(config.capability)
    }

    /// 允许的重试次数（= 总尝试次数 - 1）。
    pub fn max_retries(&self) -> u32 {
        self.max_attempts.saturating_sub(1)
    }

    /// 是否完全不重试。
    pub fn is_disabled(&self) -> bool {
        self.max_attempts <= 1
    }

    /// 第 `attempt` 次尝试失败后应等待的时长（`attempt` 从 1 开始）。
    pub fn backoff(&self, attempt: u32) -> Duration {
        let shift = attempt.saturating_sub(1).min(16);
        let ms = self
            .base_delay_ms
            .saturating_mul(1u64 << shift)
            .min(MAX_BACKOFF_MS);
        Duration::from_millis(ms)
    }
}

/// 该错误是否值得重试。
///
/// 只有三类：
/// 1. [`AiError::RateLimited`]（HTTP 429）——服务商让我们慢一点；
/// 2. [`AiError::ProviderHttp`] 且状态码为 5xx——服务端抖动；
/// 3. [`AiError::Timeout`]——本地超时，请求可能压根没被处理完。
///
/// 其余一律不重试，包括 [`AiError::Network`]：设计 §4.2 明确限定重试面为
/// 「429 / 5xx / 超时」，连接层失败交由用户排查网络/代理，不做静默放大。
pub fn is_retryable(err: &AiError) -> bool {
    match err {
        AiError::RateLimited(_) => true,
        AiError::Timeout => true,
        AiError::ProviderHttp(status, _) => status.is_server_error(),
        AiError::Config(_)
        | AiError::Network(_)
        | AiError::ParseJson(_)
        | AiError::ImageHost(_)
        | AiError::Disabled(_) => false,
    }
}

/// 按 `policy` 执行 `f`，对可重试错误做指数退避重试。
///
/// - `capability` 只用于日志归因，不影响策略（策略已固化在 `policy` 里）；
/// - `f` 每次调用必须产出一个**全新的** future（因此是 `Fn() -> Fut` 而非 `Future`）；
/// - 退避用 [`tokio::time::sleep`]，不引入任何新依赖。
///
/// # 示例
///
/// ```ignore
/// let policy = RetryPolicy::from_config(&cfg);
/// let data = with_retry(policy, Capability::Text, || provider.post(&payload)).await?;
/// ```
pub async fn with_retry<T, F, Fut>(
    policy: RetryPolicy,
    capability: Capability,
    f: F,
) -> Result<T, AiError>
where
    F: Fn() -> Fut,
    Fut: Future<Output = Result<T, AiError>>,
{
    let max_attempts = policy.max_attempts.max(1);
    let mut attempt: u32 = 1;

    loop {
        match f().await {
            Ok(value) => {
                if attempt > 1 {
                    log::info!(
                        "[AI][retry] {} 第 {}/{} 次尝试成功",
                        capability.as_str(),
                        attempt,
                        max_attempts
                    );
                }
                return Ok(value);
            }
            Err(err) => {
                let retryable = is_retryable(&err);
                if attempt >= max_attempts || !retryable {
                    if attempt > 1 {
                        log::warn!(
                            "[AI][retry] {} 重试耗尽 | 共 {} 次尝试 code={} err={}",
                            capability.as_str(),
                            attempt,
                            err.code(),
                            err
                        );
                    } else if !retryable && !policy.is_disabled() {
                        log::debug!(
                            "[AI][retry] {} 不可重试错误，立即返回 | code={}",
                            capability.as_str(),
                            err.code()
                        );
                    }
                    return Err(err);
                }

                let delay = policy.backoff(attempt);
                log::warn!(
                    "[AI][retry] {} 第 {}/{} 次失败，{}ms 后重试 | code={} err={}",
                    capability.as_str(),
                    attempt,
                    max_attempts,
                    delay.as_millis(),
                    err.code(),
                    err
                );
                tokio::time::sleep(delay).await;
                attempt += 1;
            }
        }
    }
}

#[cfg(test)]
#[path = "tests_retry.rs"]
mod tests_retry;
