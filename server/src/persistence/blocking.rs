//! `spawn_blocking` 封装（Tier A 异步底层）。
//!
//! 与 `db::*` 等价，但运行在 tokio 阻塞线程池，隔离评审 D2 的阻塞 I/O：
//! tokio worker 线程在 `.await` 期间不被 SQLite 锁占用。
//!
//! 调用约束：闭包捕获的 `sql: String` 与 `params: Vec<Value>` 均为 `Send + 'static`，
//! 满足 `spawn_blocking` 要求；返回值 `Vec<Value>`/`i64`/`Option<Value>`/`Result<_,String>` 亦 `Send`。
//!
//! 注意：`db::query_vals`/`db::execute_vals` 内部用 `.expect()` 会 panic；panic 在
//! `spawn_blocking` 闭包内会转为 `JoinError`，故此处统一收口为 `Err`（比原「直接 panic
//! 炸 tokio 任务」更安全）。`db::execute_vals_result` 返回 `Result`，包裹为 `PersistenceError::Db`。
//!
//! 设计依据：docs/refactor_m4_design.md §3.3。
use crate::db;
use crate::persistence::error::PersistenceError;
use serde_json::Value;

/// 与 `db::query_vals` 等价，但运行在阻塞线程池。
pub async fn query_vals(sql: String, params: Vec<Value>) -> Result<Vec<Value>, PersistenceError> {
    tokio::task::spawn_blocking(move || Ok::<_, PersistenceError>(db::query_vals(&sql, params)))
        .await
        .map_err(PersistenceError::from)?
}

/// 与 `db::execute_vals` 等价（内部 `.expect()` 的 panic 收口为 Join 错误）。
pub async fn execute_vals(sql: String, params: Vec<Value>) -> Result<i64, PersistenceError> {
    tokio::task::spawn_blocking(move || Ok::<_, PersistenceError>(db::execute_vals(&sql, params)))
        .await
        .map_err(PersistenceError::from)?
}

/// 与 `db::get_one_vals` 等价，但运行在阻塞线程池。
pub async fn get_one_vals(
    sql: String,
    params: Vec<Value>,
) -> Result<Option<Value>, PersistenceError> {
    tokio::task::spawn_blocking(move || Ok::<_, PersistenceError>(db::get_one_vals(&sql, params)))
        .await
        .map_err(PersistenceError::from)?
}

/// 与 `db::execute_vals_result` 等价（返回 `Result`，关键写入路径防崩溃）。
pub async fn execute_vals_result(sql: String, params: Vec<Value>) -> Result<i64, PersistenceError> {
    tokio::task::spawn_blocking(move || {
        db::execute_vals_result(&sql, params).map_err(PersistenceError::Db)
    })
    .await
    .map_err(PersistenceError::from)?
}
