//! `ElectronDriver` 对 `BrowserDriver` trait 的零行为变更适配。

use super::{BrowserDriver, BrowserDriverKind, DriverHealthStatus};
use crate::electron_driver::ElectronDriver;
use anyhow::Result;
use async_trait::async_trait;
use serde_json::Value;

#[async_trait]
impl BrowserDriver for ElectronDriver {
    fn kind(&self) -> BrowserDriverKind {
        BrowserDriverKind::Electron
    }

    async fn open(&self, url: &str, cookie: &str) -> Result<Value> {
        ElectronDriver::open(self, url, cookie).await
    }

    async fn evaluate(&self, script: &str) -> Result<Value> {
        ElectronDriver::evaluate(self, script).await
    }

    async fn collect_once(&self) -> Result<Value> {
        ElectronDriver::collect_once(self).await
    }

    async fn scroll_once(&self) -> Result<Value> {
        ElectronDriver::scroll_once(self).await
    }

    async fn scroll_wheel(&self, delta_y: f64) -> Result<Value> {
        ElectronDriver::scroll_wheel(self, delta_y).await
    }

    async fn enrich_maozi_panel(&self) -> Result<Value> {
        ElectronDriver::enrich_maozi_panel(self).await
    }

    async fn get_cookies(&self) -> Result<Value> {
        ElectronDriver::get_cookies(self).await
    }

    async fn close_window(&self) -> Result<Value> {
        ElectronDriver::close_window(self).await
    }

    async fn maozi_login(&self, phone: &str, password: &str, max_wait: u64) -> Result<Value> {
        ElectronDriver::maozi_login(self, phone, password, max_wait).await
    }

    async fn source_open(&self, cookie: &str) -> Result<Value> {
        ElectronDriver::source_open(self, cookie).await
    }

    async fn source_navigate(&self, url: &str) -> Result<Value> {
        ElectronDriver::source_navigate(self, url).await
    }

    async fn source_evaluate(&self, script: &str) -> Result<Value> {
        ElectronDriver::source_evaluate(self, script).await
    }

    async fn source_extract_detail(&self) -> Result<Value> {
        ElectronDriver::source_extract_detail(self).await
    }

    async fn source_close(&self) -> Result<Value> {
        ElectronDriver::source_close(self).await
    }

    async fn pdd_source_open(&self, cookie: &str) -> Result<Value> {
        ElectronDriver::pdd_source_open(self, cookie).await
    }

    async fn pdd_source_navigate(&self, url: &str) -> Result<Value> {
        ElectronDriver::pdd_source_navigate(self, url).await
    }

    async fn pdd_source_navigate_force(&self, url: &str) -> Result<Value> {
        ElectronDriver::pdd_source_navigate_force(self, url).await
    }

    async fn pdd_source_evaluate(&self, script: &str) -> Result<Value> {
        ElectronDriver::pdd_source_evaluate(self, script).await
    }

    async fn pdd_source_extract_detail(&self) -> Result<Value> {
        ElectronDriver::pdd_source_extract_detail(self).await
    }

    async fn pdd_source_image_search(&self, image_url: &str) -> Result<Value> {
        ElectronDriver::pdd_source_image_search(self, image_url).await
    }

    async fn pdd_check_login(&self) -> Result<Value> {
        ElectronDriver::pdd_check_login(self).await
    }

    async fn pdd_source_close(&self) -> Result<Value> {
        ElectronDriver::pdd_source_close(self).await
    }

    async fn pdd_source_reset(&self) -> Result<Value> {
        ElectronDriver::pdd_source_reset(self).await
    }

    async fn restart_session(&self) -> Result<()> {
        // Electron 驱动保持现有行为，不主动重启整个子进程会话
        Ok(())
    }

    async fn ping(&self) -> Result<Value> {
        ElectronDriver::ping(self).await
    }

    async fn health_check(&self) -> Result<DriverHealthStatus> {
        let ok = ElectronDriver::ping(self).await.is_ok();
        Ok(DriverHealthStatus {
            kind: BrowserDriverKind::Electron,
            available: ok,
            version: None,
            detail: if ok {
                Some("electron stdio rpc alive".to_string())
            } else {
                Some("electron ping failed".to_string())
            },
        })
    }

    async fn kill(&self) -> Result<()> {
        ElectronDriver::kill(self).await
    }

    async fn close(&self) -> Result<()> {
        ElectronDriver::close(self).await
    }

    async fn hand_off(&self, _reason: &str) -> Result<()> {
        // Electron 模式不走 EgoLite 人机交接协议
        Ok(())
    }

    async fn wait_for_control(&self, _timeout_secs: u64) -> Result<()> {
        // Electron 模式不走 EgoLite 人机交接协议
        Ok(())
    }
}
