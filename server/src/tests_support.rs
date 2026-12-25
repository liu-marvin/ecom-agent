//! 测试基础设施：跨测试模块共享的 DB 串行锁与隔离库准备。
//!
//! 原先挂在 `config.rs` 的 `#[cfg(test)]` 下，但使用方是
//! `tests_config` / `tests_config_service` / `tests_category_mapping_service`，
//! 与 config 的职责无关，故单独成模块，避免生产文件里混入测试代码。

/// 跨测试模块共享的锁：串行化对 DB（及 `DATA_DIR` 环境变量）的访问，
/// 避免 DB 驱动测试并发重置数据库导致互相踩踏。
pub(crate) static CONFIG_DB_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// 准备一个独立的临时数据库：把 `DATA_DIR` 指向临时目录并重置 DB，保证测试隔离。
/// 调用方应先持有 `CONFIG_DB_LOCK`。返回临时目录路径（便于排查）。
pub(crate) fn setup_test_db() -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("ai_tool_cfg_test_{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    std::env::set_var("DATA_DIR", &dir);
    crate::db::reset_for_test();
    dir
}
