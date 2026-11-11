//! `impl CollectionWorker`：滚动采集主循环、单轮采集、错误守护、滚动执行、候选过滤。
//!
//! 跨模块调用的方法（`scroll_collect`）提升为 `pub(crate)`；内部方法保持私有。

use std::sync::atomic::Ordering;

use crate::application::now_str;
use crate::collectors;
use crate::rule_engine;

use super::{CollectionCheckpoint, CollectionOrchestrator, CollectionWorker, RoundFlow, ScrollState};

impl CollectionWorker {
    /// 阶段1 + 单商品即时链路：滚动翻页采集，每新 sku 即时 跟卖→尺寸重量→货源→利润→入库。
    pub(crate) async fn scroll_collect(&mut self, idx: usize) {
        let mut st = ScrollState::from_checkpoint(self.checkpoint.as_ref(), idx);
        // 上限 200 次防止极端死循环；连续 2 次无新增时启用 CDP 鼠标滚轮兜底虚拟滚动。
        let max_iter = 200usize;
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
            if CollectionOrchestrator::scroll_stop_reached(
                st.seen.len(),
                self.target_count,
                st.no_new_streak,
                scroll_result.bottom,
                self.inserted,
                st.content_unchanged_streak,
            ) || st.err_streak >= 10
            {
                self.logs.push(format!(
                    "[{}] URL {} 滚动停止（候选 {} / 连续无新增 {} / 触底 {} / 入库 {} / 连续错误 {} / 内容未变化 {}）",
                    now_str(),
                    idx + 1,
                    st.seen.len(),
                    st.no_new_streak,
                    scroll_result.bottom,
                    self.inserted,
                    st.err_streak,
                    st.content_unchanged_streak
                ));
                break;
            }
        }
    }

    /// 执行一轮采集：抓一屏 → 先滚动（让下一屏开始加载）→ 处理本屏 SKU。
    async fn collect_round(
        &mut self,
        idx: usize,
        iter: usize,
        st: &mut ScrollState,
    ) -> RoundFlow {
        // 本屏待处理的 SKU：先只做去重与本地过滤，货源搜索/入库放到滚动之后。
        let pending_items = match self.grab_tiles(idx, iter).await {
            Ok(tiles) => {
                st.err_streak = 0;
                let seen_before = st.seen.len();
                let pending = self.filter_new_candidates(tiles, st);
                let new_unique_this_round = st.seen.len().saturating_sub(seen_before);
                st.no_new_streak = CollectionOrchestrator::next_no_new_streak(
                    st.no_new_streak,
                    new_unique_this_round,
                    false,
                );
                log::info!(
                    "[平滑滚一屏] 本轮新增唯一 SKU {} 个，累计 seen {} 个，连续无新增 {} 次",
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
                if let Some(flow) = self.handle_collect_error(idx, st).await {
                    return flow;
                }
                Vec::new()
            }
        };

        // 平滑滚一屏触发懒加载；连续 2 次无新增时改用 CDP 鼠标滚轮兜底
        let use_wheel = st.no_new_streak >= 2;
        let scroll_result = match self.apply_scroll(use_wheel).await {
            Ok(r) => r,
            Err(e) => {
                st.err_streak += 1;
                let label = if use_wheel {
                    "滚轮滚动失败"
                } else {
                    "页面滚动失败"
                };
                self.logs.push(format!("[{}] [告警] {}: {}", now_str(), label, e));
                collectors::ScrollResult {
                    bottom: false,
                    scrolled: false,
                    content_changed: false,
                }
            }
        };
        // 滚动后商品数量仍未增加，累计 content_unchanged_streak
        if scroll_result.scrolled && !scroll_result.content_changed {
            st.content_unchanged_streak += 1;
        } else {
            st.content_unchanged_streak = 0;
        }

        self.process_pending_items(pending_items).await;
        RoundFlow::Proceed(scroll_result)
    }

    /// 提取失败后的守护：额度内自动重启（返回 Skip），额度用尽或重启失败返回 Stop。
    /// 无需重启时返回 None，让本轮继续走滚动与停止条件判定。
    async fn handle_collect_error(
        &mut self,
        idx: usize,
        st: &mut ScrollState,
    ) -> Option<RoundFlow> {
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

    /// 滚动一屏：优先平滑滚动，连续无新增时改用 CDP 鼠标滚轮兜底虚拟滚动。
    async fn apply_scroll(
        &mut self,
        use_wheel: bool,
    ) -> Result<collectors::ScrollResult, String> {
        let Some(col) = self.col_slot.as_mut() else {
            return Err("采集会话不可用".to_string());
        };
        if use_wheel {
            col.scroll_once_wheel(800.0).await.map_err(|e| e.to_string())
        } else {
            col.scroll_once().await.map_err(|e| e.to_string())
        }
    }

    /// 第一遍过滤：去重、月销量判定、自定义规则、货源通道可用性。
    /// 返回需要继续走货源搜索与入库的 SKU。
    fn filter_new_candidates(
        &mut self,
        tiles: Vec<collectors::RawOzonItem>,
        st: &mut ScrollState,
    ) -> Vec<collectors::RawOzonItem> {
        let mut pending: Vec<collectors::RawOzonItem> = Vec::new();
        let has_source = self.source_collector.is_some() || self.pdd_collector.is_some();
        for it in tiles {
            let is_new = st.seen.insert(it.sku);
            if !is_new {
                continue;
            }
            self.saw_candidates = true;

            // 明确区分「面板数据缺失」和「真实月销量为 0」。
            let monthly_sales = it.maozi.as_ref().map(|m| m.monthly_sales);
            if CollectionOrchestrator::should_discard_for_monthly_sales(monthly_sales) {
                self.discarded_zero_sales += 1;
                log::info!(
                    "[ozon] 商品 '{}' 月销量=0（ERP 面板未匹配 SKU / 卡片无月销量字段），丢弃",
                    it.title
                );
                continue;
            }
            if monthly_sales.is_none() {
                self.missing_sales_candidates += 1;
                self.logs.push(format!(
                    "[{}] [告警] SKU {} 缺少 ERP 面板，月销量未知；不按 0 销量丢弃",
                    now_str(),
                    it.sku
                ));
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

            if !has_source {
                self.logs.push(format!(
                    "[{}] 丢弃（未配置 1688 cookie 且未启用拼多多，无货源）: {}",
                    now_str(),
                    it.title
                ));
                continue;
            }

            pending.push(it);
        }
        pending
    }
}
