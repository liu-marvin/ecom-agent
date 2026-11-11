//! 工厂：构建 Electron 采集适配器（唯一分派来源，§7.8）。
//!
//! Phase 2 起仅保留 Electron 驱动：工厂不再按浏览器驱动类型分支，直接构建 Electron 适配器。
//! 直接构建 Electron 适配器。这是全仓**唯一**读取 Electron 配置并选择适配器的地方。
use anyhow::Result;
use std::sync::Arc;

use crate::collector_port::overlay_notifier::NullOverlayNotifier;
use crate::collector_port::{OverlayNotifier, OzonCollector, SourceCollector};
use crate::config;
use crate::electron_collector;
use crate::electron_driver::ElectronDriver;
use crate::electron_source_collector;
use crate::pdd_source_collector;

/// 构建 Ozon 采集会话（采集 + 补全 + 浮层 三者一体）。
///
/// 返回：
/// - `Box<dyn OzonCollector>`：Ozon 页面会话（同一 `ElectronCollector` 实现 ProductCollector + PageEnricher + OverlayNotifier 三者）；
/// - `Option<Arc<ElectronDriver>>`：Electron 模式下供 1688 货源复用同一进程；
/// - `Arc<dyn OverlayNotifier>`：浮层通知器（Electron 不支持页面浮层，使用空实现）。
pub async fn build_product_collector(
    url: &str,
    ozon_cookie: &str,
    _a1688_cookie: &str,
    _plugin_path: &str,
    skip_erp_login: bool,
) -> Result<(
    Box<dyn OzonCollector>,
    Option<Arc<ElectronDriver>>,
    Arc<dyn OverlayNotifier>,
)> {
    log::info!(
        "[Collector] ----> build_product_collector for url {} with electron_app_path {}",
        url,
        config::electron_app_path().is_some()
    );
    let app_path = match config::electron_app_path() {
        Some(p) => p,
        None => {
            return Err(anyhow::anyhow!(
                "未配置 Electron 应用路径（config.browser.electron_app_path 为空），无法启动采集"
            ))
        }
    };
    let col =
        electron_collector::open_electron_collector(&app_path, url, ozon_cookie, skip_erp_login)
            .await?;
    // Electron 模式下保留 driver_arc，供后续 1688 货源采集复用同一 Electron 进程。
    let driver = col.driver_arc();
    // Electron 不支持页面浮层，使用空实现（fire-and-forget 安全）。
    let overlay: Arc<dyn OverlayNotifier> = Arc::new(NullOverlayNotifier);
    Ok((Box::new(col), Some(driver), overlay))
}

/// 构建 1688 货源会话。
///
/// 复用传入的 Electron driver（来自 `build_product_collector`）。
pub async fn build_source_collector(
    a1688_cookie: &str,
    electron_driver: Option<Arc<ElectronDriver>>,
) -> Result<Box<dyn SourceCollector>> {
    match electron_driver {
        Some(d) => Ok(Box::new(
            electron_source_collector::ElectronSourceCollector::open(d, a1688_cookie).await?,
        )),
        None => Err(anyhow::anyhow!(
            "未配置 Electron 应用路径（config.browser.electron_app_path 为空），无法启动 1688 货源采集"
        )),
    }
}

/// 构建拼多多货源会话。
///
/// 复用传入的 Electron driver（来自 `build_product_collector`），独立 session 与 1688 隔离。
pub async fn build_pdd_source_collector(
    pdd_cookie: &str,
    electron_driver: Option<Arc<ElectronDriver>>,
) -> Result<Box<dyn SourceCollector>> {
    match electron_driver {
        Some(d) => Ok(Box::new(
            pdd_source_collector::PddSourceCollector::open(d, pdd_cookie).await?,
        )),
        None => Err(anyhow::anyhow!(
            "未配置 Electron 应用路径（config.browser.electron_app_path 为空），无法启动拼多多货源采集"
        )),
    }
}

/// 构建浮层通知器：Electron 不支持页面浮层，统一使用空实现（fire-and-forget 安全）。
pub fn build_overlay_notifier() -> Arc<dyn OverlayNotifier> {
    Arc::new(NullOverlayNotifier)
}
