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
        log::info!("[run_task] 资源已关闭，准备写回任务状态");
    }

    /// 收尾：汇总货源统计、清理取消标志、判定最终状态并落库。
    pub(crate) async fn finalize(mut self) {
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
        let error_msg = if status == "failed" {
            if self.saw_candidates && self.discarded_zero_sales > 0 {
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
