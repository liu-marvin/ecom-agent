//! `enrichment_repository.rs` 中 `mod tests` 的测试代码。
//!
//! 从生产文件抽出，避免实现与测试混排；模块内 `use super::*;` 指向原生产模块，
//! 语义与抽出前一致。

use super::EnrichmentRepository;
use serde_json::{json, Value};

/// 输入已是 Value::Array：原样返回（to_json 已解析的情形）。
#[test]
fn test_as_array_from_value_array() {
    let v = Value::Array(vec![json!("a"), json!("b")]);
    assert_eq!(
        EnrichmentRepository::as_array(&v),
        vec![json!("a"), json!("b")]
    );
}

/// 输入是 JSON 文本字符串：解析后与 Value::Array 等价（to_json 未解析的退化情形）。
#[test]
fn test_as_array_from_json_string() {
    let v = Value::String("[\"a\",\"b\"]".to_string());
    assert_eq!(
        EnrichmentRepository::as_array(&v),
        vec![json!("a"), json!("b")]
    );
}

/// 跨文件约定：取 JSON 文本字段时，Array 与 String 两种形态应得到相同结果（防回归）。
#[test]
fn test_as_array_compat_array_and_string() {
    let from_array =
        EnrichmentRepository::as_array(&Value::Array(vec![json!("x"), json!("y")]));
    let from_string =
        EnrichmentRepository::as_array(&Value::String("[\"x\",\"y\"]".to_string()));
    assert_eq!(
        from_array, from_string,
        "to_json 数组/字符串 兼容：两种输入应等价"
    );
}

/// Null / 其他类型：返回空数组。
#[test]
fn test_as_array_null_is_empty() {
    assert_eq!(
        EnrichmentRepository::as_array(&Value::Null),
        Vec::<Value>::new()
    );
}

/// 非法 JSON 文本：解析失败应安全返回空数组，而非 panic。
#[test]
fn test_as_array_invalid_string_is_empty() {
    let v = Value::String("not-json".to_string());
    assert_eq!(EnrichmentRepository::as_array(&v), Vec::<Value>::new());
}

/// 回归：完成态不得把采集来源标记写进 `last_error`。
/// 历史 bug：`finish_job` 把 `detail=dom,reviews=api-page` 当错误落库，
/// 前端只要 `last_error` 非空就渲染红框「错误：detail=dom,reviews=api-page」。
#[test]
fn test_completed_state_drops_source_marker() {
    assert_eq!(
        EnrichmentRepository::terminal_last_error("completed", "detail=dom,reviews=api-page"),
        "",
        "完成态的 last_error 必须为空，来源标记只进日志"
    );
    assert_eq!(
        EnrichmentRepository::terminal_last_error("completed", "api_only"),
        "",
        "API-only 完成态同样不得携带 api_only 标记"
    );
}

/// failed / stopped / running 的错误文本必须原样保留，避免误伤重试与告警。
#[test]
fn test_non_completed_state_keeps_error() {
    assert_eq!(
        EnrichmentRepository::terminal_last_error("failed", "retries exhausted: network"),
        "retries exhausted: network"
    );
    assert_eq!(
        EnrichmentRepository::terminal_last_error("stopped", "cancelled"),
        "cancelled"
    );
    assert_eq!(EnrichmentRepository::terminal_last_error("running", ""), "");
}
