//! `mod.rs` 中 `mod tests` 的测试代码。
//!
//! 从生产文件抽出，避免实现与测试混排；模块内 `use super::*;` 指向原生产模块，
//! 语义与抽出前一致。

use super::*;
use crate::ai::config::Capability;
use reqwest::StatusCode;
use serde_json::json;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;

fn recording() -> (LogRegistry, Arc<RecordingLogSink>) {
    let sink = Arc::new(RecordingLogSink::new());
    (LogRegistry::new(sink.clone()), sink)
}

fn cfg(capability: Capability) -> ProviderConfig {
    let mut c = ProviderConfig::defaults_for(capability);
    c.provider = "openai".to_string();
    c
}

fn ok_body() -> Value {
    json!({
        "choices": [{ "message": { "content": "done" } }],
        "usage": { "prompt_tokens": 100, "completion_tokens": 20 }
    })
}

#[test]
fn test_policy_for_forces_zero_retry_on_image_endpoint() {
    // 即便传入的是「允许重试」的文本配置，只要端点是图像就必须零重试。
    let text_cfg = cfg(Capability::Text);
    assert!(!policy_for(&text_cfg, Capability::Text).is_disabled());
    assert!(
        policy_for(&text_cfg, Capability::Image).is_disabled(),
        "图像端点零重试不可被配置绕过"
    );

    let mut off = cfg(Capability::Text);
    off.retry = false;
    assert!(
        policy_for(&off, Capability::Text).is_disabled(),
        "retry=false 应关闭重试"
    );
}

/// 契约：3 次尝试（2 次重试）只产生 **1 条** 日志，且记录最终成功态。
#[tokio::test]
async fn test_guarded_call_retries_but_logs_once() {
    let (registry, sink) = recording();
    let mut c = cfg(Capability::Text);
    c.model = "gpt-4o-mini".to_string();

    let calls = Arc::new(AtomicU32::new(0));
    let calls_c = calls.clone();
    let out = guarded_json_call_with_registry(
        &registry,
        &c,
        Capability::Text,
        "system: 你是专家\nuser: 优化标题",
        move || {
            let calls = calls_c.clone();
            async move {
                let n = calls.fetch_add(1, Ordering::SeqCst) + 1;
                if n < 3 {
                    Err(AiError::from_http(StatusCode::SERVICE_UNAVAILABLE, "busy"))
                } else {
                    Ok(ok_body())
                }
            }
        },
    )
    .await;

    assert!(out.is_ok(), "第 3 次尝试应成功");
    assert_eq!(calls.load(Ordering::SeqCst), 3, "5xx 应触发 2 次重试");
    assert_eq!(
        sink.len(),
        1,
        "一次逻辑调用只应写一条日志，而不是每次尝试一条"
    );

    let rec = sink.last().expect("应有日志");
    assert_eq!(rec["status"].as_str(), Some(logging::STATUS_SUCCESS));
    assert_eq!(rec["capability"].as_str(), Some("text"));
    assert_eq!(rec["model"].as_str(), Some("gpt-4o-mini"));
    assert_eq!(rec["prompt_tokens"].as_i64(), Some(100));
    assert!(rec["request_prompt"]
        .as_str()
        .unwrap_or("")
        .contains("优化标题"));
}

/// 契约：图像通道即便遇到可重试错误也只调一次，且失败照样留痕。
#[tokio::test]
async fn test_guarded_call_image_zero_retry_and_still_logs() {
    let (registry, sink) = recording();
    let mut c = cfg(Capability::Image);
    c.model = "dall-e-3".to_string();

    let calls = Arc::new(AtomicU32::new(0));
    let calls_c = calls.clone();
    let out = guarded_json_call_with_registry(
        &registry,
        &c,
        Capability::Image,
        "a red mug",
        move || {
            let calls = calls_c.clone();
            async move {
                calls.fetch_add(1, Ordering::SeqCst);
                Err(AiError::RateLimited("slow down".to_string()))
            }
        },
    )
    .await;

    assert!(out.is_err());
    assert_eq!(
        calls.load(Ordering::SeqCst),
        1,
        "图像通道不得重试（防重复计费）"
    );
    assert_eq!(sink.len(), 1, "失败也必须留痕");
    let rec = sink.last().expect("应有日志");
    assert_eq!(rec["status"].as_str(), Some(logging::STATUS_ERROR));
    assert_eq!(rec["capability"].as_str(), Some("image"));
}

/// 契约：L3 设置的业务上下文能穿过 L2 落到日志行上。
#[tokio::test]
async fn test_guarded_call_carries_business_context() {
    let (registry, sink) = recording();
    let c = cfg(Capability::Text);
    let ctx = CallContext::new()
        .with_product_id(88)
        .with_field("title")
        .with_prompt_id("ozon.title.optimize.v1");
    let trace = ctx.trace_id.clone();

    with_call_context(ctx, async {
        let _ = guarded_json_call_with_registry(
            &registry,
            &c,
            Capability::Text,
            "digest",
            || async { Ok(ok_body()) },
        )
        .await;
    })
    .await;

    let rec = sink.last().expect("应有日志");
    assert_eq!(rec["product_id"].as_i64(), Some(88));
    assert_eq!(rec["field"].as_str(), Some("title"));
    assert_eq!(rec["prompt_id"].as_str(), Some("ozon.title.optimize.v1"));
    assert_eq!(rec["trace_id"].as_str(), Some(trace.as_str()));
}

/// 契约：4xx 立即失败，不浪费额度做无谓重试。
#[tokio::test]
async fn test_guarded_call_does_not_retry_auth_failure() {
    let (registry, sink) = recording();
    let c = cfg(Capability::Text);

    let calls = Arc::new(AtomicU32::new(0));
    let calls_c = calls.clone();
    let out = guarded_json_call_with_registry(&registry, &c, Capability::Text, "", move || {
        let calls = calls_c.clone();
        async move {
            calls.fetch_add(1, Ordering::SeqCst);
            Err(AiError::from_http(StatusCode::UNAUTHORIZED, "bad key"))
        }
    })
    .await;

    assert!(out.is_err());
    assert_eq!(
        calls.load(Ordering::SeqCst),
        1,
        "401 是确定性失败，不该重试"
    );
    assert_eq!(sink.len(), 1);
    assert!(sink
        .last()
        .and_then(|r| r["error"].as_str().map(|s| s.contains("401")))
        .unwrap_or(false));
}
