//! `ai_prompt_log_repository.rs` 中 `mod tests` 的测试代码。
//!
//! 从生产文件抽出，避免实现与测试混排；模块内 `use super::*;` 指向原生产模块，
//! 语义与抽出前一致。

use super::*;

/// 占位符个数、列名个数、参数个数三者必须一致——错位会把 trace_id 写进 cost 列。
#[test]
fn test_insert_sql_column_and_placeholder_count_match() {
    let cols = INSERT_SQL
        .split_once('(')
        .and_then(|(_, rest)| rest.split_once(')'))
        .map(|(cols, _)| cols.split(',').count())
        .unwrap_or(0);
    let placeholders = INSERT_SQL.matches('?').count();
    assert_eq!(cols, 17, "P3 后 ai_prompt_logs 应写入 17 列");
    assert_eq!(placeholders, 17, "占位符数应与列数一致");
}

/// 列顺序必须与 `AiCallLog::to_value()` 的字段顺序一一对应。
#[test]
fn test_insert_columns_match_ai_call_log_field_order() {
    let cols: Vec<&str> = INSERT_SQL
        .split_once('(')
        .and_then(|(_, rest)| rest.split_once(')'))
        .map(|(cols, _)| cols.split(',').collect())
        .unwrap_or_default();
    assert_eq!(
        cols,
        vec![
            "product_id",
            "field",
            "provider",
            "model",
            "request_prompt",
            "response_text",
            "response_image_urls",
            "duration_ms",
            "status",
            "error",
            "prompt_id",
            "capability",
            "prompt_tokens",
            "completion_tokens",
            "estimated_cost",
            "trace_id",
            "created_at",
        ]
    );
}
