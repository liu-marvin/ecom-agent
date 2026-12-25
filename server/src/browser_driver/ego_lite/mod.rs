//! EgoLite 浏览器驱动（基于 `ego-browser nodejs --session`）。

pub mod handoff;
pub mod health;
pub mod session_exec;

use super::{BrowserDriver, BrowserDriverConfig, BrowserDriverKind, DriverHealthStatus};
use anyhow::{anyhow, Result};
use async_trait::async_trait;
use serde_json::{json, Value};
use session_exec::{build_default_executor, empty_args, SessionExecutor};
use std::sync::Arc;

/// EgoLite 浏览器驱动结构体
pub struct EgoLiteDriver {
    config: BrowserDriverConfig,
    session: Arc<SessionExecutor>,
}

impl EgoLiteDriver {
    /// 启动 EgoLiteDriver：校验健康状态并初始化 `--session` 会话执行器
    pub async fn launch(config: &BrowserDriverConfig) -> Result<Self> {
        let h = health::check_egolite_health().await;
        if !h.available {
            let err = h.error.unwrap_or_else(|| "未知错误".to_string());
            // 仅当 CLI 根本不存在时才阻断启动。版本解析等诊断类失败不代表会话不可用
            // （不同版本 CLI 的版本输出位置/格式各异），真正能否采集由后续
            // `nodejs --session` 实际调用判定，避免健康诊断误杀整个采集任务。
            if err.contains("未找到") {
                return Err(anyhow!("EgoLite 不可用: {err}"));
            }
            log::warn!("[EgoLite] 健康检查未通过（{err}），仍尝试启动会话");
        }
        let session = Arc::new(build_default_executor(
            &config.egolite_space_name,
            &config.egolite_profile_id,
            config.egolite_timeout_ms,
        ));
        Ok(Self {
            config: config.clone(),
            session,
        })
    }

    pub fn with_executor(config: BrowserDriverConfig, session: Arc<SessionExecutor>) -> Self {
        Self { config, session }
    }

    pub fn config(&self) -> &BrowserDriverConfig {
        &self.config
    }
}

#[async_trait]
impl BrowserDriver for EgoLiteDriver {
    fn kind(&self) -> BrowserDriverKind {
        BrowserDriverKind::EgoLite
    }

    async fn open(&self, url: &str, _cookie: &str) -> Result<Value> {
        // 免登录：直接复用 Profile 登录态，不注入 cookie
        self.session.exec("open", json!({ "url": url })).await
    }

    async fn evaluate(&self, script: &str) -> Result<Value> {
        self.session
            .exec("evaluate", json!({ "script": script }))
            .await
    }

    async fn collect_once(&self) -> Result<Value> {
        // 桥接器直接 page.evaluate(stage1_collect.js) 返回裸数组；
        // Rust 调用方按 Electron 契约读 result.get("items")，故在此包装成 {items, count}。
        let raw = self.session.exec("collect_once", empty_args()).await?;
        let items = if raw.is_array() {
            raw
        } else if let Some(arr) = raw.get("items") {
            arr.clone()
        } else {
            json!([])
        };
        let count = items.as_array().map(|a| a.len()).unwrap_or(0);
        if count == 0 {
            log::warn!("[EgoLite] collect_once 返回 0 条商品（页面未就绪或无商品卡片）");
        }
        Ok(json!({ "items": items, "count": count }))
    }

    async fn scroll_once(&self) -> Result<Value> {
        // stage1_scroll.js 返回 {scrolled, bottom, distance}，与 Electron/Rust 解析一致。
        self.session.exec("scroll_once", empty_args()).await
    }

    async fn scroll_wheel(&self, delta_y: f64) -> Result<Value> {
        // 桥接器通过 page.cdp("Input.dispatchMouseEvent", mouseWheel) 发原生滚轮，
        // 返回与 stage1_scroll.js 同构的滚动结果供 Rust 解析。
        self.session
            .exec("scroll_wheel", json!({ "deltaY": delta_y }))
            .await
    }

    async fn enrich_maozi_panel(&self) -> Result<Value> {
        // 桥接器返回裸探针对象；Electron 契约是 {panelData}，Rust 读 result.get("panelData")。
        let raw = self
            .session
            .exec("enrich_maozi_panel", empty_args())
            .await?;
        if raw.get("panelData").is_some() {
            return Ok(raw);
        }
        // 裸对象（含面板数据字段）或空对象 → 包进 panelData。
        Ok(json!({ "panelData": raw }))
    }

    async fn collect_api(&self, path: &str) -> Result<Value> {
        self.session
            .exec("collect_api", json!({ "path": path }))
            .await
    }

    async fn open_pdp(&self, url: &str) -> Result<Value> {
        self.session.exec("open_pdp", json!({ "url": url })).await
    }

    async fn fetch_pdp_panel(&self) -> Result<Value> {
        self.session.exec("fetch_pdp_panel", empty_args()).await
    }

    async fn pdp_panel(&self, _slot: usize, url: &str) -> Result<Value> {
        self.session
            .exec("pdp_panel", json!({ "slot": "ozon", "url": url }))
            .await
    }

    async fn pdp_panel_batch(&self, items: &[(usize, String)]) -> Result<Value> {
        // 单 session + 单 space 内 pdp_panel_batch 复用固定 pdp_0..pdp_2 并 Promise.all 并行；
        // 实测 3 tab 并行命中率不变、吞吐约 1.96x（单脚本 60s 截止，故 Rust 侧按 3 分批）。
        let payload: Vec<Value> = items
            .iter()
            .take(3)
            .map(|(slot, url)| json!({ "slot": slot, "url": url }))
            .collect();
        self.session
            .exec("pdp_panel_batch", json!({ "items": payload }))
            .await
    }

    async fn get_cookies(&self) -> Result<Value> {
        self.session.exec("get_cookies", empty_args()).await
    }

    async fn close_window(&self) -> Result<Value> {
        self.session.exec("close_window", empty_args()).await
    }

    async fn maozi_login(&self, _phone: &str, _password: &str, _max_wait: u64) -> Result<Value> {
        // EgoLite 免登录，直接复用 Profile 登录态
        Ok(json!({ "ok": true, "skipped": true }))
    }

    async fn source_open(&self, _cookie: &str) -> Result<Value> {
        self.session.exec("source_open", empty_args()).await
    }

    async fn source_navigate(&self, url: &str) -> Result<Value> {
        self.session
            .exec("source_navigate", json!({ "url": url }))
            .await
    }

    async fn source_evaluate(&self, script: &str) -> Result<Value> {
        self.session
            .exec("source_evaluate", json!({ "script": script }))
            .await
    }

    async fn source_extract_detail(&self) -> Result<Value> {
        // Electron 链路：RPC 返回 {result}，ElectronDriver 解包后 trait 返回**裸探针对象**，
        // 调用方 from_detail_json 直接读裸对象的 price_text 等字段。
        // 桥接器返回的也是裸探针对象，故直接透传——绝不能再包一层 {result}，
        // 否则 from_detail_json 在顶层找不到 price_text → 误判「空壳货源」。
        self.session
            .exec("source_extract_detail", empty_args())
            .await
    }

    async fn source_close(&self) -> Result<Value> {
        self.session.exec("source_close", empty_args()).await
    }

    async fn pdd_source_open(&self, _cookie: &str) -> Result<Value> {
        self.session.exec("pdd_source_open", empty_args()).await
    }

    async fn pdd_source_navigate(&self, url: &str) -> Result<Value> {
        self.session
            .exec("pdd_source_navigate", json!({ "url": url }))
            .await
    }

    async fn pdd_source_navigate_force(&self, url: &str) -> Result<Value> {
        self.session
            .exec("pdd_source_navigate_force", json!({ "url": url }))
            .await
    }

    async fn pdd_source_evaluate(&self, script: &str) -> Result<Value> {
        self.session
            .exec("pdd_source_evaluate", json!({ "script": script }))
            .await
    }

    async fn pdd_source_extract_detail(&self) -> Result<Value> {
        // 同 1688：ElectronDriver 已解包 result，trait 返回裸探针对象，直接透传。
        self.session
            .exec("pdd_source_extract_detail", empty_args())
            .await
    }

    async fn pdd_source_image_search(&self, image_url: &str) -> Result<Value> {
        self.session
            .exec("pdd_source_image_search", json!({ "imageUrl": image_url }))
            .await
    }

    async fn pdd_check_login(&self) -> Result<Value> {
        self.session.exec("pdd_check_login", empty_args()).await
    }

    async fn pdd_source_close(&self) -> Result<Value> {
        self.session.exec("pdd_source_close", empty_args()).await
    }

    async fn pdd_source_reset(&self) -> Result<Value> {
        self.session.exec("pdd_source_reset", empty_args()).await
    }

    async fn restart_session(&self) -> Result<()> {
        self.session.restart().await
    }

    async fn ping(&self) -> Result<Value> {
        let h = health::check_egolite_health().await;
        if h.available {
            Ok(json!({ "pong": true, "version": h.version }))
        } else {
            Err(anyhow!(
                "EgoLite ping 失败: {}",
                h.error.unwrap_or_else(|| "未知错误".to_string())
            ))
        }
    }

    async fn health_check(&self) -> Result<DriverHealthStatus> {
        let h = health::check_egolite_health().await;
        Ok(DriverHealthStatus {
            kind: BrowserDriverKind::EgoLite,
            available: h.available,
            version: h.version,
            detail: h.error,
        })
    }

    async fn kill(&self) -> Result<()> {
        self.session.close().await
    }

    async fn close(&self) -> Result<()> {
        self.session.close().await
    }

    async fn hand_off(&self, reason: &str) -> Result<()> {
        handoff::hand_off(&self.session, reason).await
    }

    async fn wait_for_control(&self, timeout_secs: u64) -> Result<()> {
        let secs = if timeout_secs == 0 {
            self.config.egolite_handoff_wait_secs
        } else {
            timeout_secs
        };
        handoff::wait_for_control(&self.session, secs).await
    }
}

#[cfg(test)]
#[path = "tests_ego_lite_driver.rs"]
mod tests_ego_lite_driver;
