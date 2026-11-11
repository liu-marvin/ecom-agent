//! 数据访问层（M4）：隔离阻塞 I/O（修复评审 D2），提供 Repository 抽象。
//!
//! - `error`：统一错误类型 `PersistenceError`；
//! - `blocking`：用 `tokio::task::spawn_blocking` 包裹 `db::*` 同步调用，
//!   将同步 SQLite 阻塞 I/O 移出 tokio worker 线程（方案 A，不换驱动）；
//! - `repositories` + `repositories/*`：类型化 Repository（Tier A 异步路径）。
//!
//! 设计依据：docs/refactor_m4_design.md §1.1 / §3.2 / §3.3 / §3.4。
pub mod blocking;
pub mod error;
pub mod repositories;
