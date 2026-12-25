//! `impl CollectionWorker`：会话生命周期初始化（Ozon 采集会话 + 1688/拼多多货源窗口）。
//!
//! `open_sessions` 被 `run` 跨模块调用，提升为 `pub(crate)`。

use crate::application::now_str;
use crate::collector_port::factory;
use crate::pdd_source_collector::pdd_channel_is_disabled;
use std::time::{Duration, Instant};

use super::CollectionWorker;

impl CollectionWorker {
    /// 会话生命周期移到 URL 循环外：Electron 进程 / ERP 登录 / 插件加载 / 货源窗口只初始化一次，
    /// 循环内只做 navigate，避免每个 URL 都冷启动 Electron（多 URL 任务的主要性能瓶颈）。
    pub(crate) async fn open_sessions(&mut self) {
        let sessions_started = std::time::Instant::now();
        let initial_url_index = self.checkpoint.as_ref().map(|c| c.url_index).unwrap_or(0);
        let initial_url = self
            .urls
            .get(initial_url_index)
            .cloned()
            .unwrap_or_default();
        self.logs.push(format!(
            "[{}] [会话] 创建一次采集会话，首个目标 URL {}/{}",
            now_str(),
            initial_url_index + 1,
            self.urls.len().min(20)
        ));

        let cookie = self.ozon_session_cookie.clone();
        let a1688_cookie = self.a1688_cookie.clone();
        let plugin_path = self.plugin_path.clone();
        match factory::build_product_collector(
            &initial_url,
            &cookie,
            &a1688_cookie,
            &plugin_path,
            false,
        )
        .await
        {
            Ok((c, d, o)) => {
                self.col_slot = Some(c);
                self.driver_arc = d;
                self.overlay = o;
                self.active_url_index = Some(initial_url_index);
            }
            Err(e) => {
                log::error!("[启动] 采集会话创建失败: {}", e);
                self.logs.push(format!(
                    "[{}] [告警] 采集会话创建失败，本次任务无法采集: {}",
                    now_str(),
                    e
                ));
            }
        }
        if self.col_slot.is_none() {
            crate::log_latency("-", "任务启动到会话就绪", sessions_started, "会话可用=否");
            return;
        }
        self.open_source_channels().await;
        if self.show_overlay {
            self.overlay.set_visible(true).await;
        }
        crate::log_latency(
            "-",
            "任务启动到会话就绪",
            sessions_started,
            &format!("任务id={} 会话可用=是", self.id),
        );
    }

    /// 打开 1688 / 拼多多货源窗口（二者共用 Ozon 那条 Electron 进程，各自独立 session）。
    async fn open_source_channels(&mut self) {
        if self.has_1688 {
            let cookie = self.a1688_cookie.clone();
            let driver = self.driver_arc.clone();
            let ch_started = std::time::Instant::now();
            match factory::build_source_collector(&cookie, driver).await {
                Ok(sc) => {
                    self.source_collector = Some(sc);
                    let auth_mode = if cookie.is_empty() {
                        "复用浏览器登录态"
                    } else {
                        "cookie 注入"
                    };
                    self.logs.push(format!(
                        "[{}] [1688] 货源会话已打开（登录态：{}）",
                        now_str(),
                        auth_mode
                    ));
                }
                Err(e) => {
                    log::warn!("[货源] 打开 1688 失败: {}", e);
                    self.logs.push(format!(
                        "[{}] 打开 1688 货源会话失败，该任务下商品将因「无 1688 货源」减少: {}",
                        now_str(),
                        e
                    ));
                }
            }
            crate::log_latency(
                "-",
                "1688货源窗口打开",
                ch_started,
                &format!(
                    "结果={}",
                    if self.source_collector.is_some() {
                        "成功"
                    } else {
                        "失败"
                    }
                ),
            );
        } else {
            self.logs.push(format!(
                "[{}] [1688] 未启用 1688 货源通道（Electron 模式未配置 cookie 或任务未开启）",
                now_str()
            ));
        }
        if self.pdd_enabled {
            let cookie = self.pdd_cookie.clone();
            let driver = self.driver_arc.clone();
            let ch_started = std::time::Instant::now();
            match factory::build_pdd_source_collector(&cookie, driver).await {
                Ok(pc) => {
                    self.pdd_collector = Some(pc);
                    self.logs.push(format!(
                        "[{}] [拼多多] 货源会话已打开（独立 session，与 1688 隔离）",
                        now_str()
                    ));
                }
                Err(e) => {
                    log::warn!("[货源] 打开拼多多失败: {}", e);
                    self.logs
                        .push(format!("[{}] 打开拼多多货源会话失败: {}", now_str(), e));
                }
            }
            crate::log_latency(
                "-",
                "拼多多货源窗口打开",
                ch_started,
                &format!(
                    "结果={}",
                    if self.pdd_collector.is_some() {
                        "成功"
                    } else {
                        "失败"
                    }
                ),
            );
        }
    }

    /// 通道重建冷却判定：`None` 表示从未尝试过，应立即重建；冷却期内不重复开窗。
    pub(crate) fn should_retry_channel(elapsed: Option<Duration>, cooldown: Duration) -> bool {
        match elapsed {
            None => true,
            Some(d) => d >= cooldown,
        }
    }

    /// 每 SKU 前补齐缺失的货源通道。
    ///
    /// `open_source_channels` 只在任务启动时执行一次，任一通道开窗失败就永久为 `None`，
    /// 整批商品因此只剩另一个平台。这里按 60s 冷却重建，既不漏平台也不会每 SKU
    /// 都冷启动 Electron 窗口。已建好的通道不重建（窗口探活由采集器内部 `try_recover` 负责）。
    pub(crate) async fn ensure_source_channels(&mut self) {
        const COOLDOWN: Duration = Duration::from_secs(60);
        let need_1688 = self.has_1688 && self.source_collector.is_none();
        // O3：通道被 captcha 熔断时不再每 60s 重建 PDD 窗口；
        // 保留 should_retry_channel 的 60s 冷却自愈能力（人工复位后仍会重建）。
        let need_pdd =
            self.pdd_enabled && self.pdd_collector.is_none() && !pdd_channel_is_disabled();
        if !need_1688 && !need_pdd {
            return;
        }
        let elapsed = self.last_channel_retry.map(|t| t.elapsed());
        if !Self::should_retry_channel(elapsed, COOLDOWN) {
            return;
        }
        self.last_channel_retry = Some(Instant::now());

        let driver = self.driver_arc.clone();
        if need_1688 {
            let cookie = self.a1688_cookie.clone();
            match factory::build_source_collector(&cookie, driver.clone()).await {
                Ok(sc) => {
                    self.source_collector = Some(sc);
                    log::info!("[货源] 1688 通道已按 SKU 重建");
                    self.logs
                        .push(format!("[{}] [1688] 货源会话已重建", now_str()));
                }
                Err(e) => log::warn!("[货源] 1688 通道重建失败: {}", e),
            }
        }
        if need_pdd {
            let cookie = self.pdd_cookie.clone();
            match factory::build_pdd_source_collector(&cookie, driver).await {
                Ok(pc) => {
                    self.pdd_collector = Some(pc);
                    log::info!("[货源] 拼多多通道已按 SKU 重建");
                    self.logs
                        .push(format!("[{}] [拼多多] 货源会话已重建", now_str()));
                }
                Err(e) => log::warn!("[货源] 拼多多通道重建失败: {}", e),
            }
        }
    }
}
