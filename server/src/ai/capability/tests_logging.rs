//! `logging.rs` 中 `mod tests` 的测试代码。
//!
//! 从生产文件抽出，避免实现与测试混排；模块内 `use super::*;` 指向原生产模块，
//! 语义与抽出前一致。

use super::*;
use reqwest::StatusCode;

fn recording() -> (LogRegistry, Arc<RecordingLogSink>) {
    let sink = Arc::new(RecordingLogSink::new());
    (LogRegistry::new(sink.clone()), sink)
}

fn chat_body() -> Value {
    json!({
        "choices": [{ "message": { "content": "  优化后的标题  " } }],
        "usage": { "prompt_tokens": 1200, "completion_tokens": 300 }
    })
}

#[test]
fn test_extract_usage_plain_and_wrapped() {
    assert_eq!(extract_usage(&chat_body()), (1200, 300));
    let wrapped =
        json!({ "data": { "usage": { "prompt_tokens": 5, "completion_tokens": 7 } } });
    assert_eq!(
        extract_usage(&wrapped),
        (5, 7),
        "应兼容中转网关的 data 包裹"
    );
    assert_eq!(
        extract_usage(&json!({})),
        (0, 0),
        "缺 usage 时应为 0 而非报错"
    );
}

#[test]
fn test_estimate_cost_known_and_unknown_model() {
    // gpt-4o-mini：1200 in + 300 out = 1.2*0.00015 + 0.3*0.0006 = 0.00036
    let cost = estimate_cost(Capability::Text, "gpt-4o-mini", 1200, 300, 0);
    assert!((cost - 0.000_36).abs() < 1e-9, "实际={}", cost);

    // 前缀匹配顺序：gpt-4o 不能把 gpt-4o-mini 抢走。
    let full = estimate_cost(Capability::Text, "gpt-4o", 1000, 0, 0);
    assert!((full - 0.002_5).abs() < 1e-9, "实际={}", full);

    assert_eq!(
        estimate_cost(Capability::Text, "some-private-model", 9999, 9999, 0),
        0.0,
        "未知模型应记 0 而不是瞎猜"
    );
}

#[test]
fn test_estimate_cost_image_by_count() {
    assert!((estimate_cost(Capability::Image, "dall-e-3", 0, 0, 2) - 0.08).abs() < 1e-9);
    assert_eq!(
        estimate_cost(Capability::Image, "unknown-image", 0, 0, 3),
        0.0
    );
}

#[test]
fn test_digest_payload_strips_base64_images() {
    let long_data_url = format!("data:image/png;base64,{}", "A".repeat(5000));
    let payload = json!({
        "messages": [
            { "role": "system", "content": "你是专家" },
            { "role": "user", "content": [
                { "type": "text", "text": "看图" },
                { "type": "image_url", "image_url": { "url": long_data_url } }
            ]}
        ]
    });
    let digest = digest_payload(&payload);
    assert!(digest.contains("system: 你是专家"));
    assert!(digest.contains("[image_url:"));
    assert!(
        digest.chars().count() < 500,
        "base64 图片不得完整进日志，实际长度={}",
        digest.chars().count()
    );
}

#[test]
fn test_digest_payload_image_generation_prompt() {
    let payload = json!({ "model": "dall-e-3", "prompt": "a red mug", "n": 1 });
    assert_eq!(digest_payload(&payload), "a red mug");
}

#[test]
fn test_truncate_is_char_boundary_safe() {
    let s = "中".repeat(MAX_LOG_TEXT_CHARS + 10);
    let out = truncate(&s);
    assert!(out.ends_with("…[truncated]"));
    assert_eq!(
        out.chars().count(),
        MAX_LOG_TEXT_CHARS + "…[truncated]".chars().count()
    );
}

#[tokio::test]
async fn test_log_ai_call_success_writes_all_p3_fields() {
    let (registry, sink) = recording();
    let result: Result<Value, AiError> = Ok(chat_body());
    log_ai_call(
        &registry,
        Capability::Text,
        Some("ozon.title.optimize.v1"),
        "openai",
        "gpt-4o-mini",
        "trace-abc",
        Instant::now(),
        &result,
    )
    .await;

    let rec = sink.last().expect("应写入一条日志");
    assert_eq!(rec["status"].as_str(), Some(STATUS_SUCCESS));
    assert_eq!(rec["prompt_id"].as_str(), Some("ozon.title.optimize.v1"));
    assert_eq!(rec["capability"].as_str(), Some("text"));
    assert_eq!(rec["trace_id"].as_str(), Some("trace-abc"));
    assert_eq!(rec["prompt_tokens"].as_i64(), Some(1200));
    assert_eq!(rec["completion_tokens"].as_i64(), Some(300));
    assert!(rec["estimated_cost"].as_f64().unwrap_or(0.0) > 0.0);
    assert_eq!(rec["response_text"].as_str(), Some("优化后的标题"));
    assert_eq!(rec["error"].as_str(), Some(""));
}

#[tokio::test]
async fn test_log_ai_call_error_records_code_and_message() {
    let (registry, sink) = recording();
    let result: Result<Value, AiError> = Err(AiError::from_http(
        StatusCode::PAYMENT_REQUIRED,
        "insufficient balance",
    ));
    log_ai_call(
        &registry,
        Capability::Image,
        None,
        "openai",
        "dall-e-3",
        "",
        Instant::now(),
        &result,
    )
    .await;

    let rec = sink.last().expect("失败也必须留痕");
    assert_eq!(rec["status"].as_str(), Some(STATUS_ERROR));
    assert_eq!(rec["capability"].as_str(), Some("image"));
    assert!(rec["error"].as_str().unwrap_or("").contains("402"));
    assert_eq!(rec["prompt_tokens"].as_i64(), Some(0));
    assert!(
        !rec["trace_id"].as_str().unwrap_or("").is_empty(),
        "未显式给 trace_id 时应自动生成"
    );
}

#[tokio::test]
async fn test_call_context_flows_into_log_record() {
    let (registry, sink) = recording();
    let ctx = CallContext::new()
        .with_product_id(4242)
        .with_field("title")
        .with_prompt_id("ozon.review.summary.v1");

    with_call_context(ctx, async {
        let result: Result<Value, AiError> = Ok(chat_body());
        log_ai_call(
            &registry,
            Capability::Text,
            None,
            "deepseek",
            "deepseek-chat",
            "",
            Instant::now(),
            &result,
        )
        .await;
    })
    .await;

    let rec = sink.last().expect("应写入一条日志");
    assert_eq!(rec["product_id"].as_i64(), Some(4242));
    assert_eq!(rec["field"].as_str(), Some("title"));
    assert_eq!(
        rec["prompt_id"].as_str(),
        Some("ozon.review.summary.v1"),
        "prompt_id 应由上下文补齐"
    );
    assert!(!rec["trace_id"].as_str().unwrap_or("").is_empty());
}

#[tokio::test]
async fn test_without_context_still_logs_with_defaults() {
    let (registry, sink) = recording();
    assert!(current_context().is_none(), "未设置上下文时应为 None");

    let result: Result<Value, AiError> = Ok(chat_body());
    log_ai_call(
        &registry,
        Capability::Vision,
        None,
        "openai",
        "gpt-4o",
        "",
        Instant::now(),
        &result,
    )
    .await;

    let rec = sink.last().expect("缺上下文也必须记日志");
    assert_eq!(rec["product_id"].as_i64(), Some(0));
    assert_eq!(
        rec["field"].as_str(),
        Some("vision"),
        "缺 field 时回落通道名"
    );
    assert_eq!(rec["prompt_id"].as_str(), Some(""));
}

#[tokio::test]
async fn test_log_with_request_digest_is_recorded() {
    let (registry, sink) = recording();
    let result: Result<Value, AiError> = Ok(chat_body());
    log_ai_call_with_request(
        &registry,
        Capability::Text,
        None,
        "openai",
        "gpt-4o-mini",
        "t1",
        "system: 你是专家\nuser: 优化标题",
        Instant::now(),
        &result,
    )
    .await;

    let rec = sink.last().expect("应写入一条日志");
    assert!(rec["request_prompt"]
        .as_str()
        .unwrap_or("")
        .contains("优化标题"));
}

#[tokio::test]
async fn test_trace_id_shared_across_calls_in_one_context() {
    let (registry, sink) = recording();
    let ctx = CallContext::new().with_field("attributes");
    let expected = ctx.trace_id.clone();

    with_call_context(ctx, async {
        for _ in 0..3 {
            let result: Result<Value, AiError> = Ok(chat_body());
            log_ai_call(
                &registry,
                Capability::Text,
                None,
                "openai",
                "gpt-4o-mini",
                "",
                Instant::now(),
                &result,
            )
            .await;
        }
    })
    .await;

    let records = sink.records();
    assert_eq!(records.len(), 3);
    for rec in &records {
        assert_eq!(
            rec["trace_id"].as_str(),
            Some(expected.as_str()),
            "同一业务请求内的多次调用应共享 trace_id"
        );
    }
}
