//! 统一浏览器驱动抽象层与工厂分派。
//!
//! 本模块定义 `BrowserDriver` trait（镜像现有 `ElectronDriver` 的采集语义方法面 + 会话/人机交接扩展）、
//! `BrowserDriverKind` 枚举、`BrowserDriverConfig` 配置结构体以及 `BrowserDriverFactory` 工厂。

use anyhow::Result;
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::sync::Arc;

pub mod ego_lite;
pub mod electron_impl;

#[cfg(test)]
#[path = "tests_browser_driver.rs"]
mod tests_browser_driver;

/// 浏览器驱动引擎类型
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum BrowserDriverKind {
    #[default]
    Electron,
    #[serde(rename = "egolite")]
    EgoLite,
}

impl BrowserDriverKind {
    /// 从字符串解析驱动类型（不区分大小写）
    pub fn from_str_lossy(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "electron" => Some(Self::Electron),
            "egolite" | "ego_lite" | "ego-lite" => Some(Self::EgoLite),
            _ => None,
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Electron => "electron",
            Self::EgoLite => "egolite",
        }
    }
}

impl std::fmt::Display for BrowserDriverKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// 浏览器驱动启动配置
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BrowserDriverConfig {
    pub kind: BrowserDriverKind,
    /// Electron 应用路径（Electron 模式使用）
    pub electron_app_path: String,
    /// 是否以 stdio 模式启动 Electron
    pub stdio_mode: bool,
    /// EgoLite Profile ID（EgoLite 模式使用）
    pub egolite_profile_id: String,
    /// EgoLite TaskSpace 名称
    pub egolite_space_name: String,
    /// EgoLite 单次命令超时（毫秒）
    pub egolite_timeout_ms: u64,
    /// EgoLite 是否保留页面
    pub egolite_keep_pages: bool,
    /// EgoLite 人机交接等待超时（秒）
    pub egolite_handoff_wait_secs: u64,
}

impl Default for BrowserDriverConfig {
    fn default() -> Self {
        Self {
            kind: BrowserDriverKind::Electron,
            electron_app_path: String::new(),
            stdio_mode: true,
            egolite_profile_id: String::new(),
            egolite_space_name: "ai-product-tool-collect".to_string(),
            egolite_timeout_ms: 30_000,
            egolite_keep_pages: true,
            egolite_handoff_wait_secs: 300,
        }
    }
}

/// 驱动健康检查结果
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DriverHealthStatus {
    pub kind: BrowserDriverKind,
    pub available: bool,
    pub version: Option<String>,
    pub detail: Option<String>,
}

/// 统一浏览器驱动 Trait。
///
/// 方法面严格镜像现有 `ElectronDriver` 的公开采集语义方法，
/// 并补充 `restart_session` / `health_check` / `hand_off` / `wait_for_control`。
/// 禁止在此添加 `click` / `type` / `screenshot` 等通用 UI 原语。
#[async_trait]
pub trait BrowserDriver: Send + Sync {
    /// 返回当前驱动类型
    fn kind(&self) -> BrowserDriverKind;

    // -------------------------------------------------------------------------
    // Ozon / 毛子面板
    // -------------------------------------------------------------------------

    async fn open(&self, url: &str, cookie: &str) -> Result<Value>;
    async fn evaluate(&self, script: &str) -> Result<Value>;
    async fn collect_once(&self) -> Result<Value>;
    async fn scroll_once(&self) -> Result<Value>;
    /// 通过原生鼠标滚轮输入下滚（区别于 `scroll_once` 的 JS 直接设置 scrollTop）。
    async fn scroll_wheel(&self, delta_y: f64) -> Result<Value>;
    async fn enrich_maozi_panel(&self) -> Result<Value>;
    /// 游标驱动发现层：按 Ozon 列表 JSON 路径取一页商品与下一页游标（仅 EgoLite 实现）。
    async fn collect_api(&self, _path: &str) -> Result<Value> {
        Err(anyhow::anyhow!("当前浏览器驱动不支持游标接口采集"))
    }
    /// 打开商品详情页以触发毛子插件面板渲染（仅 EgoLite 实现）。
    async fn open_pdp(&self, _url: &str) -> Result<Value> {
        Err(anyhow::anyhow!("当前浏览器驱动不支持 PDP 面板补全"))
    }
    /// 读取当前 PDP 上毛子插件渲染的面板字段（仅 EgoLite 实现）。
    async fn fetch_pdp_panel(&self) -> Result<Value> {
        Err(anyhow::anyhow!("当前浏览器驱动不支持 PDP 面板补全"))
    }
    /// 按并发槽位打开指定 PDP 并直接返回毛子面板 JSON（仅 EgoLite 实现）。
    /// 各槽位绑定独立 `pdp_N` Page，可安全并发调用。
    async fn pdp_panel(&self, _slot: usize, _url: &str) -> Result<Value> {
        Err(anyhow::anyhow!("当前浏览器驱动不支持 PDP 面板并发补全"))
    }
    async fn pdp_panel_batch(&self, _items: &[(usize, String)]) -> Result<Value> {
        Err(anyhow::anyhow!("当前浏览器驱动不支持 PDP 面板批量补全"))
    }
    async fn get_cookies(&self) -> Result<Value>;
    async fn close_window(&self) -> Result<Value>;
    async fn maozi_login(&self, phone: &str, password: &str, max_wait: u64) -> Result<Value>;

    // -------------------------------------------------------------------------
    // 1688 货源采集
    // -------------------------------------------------------------------------

    async fn source_open(&self, cookie: &str) -> Result<Value>;
    async fn source_navigate(&self, url: &str) -> Result<Value>;
    async fn source_evaluate(&self, script: &str) -> Result<Value>;
    async fn source_extract_detail(&self) -> Result<Value>;
    async fn source_close(&self) -> Result<Value>;

    // -------------------------------------------------------------------------
    // 拼多多货源采集
    // -------------------------------------------------------------------------

    async fn pdd_source_open(&self, cookie: &str) -> Result<Value>;
    async fn pdd_source_navigate(&self, url: &str) -> Result<Value>;
    async fn pdd_source_navigate_force(&self, url: &str) -> Result<Value>;
    async fn pdd_source_evaluate(&self, script: &str) -> Result<Value>;
    async fn pdd_source_extract_detail(&self) -> Result<Value>;
    async fn pdd_source_image_search(&self, image_url: &str) -> Result<Value>;
    async fn pdd_check_login(&self) -> Result<Value>;
    async fn pdd_source_close(&self) -> Result<Value>;
    async fn pdd_source_reset(&self) -> Result<Value>;

    // -------------------------------------------------------------------------
    // 会话与生命周期
    // -------------------------------------------------------------------------

    async fn restart_session(&self) -> Result<()>;
    async fn ping(&self) -> Result<Value>;
    async fn health_check(&self) -> Result<DriverHealthStatus>;
    async fn kill(&self) -> Result<()>;
    async fn close(&self) -> Result<()>;

    // -------------------------------------------------------------------------
    // 人机交接（EgoLite 真实实现；Electron 空实现）
    // -------------------------------------------------------------------------

    async fn hand_off(&self, reason: &str) -> Result<()>;
    async fn wait_for_control(&self, timeout_secs: u64) -> Result<()>;
}

/// 浏览器驱动工厂
pub struct BrowserDriverFactory;

impl BrowserDriverFactory {
    /// 根据驱动类型与配置启动对应的浏览器驱动实例
    pub async fn launch(
        kind: BrowserDriverKind,
        config: &BrowserDriverConfig,
    ) -> Result<Arc<dyn BrowserDriver>> {
        match kind {
            BrowserDriverKind::Electron => {
                let driver = crate::electron_driver::ElectronDriver::launch(
                    &config.electron_app_path,
                    config.stdio_mode,
                )
                .await?;
                Ok(Arc::new(driver))
            }
            BrowserDriverKind::EgoLite => {
                let driver = crate::browser_driver::ego_lite::EgoLiteDriver::launch(config).await?;
                Ok(Arc::new(driver))
            }
        }
    }
}
