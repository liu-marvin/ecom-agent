//! 工厂：按 `app_config.browser.driver` 分派采集适配器（唯一分派来源，§7.8）。
//!
//! Electron 与 EgoLite 两种驱动共用上层采集业务：工厂根据配置启动对应驱动，
//! 统一输出 `Arc<dyn BrowserDriver>`，1688 / 拼多多货源通道复用同一会话句柄。
use anyhow::Result;
use std::sync::Arc;

use crate::browser_driver::{BrowserDriver, BrowserDriverFactory, BrowserDriverKind};
use crate::collector_port::overlay_notifier::NullOverlayNotifier;
use crate::collector_port::{OverlayNotifier, OzonCollector, SourceCollector};
use crate::config;
use crate::electron_collector;
use crate::electron_source_collector;
use crate::pdd_source_collector;

/// 构建 Ozon 采集会话（采集 + 补全 + 浮层 三者一体）。
///
/// 返回：
/// - `Box<dyn OzonCollector>`：Ozon 页面会话；
/// - `Option<Arc<dyn BrowserDriver>>`：供 1688 / 拼多多货源复用同一会话；
/// - `Arc<dyn OverlayNotifier>`：浮层通知器（当前驱动均不支持页面浮层，空实现）。
pub async fn build_product_collector(
    url: &str,
    ozon_cookie: &str,
    _a1688_cookie: &str,
    _plugin_path: &str,
    skip_erp_login: bool,
) -> Result<(
    Box<dyn OzonCollector>,
    Option<Arc<dyn BrowserDriver>>,
    Arc<dyn OverlayNotifier>,
)> {
    let driver_cfg = config::browser_driver_config();
    let (col, driver) = match driver_cfg.kind {
        BrowserDriverKind::Electron => {
            let app_path = config::electron_app_path().ok_or_else(|| {
                anyhow::anyhow!(
                    "未配置 Electron 应用路径（config.browser.electron_app_path 为空），无法启动采集"
                )
            })?;
            log::info!(
                "[Collector] build_product_collector: driver=electron url={} app_path_set={}",
                url,
                !app_path.is_empty()
            );
            let col = electron_collector::open_electron_collector(
                &app_path,
                url,
                ozon_cookie,
                skip_erp_login,
            )
            .await?;
            let driver = col.driver_arc();
            (col, driver)
        }
        BrowserDriverKind::EgoLite => {
            log::info!(
                "[Collector] build_product_collector: driver=egolite url={} profile={}",
                url,
                driver_cfg.egolite_profile_id
            );
            // EgoLite 免登录：不注入任何 Cookie，直接认领 Profile 既有登录态。
            let driver =
                BrowserDriverFactory::launch(BrowserDriverKind::EgoLite, &driver_cfg).await?;
            let col = electron_collector::open_collector_with_driver(driver.clone(), url).await?;
            (col, driver)
        }
    };
    let overlay: Arc<dyn OverlayNotifier> = Arc::new(NullOverlayNotifier);
    Ok((Box::new(col), Some(driver), overlay))
}

/// 构建 1688 货源会话，复用 `build_product_collector` 返回的驱动句柄。
pub async fn build_source_collector(
    a1688_cookie: &str,
    driver: Option<Arc<dyn BrowserDriver>>,
) -> Result<Box<dyn SourceCollector>> {
    match driver {
        Some(d) => Ok(Box::new(
            electron_source_collector::ElectronSourceCollector::open(d, a1688_cookie).await?,
        )),
        None => Err(anyhow::anyhow!(
            "未初始化浏览器驱动，无法启动 1688 货源采集"
        )),
    }
}

/// 构建拼多多货源会话，复用驱动句柄（独立 session 与 1688 隔离）。
pub async fn build_pdd_source_collector(
    pdd_cookie: &str,
    driver: Option<Arc<dyn BrowserDriver>>,
) -> Result<Box<dyn SourceCollector>> {
    match driver {
        Some(d) => Ok(Box::new(
            pdd_source_collector::PddSourceCollector::open(d, pdd_cookie).await?,
        )),
        None => Err(anyhow::anyhow!(
            "未初始化浏览器驱动，无法启动拼多多货源采集"
        )),
    }
}

/// 构建浮层通知器：当前驱动均不支持页面浮层，统一空实现（fire-and-forget 安全）。
pub fn build_overlay_notifier() -> Arc<dyn OverlayNotifier> {
    Arc::new(NullOverlayNotifier)
}
