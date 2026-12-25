//! `retry.rs` 中 `mod tests` 的测试代码。
//!
//! 从生产文件抽出，避免实现与测试混排；模块内 `use super::*;` 指向原生产模块，
//! 语义与抽出前一致。

use super::*;
use reqwest::StatusCode;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;

/// 测试用极短退避，避免用例耗时。
fn fast(max_attempts: u32) -> RetryPolicy {
    RetryPolicy::new(max_attempts, 1)
}

#[test]
fn test_policy_per_capability_text_retries_image_does_not() {
    assert_eq!(
        RetryPolicy::for_capability(Capability::Text).max_retries(),
        2
    );
    assert_eq!(
        RetryPolicy::for_capability(Capability::Vision).max_retries(),
        2
    );
    assert_eq!(
        RetryPolicy::for_capability(Capability::Image).max_retries(),
        0,
        "图片必须零重试，防重复计费"
    );
}

#[test]
fn test_policy_from_config_respects_switch_and_forces_image_zero() {
    let mut text = ProviderConfig::defaults_for(Capability::Text);
    assert!(
        !RetryPolicy::from_config(&text).is_disabled(),
        "文本默认允许重试"
    );
    text.retry = false;
    assert!(
        RetryPolicy::from_config(&text).is_disabled(),
        "retry=false 应关闭重试"
    );

    // 双保险：即便手工把 image 通道的 retry 置 true，也必须零重试。
    let mut image = ProviderConfig::defaults_for(Capability::Image);
    image.retry = true;
    assert!(
        RetryPolicy::from_config(&image).is_disabled(),
        "图像通道零重试不可被配置覆盖"
    );
}

#[test]
fn test_is_retryable_only_429_5xx_timeout() {
    assert!(is_retryable(&AiError::RateLimited("slow down".into())));
    assert!(is_retryable(&AiError::Timeout));
    assert!(is_retryable(&AiError::from_http(
        StatusCode::INTERNAL_SERVER_ERROR,
        "boom"
    )));
    assert!(is_retryable(&AiError::from_http(
        StatusCode::BAD_GATEWAY,
        "bad gw"
    )));

    // 4xx 一律不重试（401 鉴权 / 402 余额 / 400 格式 / 404 模型不存在）。
    for code in [401u16, 402, 400, 404, 403, 422] {
        let status = StatusCode::from_u16(code).expect("合法状态码");
        assert!(
            !is_retryable(&AiError::from_http(status, "x")),
            "HTTP {} 不应重试",
            code
        );
    }
    assert!(!is_retryable(&AiError::Config("no key".into())));
    assert!(!is_retryable(&AiError::ParseJson("bad json".into())));
    assert!(!is_retryable(&AiError::Network(
        "connection refused".into()
    )));
}

#[test]
fn test_backoff_is_exponential_and_capped() {
    let p = RetryPolicy::idempotent();
    assert_eq!(p.backoff(1), Duration::from_millis(400));
    assert_eq!(p.backoff(2), Duration::from_millis(800));
    assert_eq!(p.backoff(3), Duration::from_millis(1600));
    // 极端 attempt 不应溢出，且被上限钳制。
    assert!(p.backoff(64) <= Duration::from_millis(MAX_BACKOFF_MS));
}

#[tokio::test]
async fn test_with_retry_recovers_after_transient_5xx() {
    let calls = Arc::new(AtomicU32::new(0));
    let c = calls.clone();
    let out = with_retry(fast(3), Capability::Text, move || {
        let c = c.clone();
        async move {
            let n = c.fetch_add(1, Ordering::SeqCst) + 1;
            if n < 3 {
                Err(AiError::from_http(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "boom",
                ))
            } else {
                Ok::<_, AiError>("ok")
            }
        }
    })
    .await;

    assert_eq!(out.expect("第 3 次应成功"), "ok");
    assert_eq!(calls.load(Ordering::SeqCst), 3, "应恰好尝试 3 次");
}

#[tokio::test]
async fn test_with_retry_gives_up_after_max_attempts() {
    let calls = Arc::new(AtomicU32::new(0));
    let c = calls.clone();
    let out: Result<(), AiError> = with_retry(fast(3), Capability::Text, move || {
        let c = c.clone();
        async move {
            c.fetch_add(1, Ordering::SeqCst);
            Err(AiError::RateLimited("429".into()))
        }
    })
    .await;

    assert!(matches!(out, Err(AiError::RateLimited(_))));
    assert_eq!(calls.load(Ordering::SeqCst), 3, "429 应重试满 3 次尝试");
}

#[tokio::test]
async fn test_with_retry_does_not_retry_4xx() {
    for code in [400u16, 401, 402] {
        let calls = Arc::new(AtomicU32::new(0));
        let c = calls.clone();
        let status = StatusCode::from_u16(code).expect("合法状态码");
        let out: Result<(), AiError> = with_retry(fast(3), Capability::Text, move || {
            let c = c.clone();
            async move {
                c.fetch_add(1, Ordering::SeqCst);
                Err(AiError::from_http(status, "deterministic"))
            }
        })
        .await;

        assert!(out.is_err());
        assert_eq!(
            calls.load(Ordering::SeqCst),
            1,
            "HTTP {} 应立即失败，不得重试",
            code
        );
    }
}

#[tokio::test]
async fn test_image_policy_never_retries_even_on_429() {
    let calls = Arc::new(AtomicU32::new(0));
    let c = calls.clone();
    let policy = RetryPolicy::for_capability(Capability::Image);
    let out: Result<(), AiError> = with_retry(policy, Capability::Image, move || {
        let c = c.clone();
        async move {
            c.fetch_add(1, Ordering::SeqCst);
            Err(AiError::RateLimited("429".into()))
        }
    })
    .await;

    assert!(out.is_err());
    assert_eq!(
        calls.load(Ordering::SeqCst),
        1,
        "图片通道即便 429 也只能发一次"
    );
}

#[tokio::test]
async fn test_with_retry_first_call_success_has_no_extra_attempt() {
    let calls = Arc::new(AtomicU32::new(0));
    let c = calls.clone();
    let out = with_retry(fast(3), Capability::Vision, move || {
        let c = c.clone();
        async move {
            c.fetch_add(1, Ordering::SeqCst);
            Ok::<_, AiError>(42)
        }
    })
    .await;

    assert_eq!(out.expect("首次即成功"), 42);
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}
