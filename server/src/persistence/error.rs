//! 数据访问层统一错误类型。
//!
//! 设计依据：docs/refactor_m4_design.md §3.2。
use std::fmt;

/// 持久化层错误。所有 Repository 方法统一返回 `Result<T, PersistenceError>`，
/// 服务层按现有契约转 `Value`（不改变 `main.rs`/`lib.rs` 的 `Value` 返回形态）。
#[derive(Debug)]
pub enum PersistenceError {
    /// 来自 `db::execute_vals_result` 的 String 错误。
    Db(String),
    /// `spawn_blocking` 任务 JoinError（含内层 panic）。
    Join(String),
    /// 期望单行却无结果。
    NotFound,
    /// `Value` ↔ 领域实体映射失败。
    Mapping(String),
    /// 其他错误。
    Other(String),
}

impl fmt::Display for PersistenceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PersistenceError::Db(s) => write!(f, "数据库错误: {}", s),
            PersistenceError::Join(s) => write!(f, "阻塞任务错误: {}", s),
            PersistenceError::NotFound => write!(f, "记录不存在"),
            PersistenceError::Mapping(s) => write!(f, "映射错误: {}", s),
            PersistenceError::Other(s) => write!(f, "其他错误: {}", s),
        }
    }
}

impl std::error::Error for PersistenceError {}

impl From<tokio::task::JoinError> for PersistenceError {
    fn from(e: tokio::task::JoinError) -> Self {
        PersistenceError::Join(e.to_string())
    }
}

impl From<String> for PersistenceError {
    fn from(s: String) -> Self {
        PersistenceError::Other(s)
    }
}
