//! 任务 Repository：Tier A 异步路径（run 启动 / 插件失败 / 任务结束 / 进度回写 / 停止）。
//!
//! 零开销 unit struct `RusqliteTaskRepository`：因 `db::db()` 为 static 单连接，
//! Repository 无需持有连接句柄，直接经 `persistence::blocking` 委托 `db::*`。
//!
//! 设计依据：docs/refactor_m4_design.md §3.4 / §9.1。
use crate::domain::Task;
use crate::persistence::blocking;
use crate::persistence::error::PersistenceError;
use async_trait::async_trait;
use serde_json::{json, Value};

#[async_trait]
pub trait TaskRepository: Send + Sync {
    async fn create(t: &Task) -> Result<i64, PersistenceError>;
    async fn get(id: i64) -> Result<Option<Task>, PersistenceError>;
    async fn list() -> Result<Vec<Task>, PersistenceError>;
    async fn delete(id: i64) -> Result<(), PersistenceError>;
    /// 记录本次采集是否启用 AI 相关性判定，供服务重启续采时恢复。
    async fn set_ai_enabled(id: i64, enabled: bool) -> Result<(), PersistenceError>;
    /// run 启动 / 插件路径解析失败 / 任务结束 三处状态写。
    /// `started_at` 为 `None` 时表示不更新该列（任务结束场景保留原 started_at）。
    async fn update_status(
        id: i64,
        status: &str,
        progress: f64,
        processed: i64,
        total: i64,
        log: &str,
        error_msg: &str,
        started_at: Option<&str>,
        finished_at: Option<&str>,
    ) -> Result<(), PersistenceError>;
    /// 进度回写（update_task_progress）。
    async fn update_progress(
        id: i64,
        progress: f64,
        processed: i64,
        total: i64,
        log: &str,
    ) -> Result<(), PersistenceError>;
    /// stop_task 置位 stopped。
    async fn mark_stopped(id: i64, at: &str) -> Result<(), PersistenceError>;
    async fn load_checkpoint(id: i64) -> Result<Option<String>, PersistenceError>;
    async fn save_checkpoint(id: i64, state: &str, at: &str) -> Result<(), PersistenceError>;
    async fn clear_checkpoint(id: i64) -> Result<(), PersistenceError>;
}

pub struct RusqliteTaskRepository;

#[async_trait]
impl TaskRepository for RusqliteTaskRepository {
    async fn create(t: &Task) -> Result<i64, PersistenceError> {
        let row = t.to_value();
        let obj = match &row {
            Value::Object(m) => m,
            _ => return Err(PersistenceError::Mapping("task 无法序列化为行".into())),
        };
        let cols: Vec<String> = obj.keys().cloned().collect();
        let placeholders = cols.iter().map(|_| "?").collect::<Vec<_>>().join(",");
        let params: Vec<Value> = obj.values().cloned().collect();
        let sql = format!(
            "INSERT INTO tasks ({}) VALUES ({})",
            cols.join(","),
            placeholders
        );
        blocking::execute_vals_result(sql, params).await
    }

    async fn get(id: i64) -> Result<Option<Task>, PersistenceError> {
        let rows = blocking::query_vals(
            "SELECT * FROM tasks WHERE id=?".to_string(),
            vec![json!(id)],
        )
        .await?;
        Ok(rows.into_iter().next().map(|v| Task::from_value(&v)))
    }

    async fn list() -> Result<Vec<Task>, PersistenceError> {
        let rows = blocking::query_vals("SELECT * FROM tasks ORDER BY id DESC".to_string(), vec![])
            .await?;
        Ok(rows.into_iter().map(|v| Task::from_value(&v)).collect())
    }

    async fn delete(id: i64) -> Result<(), PersistenceError> {
        blocking::execute_vals_result("DELETE FROM tasks WHERE id=?".to_string(), vec![json!(id)])
            .await?;
        Ok(())
    }

    async fn set_ai_enabled(id: i64, enabled: bool) -> Result<(), PersistenceError> {
        blocking::execute_vals_result(
            "UPDATE tasks SET enable_ai=? WHERE id=?".to_string(),
            vec![json!(i32::from(enabled)), json!(id)],
        )
        .await?;
        Ok(())
    }

    async fn update_status(
        id: i64,
        status: &str,
        progress: f64,
        processed: i64,
        total: i64,
        log: &str,
        error_msg: &str,
        started_at: Option<&str>,
        finished_at: Option<&str>,
    ) -> Result<(), PersistenceError> {
        let mut sets = vec![
            "status=?",
            "progress=?",
            "processed=?",
            "total=?",
            "log=?",
            "error_msg=?",
            "finished_at=?",
        ];
        let mut params: Vec<Value> = vec![
            json!(status),
            json!(progress),
            json!(processed),
            json!(total),
            json!(log),
            json!(error_msg),
            match finished_at {
                Some(v) => json!(v),
                None => Value::Null,
            },
        ];
        if let Some(sa) = started_at {
            sets.push("started_at=?");
            params.push(json!(sa));
        }
        let sql = format!("UPDATE tasks SET {} WHERE id=?", sets.join(","));
        params.push(json!(id));
        blocking::execute_vals_result(sql, params).await?;
        Ok(())
    }

    async fn update_progress(
        id: i64,
        progress: f64,
        processed: i64,
        total: i64,
        log: &str,
    ) -> Result<(), PersistenceError> {
        blocking::execute_vals_result(
            "UPDATE tasks SET progress=?, processed=?, total=?, log=? WHERE id=?".to_string(),
            vec![
                json!(progress),
                json!(processed),
                json!(total),
                json!(log),
                json!(id),
            ],
        )
        .await?;
        Ok(())
    }

    async fn mark_stopped(id: i64, at: &str) -> Result<(), PersistenceError> {
        blocking::execute_vals_result(
            "UPDATE tasks SET status='stopped', finished_at=? WHERE id=?".to_string(),
            vec![json!(at), json!(id)],
        )
        .await?;
        Ok(())
    }

    async fn load_checkpoint(id: i64) -> Result<Option<String>, PersistenceError> {
        let row = blocking::get_one_vals(
            "SELECT state_json FROM collection_checkpoints WHERE task_id=?".to_string(),
            vec![json!(id)],
        )
        .await?;
        Ok(row.and_then(|v| {
            v.get("state_json")
                .and_then(|s| s.as_str())
                .map(str::to_string)
        }))
    }

    async fn save_checkpoint(id: i64, state: &str, at: &str) -> Result<(), PersistenceError> {
        blocking::execute_vals_result(
            "INSERT INTO collection_checkpoints(task_id,state_json,updated_at) VALUES(?,?,?) \
             ON CONFLICT(task_id) DO UPDATE SET state_json=excluded.state_json,updated_at=excluded.updated_at".to_string(),
            vec![json!(id), json!(state), json!(at)],
        )
        .await?;
        Ok(())
    }

    async fn clear_checkpoint(id: i64) -> Result<(), PersistenceError> {
        blocking::execute_vals_result(
            "DELETE FROM collection_checkpoints WHERE task_id=?".to_string(),
            vec![json!(id)],
        )
        .await?;
        Ok(())
    }
}
