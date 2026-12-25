//! Electron 适配器：类型别名 + 默认关标注 + open 转发薄层。
//!
//! Electron 为 opt-in（默认关闭，§8.1 选 A）；端口 impl 在 `electron_collector.rs`
//! 内对 `ElectronCollector` 实现。本文件仅提供别名与工厂入口转发。
use anyhow::Result;

use crate::electron_collector;

/// Electron 采集器（默认关闭，opt-in）。
pub use crate::electron_collector::ElectronCollector;

/// 打开 Electron 采集会话（转发既有工厂 `electron_collector::open_electron_collector`）。
pub async fn open_electron_collector_adapter(
    app_path: &str,
    url: &str,
    session_cookie: &str,
    skip_erp_login: bool,
) -> Result<ElectronCollector> {
    electron_collector::open_electron_collector(app_path, url, session_cookie, skip_erp_login).await
}
