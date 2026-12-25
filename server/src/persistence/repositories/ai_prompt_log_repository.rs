//! AI 调用日志 Repository。
//!
//! P3 起本表由 [`crate::ai::capability::logging`] 在 **L2 自动写入**（7 个 AI 入口
//! 零遗漏），列数从 11 扩到 17：新增 `prompt_id` / `capability` /
//! `prompt_tokens` / `completion_tokens` / `estimated_cost` / `trace_id`。
//!
//! 入参 `log` 的字段名与 [`crate::ai::capability::logging::AiCallLog::to_value`]
//! 严格对应；缺字段时逐字段回落默认值，**绝不因为少一个字段就整条丢日志**。
use async_trait::async_trait;
use serde_json::{json, Value};

use crate::persistence::blocking;
use crate::persistence::error::PersistenceError;

/// 插入语句的列清单（顺序即 `params` 顺序，改一处必须改另一处）。
const INSERT_SQL: &str = "INSERT INTO ai_prompt_logs (\
product_id,field,provider,model,request_prompt,response_text,response_image_urls,\
duration_ms,status,error,\
prompt_id,capability,prompt_tokens,completion_tokens,estimated_cost,trace_id,\
created_at) VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)";

#[async_trait]
pub trait AiPromptLogRepository: Send + Sync {
    async fn insert(log: &Value) -> Result<i64, PersistenceError>;
}

pub struct RusqliteAiPromptLogRepository;

#[async_trait]
impl AiPromptLogRepository for RusqliteAiPromptLogRepository {
    async fn insert(log: &Value) -> Result<i64, PersistenceError> {
        let now = chrono::Local::now().to_rfc3339();
        let params = vec![
            log.get("product_id").cloned().unwrap_or(json!(0)),
            log.get("field").cloned().unwrap_or(json!("")),
            log.get("provider").cloned().unwrap_or(json!("")),
            log.get("model").cloned().unwrap_or(json!("")),
            log.get("request_prompt").cloned().unwrap_or(json!("")),
            log.get("response_text").cloned().unwrap_or(json!("")),
            log.get("response_image_urls").cloned().unwrap_or(json!([])),
            log.get("duration_ms").cloned().unwrap_or(json!(0)),
            log.get("status").cloned().unwrap_or(json!("")),
            log.get("error").cloned().unwrap_or(json!("")),
            // —— P3 新增 6 列 ——
            log.get("prompt_id").cloned().unwrap_or(json!("")),
            log.get("capability").cloned().unwrap_or(json!("")),
            log.get("prompt_tokens").cloned().unwrap_or(json!(0)),
            log.get("completion_tokens").cloned().unwrap_or(json!(0)),
            // 浮点默认值必须写 `0.0`：`json!(0)` 是整数，会被 `to_sql_val`
            // 绑定成 INTEGER，与 REAL 列语义不一致。
            log.get("estimated_cost").cloned().unwrap_or(json!(0.0)),
            log.get("trace_id").cloned().unwrap_or(json!("")),
            json!(now),
        ];
        blocking::execute_vals_result(INSERT_SQL.to_string(), params).await
    }
}

#[cfg(test)]
#[path = "tests_ai_prompt_log_repository.rs"]
mod tests_ai_prompt_log_repository;
