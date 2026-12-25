//! 端口：`ProductCollector`（Ozon 商品采集）。
//!
//! 单一职责：提取当前 DOM 已渲染商品、滚动加载、风控拦截检测、关闭会话。
//! 与 `PageEnricher` / `OverlayNotifier` 解耦——三者虽常由同一 Ozon 页面会话承载，
//! 但各自独立可测、可 mock（SRP 在 trait 定义层落地，§0.3 / §7）。
use anyhow::Result;
use async_trait::async_trait;
use serde_json::Value;

use crate::collector_port::types::{RawOzonItem, ScrollResult};

/// Ozon 商品采集端口：采集 / 滚动 / 拦截检测 / 关闭。
///
/// 等价于原 `CollectorTrait` 的采集职责子集（collect_once / scroll_once /
/// scroll_once_wheel / is_intercept_page / close）。
#[async_trait]
pub trait ProductCollector: Send + Sync {
    /// 阶段1：提取「当前 DOM」已渲染的商品卡片（不滚动）。
    async fn collect_once(&self) -> Result<Vec<RawOzonItem>>;

    /// 阶段1-滚动：在真实滚动容器上平滑下滚一屏，返回滚动结果。
    async fn scroll_once(&self) -> Result<ScrollResult>;

    /// 阶段1-滚动（兜底）：连续无新增时改用 CDP 鼠标滚轮触发虚拟滚动。
    async fn scroll_once_wheel(&self, delta_y: f64) -> Result<ScrollResult>;

    /// 风控拦截页检测（登录 / 验证码）。内部被 `collect_once` 调用。
    async fn is_intercept_page(&self) -> bool;

    /// 在已打开的 Ozon 页面执行任意探针 JS（如详情/评论抽取），返回解析后的 JSON 值。
    ///
    /// 默认实现返回「未实现」错误；仅 Electron 适配器在 `ElectronCollector` 中覆写为真实实现
    /// （通过 `ElectronDriver::evaluate` → Electron 主窗口 `executeJavaScript`）。
    async fn run_probe(&self, _js: &str) -> Result<Value> {
        Err(anyhow::anyhow!("run_probe 未在该采集适配器上实现"))
    }

    /// 在同一会话内导航到新 URL（复用窗口/登录态，不重建子进程）。
    async fn navigate(&self, _url: &str, _cookie: &str) -> Result<()> {
        Err(anyhow::anyhow!("navigate 未在该采集适配器上实现"))
    }

    /// 游标驱动发现层：按 Ozon 列表 JSON 路径取一页商品与下一页游标。
    /// 默认未实现；仅支持同源 `fetch` 的适配器覆写（Ozon 游标模式）。
    async fn collect_api_page(&self, _path: &str) -> Result<(Vec<RawOzonItem>, Option<String>)> {
        Err(anyhow::anyhow!("collect_api_page 未在该采集适配器上实现"))
    }

    /// 重启异常会话并恢复当前采集页面；不支持的适配器显式返回错误。
    async fn restart(&self) -> Result<()> {
        Err(anyhow::anyhow!("restart 未在该采集适配器上实现"))
    }

    /// 关闭采集会话，释放资源。
    async fn close(&mut self);
}
