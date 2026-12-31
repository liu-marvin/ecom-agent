//! `impl CollectionWorker`：滚动采集主循环、单轮采集、错误守护、滚动执行、候选过滤。
//!
//! 跨模块调用的方法（`scroll_collect`）提升为 `pub(crate)`；内部方法保持私有。

use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;

use crate::application::now_str;
use crate::browser_driver::BrowserDriver;
use crate::collectors;
use crate::rule_engine;
use tokio::sync::mpsc;

use super::{
    CollectionCheckpoint, CollectionOrchestrator, CollectionWorker, RoundFlow, ScrollState,
};

/// 触底且无新增的连续空转轮次上限（每轮等待 2s，约 50s 无新卡片即停止）。
const IDLE_BOTTOM_LIMIT: usize = 25;
/// 每轮模拟鼠标滚轮的基准距离（由 EgoLite 桥接器按 60px/格分批派发原生 mouseWheel）。
const WHEEL_DELTA_Y: f64 = 800.0;
/// 游标接口分页临时失败的重试次数与退避基数（毫秒）。
/// 单次 fetch 10s + 5 次尝试 + 退避合计约 62s，低于 EgoLite 会话 120s 命令超时。
const API_PAGE_RETRIES: u32 = 4;
const API_PAGE_RETRY_DELAY_MS: u64 = 1200;

/// 单页游标采集结果：显式区分「正常到头」与「失败中断」，避免 `Option::None` 把中断误当分页结束。
enum ApiPageOutcome {
    /// 拉到一页且还有下一页游标。
    Next(String),
    /// 无下一页游标或连续空页，正常结束当前 URL。
    Done,
    /// 游标接口重试耗尽或面板补全致命异常，附带原因。
    Failed(String),
}

impl CollectionWorker {
    /// 阶段1 + 单商品即时链路：滚动翻页采集，每新 sku 即时 跟卖→尺寸重量→货源→利润→入库。
    pub(crate) async fn scroll_collect(&mut self, idx: usize) {
        let mut st = ScrollState::from_checkpoint(self.checkpoint.as_ref(), idx);
        // 跨分页累积已处理 SKU，避免不同页重复采集同一商品。
        st.seen.extend(self.all_seen_skus.iter().copied());
        // 上限 9999 次防止极端死循环；全程使用 CDP 原生 mouseWheel 滚动。
        let max_iter = 9999usize;
        for iter in 0..max_iter {
            if self.cancel_flag.load(Ordering::Relaxed) {
                self.logs.push(format!(
                    "[{}] 用户请求停止任务，中断当前 URL 滚动采集",
                    now_str()
                ));
                break;
            }
            let scroll_result = match self.collect_round(idx, iter, &mut st).await {
                RoundFlow::Proceed(r) => r,
                RoundFlow::Skip => continue,
                RoundFlow::Stop => break,
            };
            st.page_rounds += 1;

            // 本屏处理完成后再保存检查点：崩溃恢复时可安全重放未处理/未入库的 SKU。
            let mut seen_skus: Vec<i64> = st.seen.iter().copied().collect();
            seen_skus.sort_unstable();
            CollectionOrchestrator::save_checkpoint(
                self.id,
                &CollectionCheckpoint {
                    url_index: idx,
                    seen_skus,
                },
                &mut self.logs,
            )
            .await;

            if self.inserted >= self.target_count as i64 {
                self.logs.push(format!(
                    "[{}] URL {} 已达到目标入库数 {}，停止滚动",
                    now_str(),
                    idx + 1,
                    self.target_count
                ));
                break;
            }
            // 自然停止优先：连续无新增 / 内容未变化 / 触底空转 / 连续错误，
            // 命中即结束本页，避免硬上限掩盖「页面已无新数据」的信号。
            if CollectionOrchestrator::scroll_stop_reached_with_limit(
                st.seen.len(),
                self.target_count,
                st.no_new_streak,
                scroll_result.bottom,
                self.inserted,
                st.content_unchanged_streak,
                crate::config::source_scroll_no_new_limit(),
            ) || st.err_streak >= 10
                || st.idle_bottom_streak >= IDLE_BOTTOM_LIMIT
            {
                let stop_msg = format!(
                    "[{}] URL {} 滚动停止（候选 {} / 连续无新增 {} / 触底 {} / 入库 {} / 连续错误 {} / 内容未变化 {} / 触底空转 {}）",
                    now_str(),
                    idx + 1,
                    st.seen.len(),
                    st.no_new_streak,
                    scroll_result.bottom,
                    self.inserted,
                    st.err_streak,
                    st.content_unchanged_streak,
                    st.idle_bottom_streak
                );
                log::info!("{}", stop_msg);
                self.logs.push(stop_msg);
                break;
            }
            // 硬上限兜底：仅当页面持续产出新卡片时才截断，由主循环翻至 ?page=N+1。
            let max_rounds = crate::config::source_scroll_rounds_per_page();
            if st.page_rounds >= max_rounds {
                self.logs.push(format!(
                    "[{}] URL {} 本页滚动 {} 轮达上限，翻至下一页",
                    now_str(),
                    idx + 1,
                    max_rounds
                ));
                break;
            }
        }
        // 本页已见 SKU 汇入任务级集合，供后续分页继续去重。
        self.all_seen_skus.extend(st.seen.iter().copied());
    }

    /// 游标驱动采集主循环（A1 列表 JSON + A2' PDP 全量面板补全）。
    /// 全程不滚动列表 DOM；`nextPage` 为空即 Ozon 真实分页到头，自然停止优先。
    pub(crate) async fn api_collect(&mut self, idx: usize, initial_path: &str) {
        let mut path = initial_path.to_string();
        let mut st = ScrollState::from_checkpoint(self.checkpoint.as_ref(), idx);
        st.seen.extend(self.all_seen_skus.iter().copied());
        let mut empty_streak = 0usize;
        let mut pages = 0usize;
        loop {
            if self.cancel_flag.load(Ordering::Relaxed)
                || self.hard_stop
                || self.inserted >= self.target_count as i64
            {
                break;
            }
            match self
                .api_collect_page(idx, &path, pages, &mut st, &mut empty_streak)
                .await
            {
                ApiPageOutcome::Next(next) => {
                    pages += 1;
                    if empty_streak >= 3 {
                        self.logs.push(format!(
                            "[{}] URL {} 连续 3 页无新增唯一 SKU，判定游标到头",
                            now_str(),
                            idx + 1
                        ));
                        break;
                    }
                    path = next;
                }
                ApiPageOutcome::Done => break,
                ApiPageOutcome::Failed(msg) => {
                    // 单页失败只结束当前 URL，不终止整个任务；run() 继续处理后续 URL。
                    log::warn!(
                        "[游标采集] URL {} 第 {} 页中断，继续下一个 URL: {}",
                        idx + 1,
                        pages + 1,
                        msg
                    );
                    break;
                }
            }
        }
        self.all_seen_skus.extend(st.seen.iter().copied());
    }

    /// 拉取一页游标数据；临时性失败退避重试，控制权交还立即硬停止。
    async fn fetch_api_page(
        &mut self,
        idx: usize,
        path: &str,
        pages: usize,
    ) -> Result<(Vec<collectors::RawOzonItem>, Option<String>), String> {
        for attempt in 0..=API_PAGE_RETRIES {
            let result = match self.col_slot.as_mut() {
                Some(col) => col.collect_api_page(path).await,
                None => return Err("采集会话已关闭".to_string()),
            };
            match result {
                Ok(v) => return Ok(v),
                Err(e) => {
                    let msg = e.to_string();
                    if CollectionOrchestrator::is_control_handed_off_error(&msg) {
                        self.hard_stop = true;
                        self.record_api_page_failure(idx, pages, &msg);
                        return Err(msg);
                    }
                    if attempt < API_PAGE_RETRIES {
                        // 同步写入任务日志，让前端弹窗也能看到重试过程（不再只有最终失败）。
                        let line = format!(
                            "[{}] [游标采集] URL {} 第 {} 页失败，准备第 {} 次重试: {}",
                            now_str(),
                            idx + 1,
                            pages + 1,
                            attempt + 1,
                            msg
                        );
                        log::warn!("{}", line);
                        self.logs.push(line);
                        tokio::time::sleep(Duration::from_millis(
                            API_PAGE_RETRY_DELAY_MS * (attempt as u64 + 1),
                        ))
                        .await;
                        continue;
                    }
                    self.record_api_page_failure(idx, pages, &msg);
                    return Err(msg);
                }
            }
        }
        Err("游标接口重试耗尽".to_string())
    }

    /// 游标接口分页终态失败：同时写任务执行日志与服务日志，并记录中断原因。
    fn record_api_page_failure(&mut self, idx: usize, pages: usize, msg: &str) {
        log::warn!(
            "[游标采集] URL {} 游标接口第 {} 页失败: {}",
            idx + 1,
            pages + 1,
            msg
        );
        self.logs.push(format!(
            "[{}] [告警] URL {} 游标接口第 {} 页失败: {}",
            now_str(),
            idx + 1,
            pages + 1,
            msg
        ));
        if self.api_page_error.is_none() {
            self.api_page_error = Some(msg.to_string());
        }
    }

    /// 拉取一页游标数据 → 有界并发 PDP 面板补全 → 每完成一个 SKU 立即走门禁与入库。
    async fn api_collect_page(
        &mut self,
        idx: usize,
        path: &str,
        pages: usize,
        st: &mut ScrollState,
        empty_streak: &mut usize,
    ) -> ApiPageOutcome {
        let (items, next) = match self.fetch_api_page(idx, path, pages).await {
            Ok(v) => v,
            Err(msg) => return ApiPageOutcome::Failed(msg),
        };
        let Some(next) = next else {
            return ApiPageOutcome::Done;
        };
        let total = items.len();
        let concurrency = crate::config::source_pdp_panel_concurrency();
        let Some(driver) = self.driver_arc.clone() else {
            return ApiPageOutcome::Failed("浏览器会话不可用".to_string());
        };
        // 容量取本页商品总数：主循环串行处理某个 SKU 的货源搜索可能耗时数十秒，
        // 若 channel 太小会回压并发补全 worker，让「并发 3」退化为串行。
        let (tx, mut rx) = mpsc::channel(total.max(1));
        let handle = spawn_pdp_enrich(driver, items, concurrency, tx);
        let msg = format!(
            "[{}] [游标采集] URL {} 第 {} 页 商品 {} 个，并发 {} 流式补全面板",
            now_str(),
            idx + 1,
            pages + 1,
            total,
            concurrency
        );
        log::info!("{}", msg);
        self.logs.push(msg);

        let seen_before = st.seen.len();
        let mut seen_prev = seen_before;
        let (enriched, hit, fatal) = self
            .consume_pdp_stream(idx, st, &mut rx, &mut seen_prev)
            .await;
        handle.abort();
        self.flush_api_progress(idx, st, enriched, total, hit).await;
        if let Some(msg) = fatal {
            self.logs
                .push(format!("[{}] [告警] PDP 面板补全终止: {}", now_str(), msg));
            if CollectionOrchestrator::is_control_handed_off_error(&msg) {
                self.hard_stop = true;
            }
            if self.api_page_error.is_none() {
                self.api_page_error = Some(msg.clone());
            }
            return ApiPageOutcome::Failed(msg);
        }
        *empty_streak = if st.seen.len() == seen_before {
            *empty_streak + 1
        } else {
            0
        };
        ApiPageOutcome::Next(next)
    }

    /// 流式消费补全完成的 SKU：哪个先完成就先走门禁，不等待整页补齐。
    async fn consume_pdp_stream(
        &mut self,
        idx: usize,
        st: &mut ScrollState,
        rx: &mut mpsc::Receiver<std::result::Result<collectors::RawOzonItem, String>>,
        seen_prev: &mut usize,
    ) -> (usize, usize, Option<String>) {
        let mut enriched = 0usize;
        let mut hit = 0usize;
        let mut last_flush = std::time::Instant::now();
        while let Some(res) = rx.recv().await {
            let item = match res {
                Ok(item) => item,
                Err(msg) => return (enriched, hit, Some(msg)),
            };
            if matches!(item.maozi_panel_state, collectors::MaoziPanelState::Present) {
                hit += 1;
            }
            enriched += 1;
            let pending = self.filter_new_candidates(vec![item], st, true).await;
            if !pending.is_empty() {
                self.process_pending_items(pending).await;
            }
            self.seen_count += st.seen.len().saturating_sub(*seen_prev);
            *seen_prev = st.seen.len();
            if enriched % 5 == 0 || last_flush.elapsed() >= Duration::from_secs(3) {
                self.flush_api_progress(idx, st, enriched, 0, hit).await;
                last_flush = std::time::Instant::now();
            }
        }
        (enriched, hit, None)
    }

    /// 定期刷新漏斗统计、任务弹窗进度与检查点，保证长补全过程中实时可见。
    async fn flush_api_progress(
        &mut self,
        idx: usize,
        st: &ScrollState,
        enriched: usize,
        total: usize,
        hit: usize,
    ) {
        if self.enable_ai {
            self.persist_funnel_stats().await;
        }
        let total_str = if total > 0 {
            format!("/{}", total)
        } else {
            String::new()
        };
        let msg = format!(
            "[{}] [游标采集] URL {} 面板进度 {}{} 命中 {} 扫描唯一 {} 入库 {}",
            now_str(),
            idx + 1,
            enriched,
            total_str,
            hit,
            st.seen.len(),
            self.inserted
        );
        log::info!("{}", msg);
        self.logs.push(msg);
        self.push_progress().await;
        let mut seen_skus: Vec<i64> = st.seen.iter().copied().collect();
        seen_skus.sort_unstable();
        CollectionOrchestrator::save_checkpoint(
            self.id,
            &CollectionCheckpoint {
                url_index: idx,
                seen_skus,
            },
            &mut self.logs,
        )
        .await;
    }

    /// 执行一轮采集：抓一屏 → 先滚动（让下一屏开始加载）→ 处理本屏 SKU。
    async fn collect_round(&mut self, idx: usize, iter: usize, st: &mut ScrollState) -> RoundFlow {
        // 本屏待处理的 SKU：先只做去重与本地过滤，货源搜索/入库放到滚动之后。
        let pending_items = match self
            .grab_tiles(idx, iter, st.last_tile_count, st.last_scrolled)
            .await
        {
            Ok((tiles, enriched)) => {
                st.err_streak = 0;
                st.last_tile_count = tiles.len();
                // 空转轮未跑面板补全，不能把无面板数据的卡片当作未就绪候选处理。
                let tiles = if enriched { tiles } else { Vec::new() };
                let seen_before = st.seen.len();
                let pending = self.filter_new_candidates(tiles, st, false).await;
                let new_unique_this_round = st.seen.len().saturating_sub(seen_before);
                self.seen_count += new_unique_this_round;
                if self.enable_ai {
                    self.persist_funnel_stats().await;
                }
                st.no_new_streak = CollectionOrchestrator::next_no_new_streak(
                    st.no_new_streak,
                    new_unique_this_round,
                    false,
                );
                log::info!(
                    "[平滑滚一屏] URL {} 第 {} 轮 本轮新增唯一 SKU {} 个，累计 seen {} 个，连续无新增 {} 次",
                    idx + 1,
                    st.page_rounds + 1,
                    new_unique_this_round,
                    st.seen.len(),
                    st.no_new_streak
                );
                pending
            }
            Err(e) => {
                st.err_streak += 1;
                self.logs.push(format!(
                    "[{}] [告警] URL {} 提取失败(连续 {} 次): {}",
                    now_str(),
                    idx + 1,
                    st.err_streak,
                    e
                ));
                if let Some(flow) = self.handle_collect_error(idx, st, &e).await {
                    return flow;
                }
                Vec::new()
            }
        };

        // 全程用 CDP 原生 mouseWheel 模拟真人滚轮逐格下滚，触发懒加载且不会一下跳到底。
        let scroll_result = match self.apply_scroll().await {
            Ok(r) => r,
            Err(e) => {
                st.err_streak += 1;
                self.logs
                    .push(format!("[{}] [告警] 滚轮滚动失败: {}", now_str(), e));
                // 控制权已交还用户属 SDK 硬停止，不得重试或重启；渲染进程假死则立即重启恢复。
                if CollectionOrchestrator::is_control_handed_off_error(&e)
                    || CollectionOrchestrator::is_renderer_hung_error(&e)
                {
                    if let Some(flow) = self.handle_collect_error(idx, st, &e).await {
                        return flow;
                    }
                }
                collectors::ScrollResult {
                    bottom: false,
                    scrolled: false,
                    content_changed: false,
                }
            }
        };
        st.last_scrolled = scroll_result.scrolled;
        // 滚动后商品数量仍未增加，累计 content_unchanged_streak
        if scroll_result.scrolled && !scroll_result.content_changed {
            st.content_unchanged_streak += 1;
        } else {
            st.content_unchanged_streak = 0;
        }
        // 触底且本轮无新增：累计空转并等待异步懒加载，避免高频空转扫同一批卡片；
        // 有新候选或真实滚动时清零，由独立上限兜底防止无限空转。
        if !scroll_result.scrolled && scroll_result.bottom && st.no_new_streak > 0 {
            st.idle_bottom_streak += 1;
            tokio::time::sleep(std::time::Duration::from_secs(2)).await;
        } else {
            st.idle_bottom_streak = 0;
        }

        let log_count_before = self.logs.len();
        self.process_pending_items(pending_items).await;
        // 即使本次没有商品入库（例如全被 0 销量、搜前或搜后门禁拦截），
        // 也要定期把拦截与过滤日志刷入 tasks 表，保证前端「执行日志」弹窗实时可见进度。
        if self.logs.len() > log_count_before {
            self.push_progress().await;
        }
        RoundFlow::Proceed(scroll_result)
    }

    /// 提取失败后的守护：额度内自动重启（返回 Skip），额度用尽或重启失败返回 Stop。
    /// 无需重启时返回 None，让本轮继续走滚动与停止条件判定。
    async fn handle_collect_error(
        &mut self,
        idx: usize,
        st: &mut ScrollState,
        err: &str,
    ) -> Option<RoundFlow> {
        // EgoLite「控制权已交还用户」是 SDK 硬停止：明确禁止重试或自行夺回控制权，
        // 此时重启/关闭命令同样会被拒绝，立即终止任务并给出可操作的提示。
        if CollectionOrchestrator::is_control_handed_off_error(err) {
            self.hard_stop = true;
            let msg = format!(
                "[{}] [硬停止] URL {} 的 EgoLite 控制权已交还用户，浏览器命令已暂停；\n\
                 按 SDK 约定不自动重试、不夺回控制权。请在浏览器中归还控制权后重新运行任务。",
                now_str(),
                idx + 1
            );
            log::warn!("{}", msg);
            self.logs.push(msg);
            return Some(RoundFlow::Stop);
        }
        if st.restart_count < 3 {
            st.restart_count += 1;
            let delay = CollectionOrchestrator::restart_backoff(st.restart_count);
            self.logs.push(format!(
                "[{}] [守护] Electron 会话第 {}/3 次自动重启，{}s 后恢复",
                now_str(),
                st.restart_count,
                delay.as_secs()
            ));
            tokio::time::sleep(delay).await;
            return Some(match self.restart_session(idx).await {
                Ok(()) => {
                    st.err_streak = 0;
                    // 会话重启后页面重新加载，给位置恢复与懒加载一段宽限，
                    // 避免重扫已采区域被误判为「连续无新增」提前停止。
                    st.no_new_streak = 0;
                    st.idle_bottom_streak = 0;
                    st.content_unchanged_streak = 0;
                    st.last_tile_count = 0;
                    st.last_scrolled = false;
                    st.page_rounds = 0;
                    RoundFlow::Skip
                }
                Err(err) => {
                    self.logs.push(format!(
                        "[{}] [告警] Electron 自动重启失败: {}",
                        now_str(),
                        err
                    ));
                    RoundFlow::Stop
                }
            });
        }
        if st.err_streak >= 10 {
            self.logs.push(format!(
                "[{}] [告警] 连续提取失败达到 10 次且重启额度已用尽，停止当前 URL",
                now_str()
            ));
            return Some(RoundFlow::Stop);
        }
        log::info!(
            "[平滑滚一屏] 本轮提取失败，不计入连续无新增（当前 {} 次），累计 seen {} 个",
            st.no_new_streak,
            st.seen.len()
        );
        None
    }

    /// 滚动一屏：全程使用 CDP 原生 mouseWheel 模拟真人滚轮，按 60px/格分批派发。
    async fn apply_scroll(&mut self) -> Result<collectors::ScrollResult, String> {
        let Some(col) = self.col_slot.as_mut() else {
            return Err("采集会话不可用".to_string());
        };
        let scroll_started = std::time::Instant::now();
        let result = col
            .scroll_once_wheel(WHEEL_DELTA_Y)
            .await
            .map_err(|e| e.to_string());
        crate::log_latency(
            "-",
            "单屏滚动apply_scroll",
            scroll_started,
            &format!(
                "方式=wheel 结果={}",
                if result.is_ok() { "ok" } else { "err" }
            ),
        );
        result
    }

    /// 第一遍过滤：去重、月销量判定、自定义规则、货源通道可用性。
    /// 返回需要继续走货源搜索与入库的 SKU。
    async fn filter_new_candidates(
        &mut self,
        tiles: Vec<collectors::RawOzonItem>,
        st: &mut ScrollState,
        from_pdp: bool,
    ) -> Vec<collectors::RawOzonItem> {
        let mut pending: Vec<collectors::RawOzonItem> = Vec::new();
        let has_source = self.source_collector.is_some() || self.pdd_collector.is_some();
        for mut it in tiles {
            self.saw_candidates = true;

            // 毛子面板三态判定必须放在 seen.insert 之前：面板没加载出来的 SKU
            // 本轮不消费（不写 seen），留待下一轮滚动让卡片进视口、数据填充后重采。
            // 过去 maozi=None 被当成 unknown 静默放行；现在按三态分开处置。
            // 已取得报价但缺少销量时，保留重采机会，不记作零销量。
            if it.maozi.as_ref().is_some_and(|m| m.sales_missing) {
                self.missing_sales_candidates += 1;
                log::info!("[采集] SKU {} 面板未提供月销量，保留重采", it.sku);
                continue;
            }
            let monthly_sales = it.maozi.as_ref().map(|m| m.monthly_sales);
            match super::orchestrator_core::decide_by_panel(it.maozi_panel_state, monthly_sales) {
                super::orchestrator_core::PanelDecision::Keep => {
                    if !st.seen.insert(it.sku) {
                        continue; // 已处理过，避免重复入库
                    }
                }
                super::orchestrator_core::PanelDecision::DiscardNoValue => {
                    if !st.seen.insert(it.sku) {
                        continue; // 已处理过，避免重复计数
                    }
                    self.record_zero_sales_discard(&it, monthly_sales, "已加载");
                    continue;
                }
                super::orchestrator_core::PanelDecision::DeferNotLoaded => {
                    // 关键：不写 seen！下一轮滚动后面板数据就绪会重新进入。
                    self.missing_sales_candidates += 1;
                    log::info!(
                        "[ozon] 商品 '{}' 毛子面板未就绪（懒加载），本轮跳过，下轮重采",
                        it.title
                    );
                    continue;
                }
                super::orchestrator_core::PanelDecision::KeepUnchecked => {
                    // 未走面板补全链路（旁路构造）：保持旧行为，不按 0 销量丢弃。
                    if !st.seen.insert(it.sku) {
                        continue;
                    }
                    if CollectionOrchestrator::should_discard_for_monthly_sales(monthly_sales) {
                        self.record_zero_sales_discard(&it, monthly_sales, "未补全");
                        continue;
                    }
                    if monthly_sales.is_none() {
                        self.missing_sales_candidates += 1;
                        self.logs.push(format!(
                            "[{}] [告警] SKU {} 未走面板补全，月销量未知；不按 0 销量丢弃",
                            now_str(),
                            it.sku
                        ));
                    }
                }
            }

            if !from_pdp && crate::application::profit_calc::lowest(&it).is_none() {
                if let Some(driver) = self.driver_arc.clone() {
                    let (tx, mut rx) = mpsc::channel(1);
                    let handle = spawn_pdp_enrich(driver, vec![it], 1, tx);
                    let result = rx.recv().await;
                    handle.abort();
                    match result {
                        Some(Ok(enriched)) => it = enriched,
                        Some(Err(err)) => {
                            self.logs.push(format!("[详情补价] {}", err));
                            if CollectionOrchestrator::is_control_handed_off_error(&err) {
                                self.hard_stop = true;
                                return Vec::new();
                            }
                            continue;
                        }
                        None => continue,
                    }
                }
            }

            if has_source && crate::application::profit_calc::lowest(&it).is_none() {
                self.logs.push(format!("[待核价] sku={} 详情补采后主价或跟卖价仍缺失，禁止入库", it.sku));
                continue;
            }

            // 发货区域硬门禁（中国跨境准入）：在货源图搜之前拦截不可跟卖商品，节省配额。
            // 该门禁独立于 selection_type，仅由任务自定义规则里的区域字段开启；默认关闭。
            {
                let scope = if it.delivery_scope.is_empty() {
                    "unknown"
                } else {
                    it.delivery_scope.as_str()
                };
                let mut gate_reason: Option<String> = None;
                if !self.parsed_rules.allowed_delivery_scopes.is_empty()
                    && !self
                        .parsed_rules
                        .allowed_delivery_scopes
                        .iter()
                        .any(|s| s == scope)
                {
                    gate_reason = Some(format!("发货区域 {} 不在允许白名单内", scope));
                }
                if gate_reason.is_none() && self.parsed_rules.require_cross_border_followable {
                    let is_cn = it.delivery_scope == "cross_border_cn";
                    if !is_cn && !it.has_cn_cross_border_seller {
                        gate_reason = Some(format!(
                            "纯 {} 发货且无跨境跟卖卖家，中国卖家无法跟卖",
                            scope
                        ));
                    }
                }
                if let Some(reason) = gate_reason {
                    self.logs.push(format!(
                        "[ozon][{}] 区域门禁过滤商品：{}（{}）；",
                        now_str(),
                        reason,
                        it.title
                    ));
                    continue;
                }
            }

            // 自定义规则过滤（价格/重量范围等，可选）
            if self.selection_type == "custom" {
                log::info!("[ozon] 自定义规则 模式 启动...");
                if let Some(reason) = rule_engine::rule_matches(&it, &self.parsed_rules) {
                    self.logs.push(format!(
                        "[ozon][{}] 自定义规则过滤商品：{}（{}）；",
                        now_str(),
                        reason,
                        it.title
                    ));
                    log::info!("[ozon] ❌ 自定义规则过滤商品：{}（{}）；", reason, it.title);
                    continue;
                }
                log::info!("[ozon] ✅ 自定义规则 模式 done...");
            }

            // 选品 v2：仅在 AI采集（enable_ai=true）链路执行搜前双阶段硬门禁，节省图搜额度。
            if self.enable_ai {
                let pre_eval = self.evaluate_pre_source_gate(&it);
                if let selection_core::GateVerdict::Reject {
                    reject_code,
                    reason,
                    ..
                } = pre_eval.verdict
                {
                    self.pre_gate_rejected += 1;
                    *self
                        .pre_gate_by_code
                        .entry(reject_code.clone())
                        .or_insert(0) += 1;
                    let deal_str = match (pre_eval.deal_price_cny, pre_eval.deal_price_rub) {
                        (Some(c), Some(r)) => {
                            format!("¥{:.2}({:.0}₽,{})", c, r, pre_eval.deal_price_source)
                        }
                        _ => "-".to_string(),
                    };
                    let sales_str = it
                        .maozi
                        .as_ref()
                        .map(|m| m.monthly_sales.to_string())
                        .unwrap_or_else(|| "-".to_string());
                    let turnover_str = it
                        .maozi
                        .as_ref()
                        .map(|m| format!("{:.1}%", m.monthly_turnover_pct * 100.0))
                        .unwrap_or_else(|| "-".to_string());
                    let sellers_str = it
                        .maozi
                        .as_ref()
                        .map(|m| m.seller_count)
                        .unwrap_or(it.follow_sellers);
                    let intl_str = pre_eval
                        .intl_shipping_cny
                        .map(|v| format!("¥{:.2}", v))
                        .unwrap_or_else(|| "-".to_string());
                    let zero_be_str = pre_eval
                        .zero_source_breakeven_cny
                        .map(|v| format!("¥{:.2}", v))
                        .unwrap_or_else(|| "-".to_string());
                    let msg = format!(
                        "[{}] [选品门禁][搜前拦截] sku={} code={} 原因={} | 最低跟卖价={} 月销={} 周转={} 卖家={} 国际运费={} 零采购保本={}（{}）",
                        now_str(),
                        it.sku,
                        reject_code,
                        reason,
                        deal_str,
                        sales_str,
                        turnover_str,
                        sellers_str,
                        intl_str,
                        zero_be_str,
                        it.title
                    );
                    log::info!("{}", msg);
                    self.logs.push(msg);
                    let ctx = platform_spi::ExecutionContext::local_default();
                    let info = crate::application::rejection_service::PreGateRejectionInfo {
                        task: &self.task,
                        item: &it,
                        policy: &self.selection_policy,
                        rate: self.rate,
                        deal_price_rub: pre_eval.deal_price_rub,
                        deal_price_cny: pre_eval.deal_price_cny,
                        deal_price_source: &pre_eval.deal_price_source,
                        zero_be_cny: pre_eval.zero_source_breakeven_cny,
                        intl_shipping_cny: pre_eval.intl_shipping_cny,
                        reject_code: &reject_code,
                        reject_reason: &reason,
                    };
                    if let Err(e) = crate::application::rejection_service::RejectionService::record_pre_gate_rejection(&ctx, &info).await {
                        log::warn!(
                            "[选品门禁] 搜前拦截记录落库失败 sku={} code={} err={}",
                            it.sku,
                            reject_code,
                            e
                        );
                    }
                    continue;
                }
            }

            if !has_source {
                self.logs.push(format!(
                    "[{}] 丢弃（无可用货源通道：1688 会话不可用且未启用拼多多）: {}",
                    now_str(),
                    it.title
                ));
                continue;
            }

            pending.push(it);
        }
        pending
    }

    /// 搜货源前 Stage 1 硬门禁：按最低跟卖价计算零采购保本底线，拦截流量虚高品与红海竞争品。
    fn evaluate_pre_source_gate(&self, it: &collectors::RawOzonItem) -> PreGateEval {
        use crate::adapters::ozon_russia::{
            compute_zero_source_breakeven_cny, OzonCostContext, OzonMaoziTranslator,
        };
        use crate::application::sourcing_service::SourcingService;
        use crate::config;
        use platform_spi::{Currency, Money};
        use selection_core::{GateContext, GateStage};

        let snapshot = OzonMaoziTranslator::translate(it);
        let deal = crate::application::profit_calc::follow_deal(it);
        let deal_rub = deal.effective_price.map(|m| m.to_f64()).unwrap_or(0.0);
        let deal_cny_val = (self.rate > 0.0 && deal_rub > 0.0).then_some(deal_rub * self.rate);
        let deal_cny = deal_cny_val.and_then(|c| Money::from_f64_dp(c, Currency::Cny, 2).ok());

        // 若有尺寸重量则估算国际运费，缺重量时保守传 0，绝不在搜前因缺重量误杀。
        let panel_w_kg = it
            .maozi
            .as_ref()
            .map(|m| m.weight_g / 1000.0)
            .unwrap_or(0.0);
        let eff_weight = if it.weight_kg > 0.0 {
            it.weight_kg
        } else {
            panel_w_kg
        };
        let intl = if eff_weight > 0.0 && !self.provider.is_empty() && !self.method.is_empty() {
            let mut tmp_logs = Vec::new();
            let eff_l = if it.length_cm > 0.0 {
                it.length_cm
            } else {
                it.maozi.as_ref().map(|m| m.length_mm / 10.0).unwrap_or(0.0)
            };
            let eff_w = if it.width_cm > 0.0 {
                it.width_cm
            } else {
                it.maozi.as_ref().map(|m| m.width_mm / 10.0).unwrap_or(0.0)
            };
            let eff_h = if it.height_cm > 0.0 {
                it.height_cm
            } else {
                it.maozi.as_ref().map(|m| m.height_mm / 10.0).unwrap_or(0.0)
            };
            SourcingService::compute_intl_logistics(
                &self.provider,
                &self.method,
                eff_weight,
                eff_l,
                eff_w,
                eff_h,
                if deal_rub > 0.0 { deal_rub } else { it.price },
                &mut tmp_logs,
            )
        } else {
            0.0
        };

        let commission_basis_rub = if deal_rub > 0.0 { deal_rub } else { it.price };
        let ccr = it
            .maozi
            .as_ref()
            .and_then(|m| {
                crate::tariff::pick_band_rate(&m.rfbs_commission_rates, commission_basis_rub)
            })
            .or_else(|| SourcingService::resolve_commission_rate(it))
            .unwrap_or(0.0);
        let adr = it
            .maozi
            .as_ref()
            .filter(|m| m.ad_spend_ratio > 0.0)
            .map(|m| m.ad_spend_ratio)
            .unwrap_or(self.adr);

        let cost = OzonCostContext {
            source_price: 0.0,
            domestic_logistics: self.domestic,
            intl_logistics: intl,
            agent_fee: self.agent,
            other_fee: self.other,
            packaging_fee: crate::application::f(&self.task, "packaging_fee"),
            category_commission_rate: ccr,
            ad_fee_rate: adr,
            withdrawal_fee_rate: config::withdrawal_fee_rate(),
            payment_processing_fee_rate: config::payment_processing_fee_rate(),
            return_reserve_rate: crate::application::f(&self.task, "return_reserve_rate"),
            fx_buffer_rate: crate::application::f(&self.task, "fx_buffer_rate"),
            vat_rate: crate::application::task_vat_rate(&self.task),
            target_margin: 0.0,
            rate: self.rate,
            include_ogl_electronic_fee: true,
            next_tier_intl_logistics: None,
        };
        let zero_be = compute_zero_source_breakeven_cny(deal_rub, &cost);
        let verdict = self.gate_engine.evaluate_stage(
            GateStage::PreSource,
            &self.selection_policy,
            &GateContext {
                snapshot: &snapshot,
                deal: &deal,
                deal_price_cny: deal_cny,
                zero_source_breakeven_cny: zero_be,
                post_source: None,
            },
        );
        PreGateEval {
            verdict,
            deal_price_rub: (deal_rub > 0.0).then_some(deal_rub),
            deal_price_cny: deal_cny_val,
            deal_price_source: deal.source.as_str().to_string(),
            zero_source_breakeven_cny: zero_be.map(|m| m.to_f64()),
            intl_shipping_cny: (intl > 0.0).then_some(intl),
        }
    }

    /// 记录并格式化 0 销量 / 无销量过滤日志（后端全量写入 + 任务弹窗前 50 条展开明细、后续按每 20 条汇总）。
    fn record_zero_sales_discard(
        &mut self,
        it: &collectors::RawOzonItem,
        monthly_sales: Option<i64>,
        state_label: &str,
    ) {
        self.discarded_zero_sales += 1;
        let sales_text = monthly_sales
            .map(|s| s.to_string())
            .unwrap_or_else(|| "缺失".to_string());
        let cat_text = if it.category_name.trim().is_empty() {
            "-"
        } else {
            it.category_name.as_str()
        };
        let detail = format!(
            "[{}] [过滤][0销量] sku={} 月销量={} 面板状态={} 售价={:.0}₽ 类目={}（{}）",
            now_str(),
            it.sku,
            sales_text,
            state_label,
            it.price,
            cat_text,
            it.title
        );
        log::info!("{}", detail);
        const MAX_TASK_ZERO_SALES_LOGS: usize = 50;
        if self.zero_sales_logged_to_task < MAX_TASK_ZERO_SALES_LOGS {
            self.zero_sales_logged_to_task += 1;
            self.logs.push(detail);
        } else if self.discarded_zero_sales % 20 == 0 {
            self.logs.push(format!(
                "[{}] [过滤][0销量] 累计已过滤 {} 个 0 销量商品（前 {} 条明细已展开，完整逐条记录见服务端日志）",
                now_str(),
                self.discarded_zero_sales,
                MAX_TASK_ZERO_SALES_LOGS
            ));
        }
    }
}

struct PreGateEval {
    verdict: selection_core::GateVerdict,
    deal_price_rub: Option<f64>,
    deal_price_cny: Option<f64>,
    deal_price_source: String,
    zero_source_breakeven_cny: Option<f64>,
    intl_shipping_cny: Option<f64>,
}

/// 按每批 concurrency（1..=3）调用桥接器 pdp_panel_batch，逐 SKU 流式输出到门禁通道。
/// 批量内 3 个 tab 在单 session/单 space 内并行导航与轮询；批次间串行，
/// 规避单脚本 60s 截止与 EgoLite 8/8 page budget。
fn spawn_pdp_enrich(
    driver: Arc<dyn BrowserDriver>,
    items: Vec<collectors::RawOzonItem>,
    concurrency: usize,
    tx: mpsc::Sender<std::result::Result<collectors::RawOzonItem, String>>,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let batch_size = concurrency.clamp(1, 3);
        let mut iter = items.into_iter().peekable();
        while iter.peek().is_some() {
            let mut batch: Vec<(usize, collectors::RawOzonItem, String)> = Vec::new();
            for slot in 0..batch_size {
                let Some(item) = iter.next() else { break };
                if item.sku == 0 || item.url.is_empty() {
                    let mut skip = item;
                    skip.maozi_panel_state = collectors::MaoziPanelState::Absent;
                    let _ = tx.send(Ok(skip)).await;
                    continue;
                }
                let pdp_url = item.url.split('?').next().unwrap_or(&item.url).to_string();
                batch.push((slot, item, pdp_url));
            }
            if batch.is_empty() {
                continue;
            }
            let urls: Vec<(usize, String)> = batch
                .iter()
                .map(|(slot, _, url)| (*slot, url.clone()))
                .collect();
            match driver.pdp_panel_batch(&urls).await {
                Ok(raw) => {
                    let results = raw
                        .get("results")
                        .and_then(|v| v.as_array())
                        .cloned()
                        .unwrap_or_default();
                    for (idx, (slot, mut item, pdp_url)) in batch.into_iter().enumerate() {
                        let entry = results.get(idx);
                        if let Some(err) =
                            entry.and_then(|e| e.get("error")).and_then(|v| v.as_str())
                        {
                            if CollectionOrchestrator::is_control_handed_off_error(err)
                                || CollectionOrchestrator::is_renderer_hung_error(err)
                            {
                                let _ = tx.send(Err(err.to_string())).await;
                                return;
                            }
                            log::warn!(
                                "[毛子ERP][PDP] 槽位 {} 打开失败 sku={}: {}",
                                slot,
                                item.sku,
                                err
                            );
                        }
                        let panel_data = entry.filter(|e| e["url_mismatch"] != true && e["url_mismatch"] != "true")
                            .and_then(|e| e.get("panel"))
                            .and_then(|p| {
                                let found =
                                    p.get("widgets_found").and_then(|v| v.as_u64()).unwrap_or(0);
                                let data =
                                    p.get("data").cloned().unwrap_or(serde_json::Value::Null);
                                if found > 0 && data.get(item.sku.to_string()).is_some() {
                                    Some(data)
                                } else {
                                    None
                                }
                            })
                            .unwrap_or(serde_json::Value::Null);
                        let mut diagnostic = entry
                            .and_then(|e| e.get("panel"))
                            .and_then(|p| p.get("diagnostic"))
                            .cloned()
                            .unwrap_or(serde_json::Value::Null);
                        if !diagnostic.is_object() {
                            diagnostic = serde_json::Value::Object(serde_json::Map::new());
                        }
                        if let Some(obj) = diagnostic.as_object_mut() {
                            for key in [
                                "page_id",
                                "post_goto_url",
                                "target_id",
                                "goto_seq",
                                "goto_elapsed_ms",
                                "url_mismatch",
                            ] {
                                if let Some(v) = entry.and_then(|e| e.get(key)) {
                                    obj.insert(key.to_string(), v.clone());
                                }
                            }
                            obj.insert("expected_url".to_string(), serde_json::json!(pdp_url));
                        }
                        let open_error = entry
                            .and_then(|e| e.get("error"))
                            .and_then(|v| v.as_str())
                            .unwrap_or("");
                        apply_pdp_panel(&mut item, slot, &panel_data, &diagnostic, open_error);
                        if let Some(price) = entry.filter(|e| e["url_mismatch"] != true && e["url_mismatch"] != "true")
                            .and_then(|e| e["listingPrice"].as_f64()).filter(|p| *p > 0.0)
                        {
                            item.price = price;
                        }
                        log::info!("[详情补价] sku={} 主价={} 跟卖={} 核价={:?}",
                            item.sku, item.price, item.follow_lowest, crate::application::profit_calc::lowest(&item));
                        if let Some(e) = entry.filter(|e| {
                            e["url_mismatch"] != true && e["url_mismatch"] != "true"
                                && e["characteristics"].as_array().is_some_and(|v| !v.is_empty())
                                && panel_data.get(item.sku.to_string()).is_some()
                        }) {
                            item.pdp = Some(collectors::parse_pdp_fields(e));
                        }
                        let _ = tx.send(Ok(item)).await;
                    }
                }
                Err(e) => {
                    let _ = tx.send(Err(e.to_string())).await;
                    return;
                }
            }
        }
    })
}

/// 将 PDP 面板解析结果应用到商品；未就绪时标记 Absent 并输出诊断信息。
fn apply_pdp_panel(
    item: &mut collectors::RawOzonItem,
    slot: usize,
    panel_data: &serde_json::Value,
    diagnostic: &serde_json::Value,
    open_error: &str,
) {
    if let Some(mut data) = collectors::parse_maozi_panel_page(panel_data).remove(&item.sku) {
        // 同一 SKU 的列表与详情可能各缺一部分，不能用占位符覆盖已确认的数据。
        if let Some(prev) = &item.maozi {
            if data.sales_missing && !prev.sales_missing && prev.monthly_sales > 0 {
                data.monthly_sales = prev.monthly_sales;
                data.sales_missing = false;
            }
            if data.rfbs_commission_rates.is_empty() {
                data.rfbs_commission_rates.clone_from(&prev.rfbs_commission_rates);
            }
            if data.weight_g <= 0.0 {
                data.weight_g = prev.weight_g;
            }
            if data.brand.is_empty() {
                data.brand.clone_from(&prev.brand);
            }
            if data.ad_spend_ratio <= 0.0 {
                data.ad_spend_ratio = prev.ad_spend_ratio;
            }
        }
        item.maozi_panel_state = collectors::MaoziPanelState::Present;
        collectors::apply_maozi_panel(item, &data);
    } else {
        item.maozi_panel_state = collectors::MaoziPanelState::Absent;
        log::warn!(
            "[毛子ERP][PDP] 槽位 {} 面板未就绪 sku={} 诊断: {}",
            slot,
            item.sku,
            format_panel_diagnostic(diagnostic, open_error)
        );
    }
}

/// 将面板探针诊断摘要为一行键值文本，便于定位未就绪根因。
pub(crate) fn format_panel_diagnostic(diagnostic: &serde_json::Value, open_error: &str) -> String {
    let str_of = |key: &str| -> String {
        diagnostic
            .get(key)
            .map(|v| match v {
                serde_json::Value::String(s) if !s.is_empty() => s.clone(),
                serde_json::Value::String(_) => "-".to_string(),
                other => other.to_string(),
            })
            .unwrap_or_else(|| "-".to_string())
    };
    format!(
        "open_error={} reason={} widget_found={} text_len={} lines={} fields={} sku={} sku_source={} attempts={} poll_ms={} eval_error={} page_id={} href={} post_goto_url={} expected_url={} target_id={} goto_seq={} goto_elapsed_ms={} url_mismatch={}",
        if open_error.is_empty() { "-" } else { open_error },
        str_of("reason"),
        str_of("widget_found"),
        str_of("text_len"),
        str_of("lines"),
        str_of("fields"),
        str_of("sku"),
        str_of("sku_source"),
        str_of("attempts"),
        str_of("poll_ms"),
        str_of("eval_error"),
        str_of("page_id"),
        str_of("href"),
        str_of("post_goto_url"),
        str_of("expected_url"),
        str_of("target_id"),
        str_of("goto_seq"),
        str_of("goto_elapsed_ms"),
        str_of("url_mismatch"),
    )
}

#[cfg(test)]
#[path = "tests_live_follow.rs"]
mod tests_live_follow;
