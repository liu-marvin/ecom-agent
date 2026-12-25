//! `impl CollectionWorker`：会话资源关闭、收尾汇总与最终状态落库。
//!
//! 跨模块调用的方法（`close_sessions`/`finalize`）提升为 `pub(crate)`。

use std::sync::atomic::Ordering;
use std::time::Duration;

use crate::application::now_str;
use crate::persistence::repositories::RusqliteTaskRepository;
use crate::persistence::repositories::TaskRepository;

use super::{CollectionOrchestrator, CollectionWorker, SourceFindStats, TASK_CANCEL_FLAGS};

impl CollectionWorker {
    /// 将当前漏斗计数写入 `tasks.funnel_stats_json`（运行中增量调用 + 收尾调用）。
    pub(crate) async fn persist_funnel_stats(&self) {
        if !self.enable_ai {
            return;
        }
        let snapshot = selection_store::FunnelSnapshot {
            seen: self.seen_count as i64,
            zero_sales: self.discarded_zero_sales as i64,
            inserted: self.inserted,
            ..selection_store::FunnelSnapshot::default()
        };
        let raw = match serde_json::to_string(&snapshot) {
            Ok(raw) => raw,
            Err(e) => {
                log::warn!("[漏斗] 任务 {} 序列化漏斗快照失败: {}", self.id, e);
                return;
            }
        };
        if let Err(e) = crate::persistence::blocking::execute_vals(
            "UPDATE tasks SET funnel_stats_json = ? WHERE id = ?".to_string(),
            vec![serde_json::json!(raw), serde_json::json!(self.id)],
        )
        .await
        {
            log::warn!("[漏斗] 任务 {} 写入漏斗统计失败: {}", self.id, e);
        }
    }
    /// 会话生命周期与 URL 循环解耦：所有 URL 结束后统一关闭 1688/拼多多 + Ozon 会话。
    pub(crate) async fn close_sessions(&mut self) {
        log::info!("[run_task] 开始关闭资源（1688/拼多多 + Ozon 采集会话）");
        if let Some(mut pc) = self.pdd_collector.take() {
            if tokio::time::timeout(Duration::from_secs(15), pc.close())
                .await
                .is_err()
            {
                log::warn!("[run_task] 拼多多会话关闭超时（15s），跳过");
            }
        }
        if let Some(mut sc) = self.source_collector.take() {
            if tokio::time::timeout(Duration::from_secs(15), sc.close())
                .await
                .is_err()
            {
                log::warn!("[run_task] 1688 会话关闭超时（15s），跳过");
            }
        }
        if let Some(mut col) = self.col_slot.take() {
            if tokio::time::timeout(Duration::from_secs(15), col.close())
                .await
                .is_err()
            {
                log::warn!("[run_task] 采集会话关闭超时（15s），跳过");
            }
        }
        // 任务级统一清理（仅 EgoLite 模式）：关闭本 space 内所有 agent tab。
        // 单个 driver 的 close() 只关自己 bridge.state.pages 里的 tab；采集主 driver 长任务
        // 中途命令超时触发 restart 会更换 session id → bridge 实例切换 → 旧 tab 引用丢失，
        // 导致采集页残留（用户长时间挂着该 Ozon 重页最终 renderer 崩溃 error code 5）。
        // 这里用一个全新 executor 发 finish_space{all:true}，走 SDK 层 space.tabs()，
        // 不依赖任何 driver 的 state.pages，故能兜底清理 restart 前的残留 tab。
        // 只关 agent 创建的 tab，用户所有（openedBy=unknown）受 SDK 保护。
        let cfg = crate::config::load();
        let driver_kind = cfg
            .get("browser")
            .and_then(|b| b.get("driver"))
            .and_then(|v| v.as_str())
            .unwrap_or("electron");
        if driver_kind == "egolite" {
            let space_name = cfg
                .get("browser")
                .and_then(|b| b.get("egolite_space_name"))
                .and_then(|v| v.as_str())
                .unwrap_or("ai-product-tool-collect")
                .to_string();
            let profile_id = cfg
                .get("browser")
                .and_then(|b| b.get("egolite_profile_id"))
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let exec = crate::browser_driver::ego_lite::session_exec::build_default_executor(
                &space_name,
                &profile_id,
                20_000,
            );
            let args = serde_json::json!({ "all": true });
            match tokio::time::timeout(Duration::from_secs(25), exec.exec("finish_space", args))
                .await
            {
                Ok(Ok(res)) => {
                    log::info!("[run_task] 任务级清理完成: {}", res);
                }
                Ok(Err(e)) => log::warn!("[run_task] 任务级清理失败（不影响任务结果）: {}", e),
                Err(_) => log::warn!("[run_task] 任务级清理超时（25s），跳过"),
            }
        }
        log::info!("[run_task] 资源已关闭，准备写回任务状态");
    }

    /// 收尾：汇总货源统计、清理取消标志、判定最终状态并落库。
    pub(crate) async fn finalize(mut self) {
        // 0 销量 / 搜前拦截 / 搜后拦截漏斗汇总（同时写运行日志与服务日志，一目了然定位 0 入库原因）
        let funnel_line = format!(
            "[{}] [漏斗汇总] 扫描唯一SKU={} | 0销量过滤={} | 搜前拦截={} | 进入找源={} | 搜后拦截={} | 入库={}（面板未就绪重采={}次）",
            now_str(),
            self.seen_count,
            self.discarded_zero_sales,
            self.pre_gate_rejected,
            self.entered_sourcing,
            self.post_gate_rejected,
            self.inserted,
            self.missing_sales_candidates
        );
        log::info!("{}", funnel_line);
        self.logs.push(funnel_line);
        if self.pre_gate_rejected > 0 {
            let line = format!(
                "[{}] [搜前拦截汇总] 共 {} 个 | Top原因: {}",
                now_str(),
                self.pre_gate_rejected,
                format_code_breakdown(&self.pre_gate_by_code, 6)
            );
            log::info!("{}", line);
            self.logs.push(line);
        }
        if self.post_gate_rejected > 0 {
            let line = format!(
                "[{}] [搜后拦截汇总] 共 {} 个 | Top原因: {}",
                now_str(),
                self.post_gate_rejected,
                format_code_breakdown(&self.post_gate_by_code, 6)
            );
            log::info!("{}", line);
            self.logs.push(line);
        }

        // 1688 找货源结果汇总（差异指标，P0-2）
        let stats_summary = self.stats.summary("1688");
        self.logs.push(stats_summary);
        let pdd_summary = self.pdd_stats.summary("拼多多");
        self.logs.push(pdd_summary);
        // 整批未命中且伴随登录/页面异常时，明确告诉用户哪个通道挂了、怎么补。
        if let Some(line) = channel_alert("1688", self.has_1688, &self.stats) {
            self.logs.push(line);
        }
        if let Some(line) = channel_alert("拼多多", self.pdd_enabled, &self.pdd_stats) {
            self.logs.push(line);
        }

        // 任务结束，清理取消标志
        TASK_CANCEL_FLAGS.lock().await.remove(&self.id);

        let status = CollectionOrchestrator::decide_final_status(
            self.cancel_flag.load(Ordering::Relaxed),
            self.inserted,
            self.saw_candidates,
        );
        let dynamic_failed_msg: String;
        let error_msg: &str = if status == "failed" {
            if let Some(api_err) = self.api_page_error.as_deref() {
                dynamic_failed_msg = format_api_interruption_reason(
                    self.seen_count,
                    self.pre_gate_rejected,
                    api_err,
                );
                &dynamic_failed_msg
            } else if self.pre_gate_rejected > 0 || self.post_gate_rejected > 0 {
                dynamic_failed_msg = format!(
                    "已扫描 {} 个商品（0销量过滤 {} 个，搜前拦截 {} 个[{}]，进入找源 {} 个，搜后拦截 {} 个[{}]），均未达到策略包入库门槛。可在「拦截复盘」查看详情或适当切换/放宽策略。",
                    self.seen_count,
                    self.discarded_zero_sales,
                    self.pre_gate_rejected,
                    format_code_breakdown(&self.pre_gate_by_code, 3),
                    self.entered_sourcing,
                    self.post_gate_rejected,
                    format_code_breakdown(&self.post_gate_by_code, 3)
                );
                &dynamic_failed_msg
            } else if self.saw_candidates && self.discarded_zero_sales > 0 {
                // 候选大多因「月销量=0」被丢弃：典型诱因是目标为单品页，相关推荐卡片无 ERP 面板、月销量字段缺失被当作 0。
                if self.product_page_urls > 0 {
                    "已抓取到商品候选，但全部因月销量=0 被丢弃（未入库任何商品）。目标链接疑似单品详情页（/product/...），采集到的是页底「相关推荐」卡片：这些卡片无 ERP 面板、月销量字段缺失被当作 0。请将任务目标改为 Ozon 搜索页（/search/）或类目页（/category/）。"
                } else {
                    "已抓取到商品候选，但全部因月销量=0 被丢弃（未入库任何商品）。这些商品的 ERP 面板未匹配到 SKU、月销量字段缺失被当作 0；请检查毛子 ERP 登录/插件渲染，或确认目标确为含销量的列表页。"
                }
            } else if self.saw_candidates && self.missing_sales_candidates > 0 {
                "已抓取到商品候选，但部分 ERP 面板数据缺失，且未入库任何商品。请检查毛子 ERP 登录、插件渲染和 Electron stderr 日志；月销量未知不会再按 0 丢弃。"
            } else if self.saw_candidates {
                "已抓取到商品候选，但均因无货源/规则过滤被丢弃，未入库任何商品。请检查 1688 cookie 是否有效，或放宽自定义规则。"
            } else {
                "未抓取到任何商品候选，可能目标链接非 Ozon 列表页、页面被风控拦截（需登录）或网络异常。请检查目标链接、Ozon 登录态（session cookie）或网络。"
            }
        } else {
            ""
        };
        let final_progress = if status == "done" && self.inserted >= self.total_expected {
            100.0
        } else {
            self.progress()
        };
        self.logs.push(format!(
            "[{}] 任务结束，状态：{}，共入库 {} 个商品",
            now_str(),
            status,
            self.inserted
        ));
        let log_text = self.logs.join("\n");
        // T4-2：落库漏斗计数（seen / zero_sales / inserted 由采集器统计，拦截计数由拦截表聚合）。
        if self.enable_ai {
            self.persist_funnel_stats().await;
        }
        if status == "done" {
            let _ = RusqliteTaskRepository::clear_checkpoint(self.id).await;
        }
        if let Err(e) = RusqliteTaskRepository::update_status(
            self.id,
            &status,
            final_progress,
            self.inserted,
            self.total_expected,
            &log_text,
            error_msg,
            None,
            Some(&now_str()),
        )
        .await
        {
            log::error!("[告警] 任务 {} 最终状态写库失败: {}", self.id, e);
        }
    }
}

/// 游标接口分页失败导致采集中断时的失败原因（区别于「正常扫完但全被策略拦截」）。
pub(crate) fn format_api_interruption_reason(
    seen_count: usize,
    pre_gate_rejected: usize,
    api_err: &str,
) -> String {
    format!(
        "已扫描 {} 个商品（搜前拦截 {} 个），但游标接口分页失败导致采集中断，未完成全部页面：{}。这属于网络/Ozon 风控中断，并非策略门槛问题；请检查 Ozon 登录态与网络后重新运行。",
        seen_count, pre_gate_rejected, api_err
    )
}

/// 按次数降序格式化拦截 code 统计（例如 `negative_monthly_turnover=169, deal_price_out_of_range=27`）。
pub(crate) fn format_code_breakdown(
    map: &std::collections::HashMap<String, usize>,
    top_n: usize,
) -> String {
    if map.is_empty() || top_n == 0 {
        return "无".to_string();
    }
    let mut pairs: Vec<(&String, &usize)> = map.iter().collect();
    pairs.sort_by(|a, b| b.1.cmp(a.1).then_with(|| a.0.cmp(b.0)));
    pairs
        .into_iter()
        .take(top_n)
        .map(|(k, v)| format!("{}={}", k, v))
        .collect::<Vec<_>>()
        .join(", ")
}

/// 通道整批未命中且伴随登录墙 / 页面异常时，给出可执行的补采提示。
/// 纯合法「图搜无同款」不告警，避免误导用户去反复重采。
fn channel_alert(channel: &str, enabled: bool, s: &SourceFindStats) -> Option<String> {
    if !enabled || s.found > 0 || (s.page_err == 0 && s.not_logged_in == 0) {
        return None;
    }
    Some(format!(
        "[{}] [告警] {} 通道整批未命中（页面异常{} 未登录{}）。本任务商品可能只有另一平台货源；请在窗口恢复登录 / 完成滑块验证后，用货源补采单独重跑 {}。",
        now_str(),
        channel,
        s.page_err,
        s.not_logged_in,
        channel
    ))
}
