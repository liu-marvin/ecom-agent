//! `impl CollectionWorker`：单个 URL 的前置判断、导航与重启、单屏卡片抓取。
//!
//! 跨模块调用的方法（`prepare_url`/`navigate_to`/`grab_tiles`）提升为 `pub(crate)`。

use std::time::Duration;

use crate::application::now_str;
use crate::collectors;

use super::{CollectionOrchestrator, CollectionWorker};

impl CollectionWorker {
    /// 单个 URL 的前置判断：续采跳过、日志、进度落库、会话可用性检查。
    /// 返回 false 表示该 URL 直接跳过。
    pub(crate) async fn prepare_url(&mut self, idx: usize, url: &str) -> bool {
        if let Some(c) = self.checkpoint.as_ref() {
            if idx < c.url_index {
                self.logs.push(format!(
                    "[{}] [续采] 跳过已完成 URL {}/{}",
                    now_str(),
                    idx + 1,
                    self.total_urls as i64
                ));
                return false;
            }
            if idx == c.url_index {
                self.logs.push(format!(
                    "[{}] [续采] 从检查点恢复 URL {}，跳过已处理 SKU {} 个",
                    now_str(),
                    idx + 1,
                    c.seen_skus.len()
                ));
            }
        }
        self.logs.push(format!(
            "[{}] 开始采集 URL {}/{}: {}",
            now_str(),
            idx + 1,
            self.total_urls as i64,
            url
        ));
        // 单品页预警：Ozon 单品详情页（/product/...）只在页底露出「相关推荐」卡片，
        if url.contains("/product/") {
            self.product_page_urls += 1;
            log::warn!("[Collector] 目标链接疑似单品详情页（含 /product/），不是列表/搜索页；采集到的很可能是页底相关推荐卡片，月销量可能缺失。建议改用 Ozon 搜索页（/search/）或类目页（/category/）。");
            self.logs.push(format!(
                "[{}] [告警] 目标链接 {} 疑似单品详情页，非列表页；采集结果可能为空或仅含相关推荐",
                now_str(),
                url
            ));
        }
        self.push_progress().await;

        // 复用循环外创建的会话；会话不可用时记录并跳过该 URL。
        if self.col_slot.is_none() {
            self.logs.push(format!(
                "[{}] [告警] URL {} 跳过：采集会话不可用",
                now_str(),
                idx + 1
            ));
            self.push_progress().await;
            return false;
        }
        true
    }

    /// 导航到目标 URL；失败时重启会话并重试一次。返回 false 表示该 URL 放弃。
    /// 首个 URL 已在会话创建时打开，无需重复导航。
    pub(crate) async fn navigate_to(&mut self, idx: usize, url: &str) -> bool {
        if self.active_url_index == Some(idx) {
            return true;
        }
        let cookie = self.ozon_session_cookie.clone();
        if let Some(e) = self.navigate_once(url, &cookie).await {
            self.logs.push(format!(
                "[{}] [告警] URL {} 导航失败: {}",
                now_str(),
                idx + 1,
                e
            ));
            match self.restart_session(idx).await {
                Ok(()) => {
                    if let Some(e2) = self.navigate_once(url, &cookie).await {
                        self.logs.push(format!(
                            "[{}] [告警] URL {} 重启后仍导航失败，跳过: {}",
                            now_str(),
                            idx + 1,
                            e2
                        ));
                        return false;
                    }
                }
                Err(err) => {
                    self.logs.push(format!(
                        "[{}] [告警] URL {} 会话重启失败，跳过: {}",
                        now_str(),
                        idx + 1,
                        err
                    ));
                    return false;
                }
            }
        }
        self.active_url_index = Some(idx);
        true
    }

    /// 导航一次，失败返回错误文本。
    async fn navigate_once(&mut self, url: &str, cookie: &str) -> Option<String> {
        match self.col_slot.as_mut() {
            Some(col) => col.navigate(url, cookie).await.err().map(|e| e.to_string()),
            None => Some("采集会话不可用".to_string()),
        }
    }

    /// 重启 Electron 会话，并恢复进程重建后已失效的 1688 / 拼多多货源窗口。
    pub(crate) async fn restart_session(&mut self, idx: usize) -> Result<(), String> {
        if let Some(mut sc) = self.source_collector.take() {
            let _ = tokio::time::timeout(Duration::from_secs(5), sc.close()).await;
        }
        if let Some(mut pc) = self.pdd_collector.take() {
            let _ = tokio::time::timeout(Duration::from_secs(5), pc.close()).await;
        }
        match self.col_slot.as_mut() {
            Some(col) => col.restart().await.map_err(|e| e.to_string())?,
            None => return Err("采集会话不可用".to_string()),
        }
        let (s, p) = CollectionOrchestrator::rebuild_source_sessions(
            self.has_1688,
            &self.a1688_cookie,
            self.pdd_enabled,
            &self.pdd_cookie,
            self.driver_arc.clone(),
        )
        .await;
        self.source_collector = s;
        self.pdd_collector = p;
        self.active_url_index = Some(idx);
        Ok(())
    }

    /// 抓取一屏卡片并批量提取毛子 ERP 插件面板数据（运营指标/佣金/销量等）。
    /// 会话缺失或提取失败统一返回错误文本，由调用方决定重启或终止。
    pub(crate) async fn grab_tiles(
        &mut self,
        idx: usize,
        iter: usize,
        last_tile_count: usize,
        last_scrolled: bool,
    ) -> Result<(Vec<collectors::RawOzonItem>, bool), String> {
        // 先拷成局部变量：下面 col_slot.as_mut() 已对 self 做可变借用，
        // 不能再同时读 self.need_follow_offers。
        let need = self.need_follow_offers;
        let Some(col) = self.col_slot.as_mut() else {
            return Err("采集会话不可用".to_string());
        };
        let collect_started = std::time::Instant::now();
        let mut tiles = col.collect_once().await.map_err(|e| e.to_string())?;
        crate::log_latency(
            "-",
            "collect_once取卡片",
            collect_started,
            &format!("卡片数={} URL轮次={}/{}", tiles.len(), idx + 1, iter + 1),
        );
        println!(
            "[Ozon] URL {} 第 {} 轮 collect_once 得到 {} 个卡片（其中新候选将在下方统计）",
            idx + 1,
            iter + 1,
            tiles.len()
        );
        // 触底空转轮（无滚动且卡片数未增长）跳过约 8s 的面板补全，避免反复扫同一批卡片；
        // 一旦出现新卡片或上一轮真实滚动过，立即恢复完整补全。
        if last_tile_count > 0 && !last_scrolled && tiles.len() <= last_tile_count {
            return Ok((tiles, false));
        }
        // 阶段 E：先按本任务的核价口径开关探针，再批量提取本页所有面板，按 SKU 匹配回写
        col.set_follow_offers_enabled(need);
        let enrich_started = std::time::Instant::now();
        col.enrich_maozi_panel(&mut tiles).await;
        if let Some(msg) = col.take_last_enrich_error() {
            if CollectionOrchestrator::is_renderer_hung_error(&msg) {
                return Err(msg);
            }
        }
        crate::log_latency(
            "-",
            "毛子面板补全",
            enrich_started,
            &format!("卡片数={} URL轮次={}", tiles.len(), idx + 1),
        );
        Ok((tiles, true))
    }
}
