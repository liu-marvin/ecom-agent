//! `impl CollectionOrchestrator`：取消标志注册/置位、滚动停止判定、状态收敛、
//! 检查点保存、货源会话恢复、进度回写等纯函数与辅助方法。
//!
//! 所有被 `worker_*` 子模块跨模块调用的方法提升为 `pub(crate)`（仅可见性，行为不变）。

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use crate::application::now_str;
use crate::collector_port::factory;
use crate::collector_port::SourceCollector;
use crate::collectors::MaoziPanelState;
use crate::persistence::repositories::RusqliteTaskRepository;
use crate::persistence::repositories::TaskRepository;

use super::{CollectionCheckpoint, CollectionOrchestrator, TASK_CANCEL_FLAGS};

/// 毛子面板三态处置决定。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PanelDecision {
    /// 有有效销量数据，正常入库。
    Keep,
    /// 该 SKU 面板数据没加载出来（懒加载未就绪）：本轮不消费、不写 seen，
    /// 留待下一轮滚动（卡片进视口后再填数据）重采。
    DeferNotLoaded,
    /// 面板已加载但月销量=0（本来没值）：直接丢弃，不放过。
    DiscardNoValue,
    /// 旁路未走面板补全（未检查）：保持旧行为，不按 0 销量丢弃。
    KeepUnchecked,
}

/// 根据面板加载状态 + 月销量做三态判定（纯函数，无 IO，可单测）。
///
/// 毛子插件懒加载：widget 容器先渲染、卡片进视口后才填真实数据。未就绪的
/// SKU 表现为「有效字段全是占位符 `--`」，解析层会判为无面板（Absent）。
/// 这类 SKU 不能丢弃（否则本轮就会被误杀，而数据下一轮滚动就填好了），
/// 应延迟到下一轮重采。真正「加载了但没值」才丢弃。
/// - `Absent`（本 SKU 没加载出来）→ DeferNotLoaded（本轮不消费，下轮重采）
/// - `Present` + 销量>0 → Keep
/// - `Present` + 销量<=0/缺失 → DiscardNoValue（本来没值，不放过）
/// - `NotChecked` → KeepUnchecked（未走补全链路，向后兼容）
pub(crate) fn decide_by_panel(
    state: MaoziPanelState,
    monthly_sales: Option<i64>,
) -> PanelDecision {
    match state {
        MaoziPanelState::Absent => PanelDecision::DeferNotLoaded,
        MaoziPanelState::Present => match monthly_sales {
            Some(s) if s > 0 => PanelDecision::Keep,
            _ => PanelDecision::DiscardNoValue,
        },
        MaoziPanelState::NotChecked => PanelDecision::KeepUnchecked,
    }
}

impl CollectionOrchestrator {
    /// 注册任务运行锁和取消标志；同进程内同一任务只允许一个运行实例。
    pub async fn register_cancel(id: i64) -> Option<Arc<AtomicBool>> {
        let cancel_flag = Arc::new(AtomicBool::new(false));
        let mut flags = TASK_CANCEL_FLAGS.lock().await;
        if flags.contains_key(&id) {
            return None;
        }
        flags.insert(id, cancel_flag.clone());
        Some(cancel_flag)
    }

    /// 置位任务取消标志（由 `TaskService::stop` 调用）。返回是否存在该运行任务。
    pub async fn signal_cancel(id: i64) -> bool {
        let flags = TASK_CANCEL_FLAGS.lock().await;
        if let Some(f) = flags.get(&id) {
            f.store(true, Ordering::Relaxed);
            true
        } else {
            false
        }
    }

    /// 月销量=0（明确，区别于面板缺失 unknown）即丢弃候选。
    pub(crate) fn should_discard_for_monthly_sales(monthly_sales: Option<i64>) -> bool {
        monthly_sales == Some(0)
    }

    /// 连续无新增计数：提取失败轮保持不变，成功轮按本轮新增唯一 SKU 数更新。
    pub(crate) fn next_no_new_streak(
        no_new_streak: usize,
        new_unique_this_round: usize,
        collect_failed: bool,
    ) -> usize {
        if collect_failed {
            no_new_streak
        } else if new_unique_this_round == 0 {
            no_new_streak + 1
        } else {
            0
        }
    }

    /// 自动重启退避：第 1/2/3 次分别等待 1/2/4 秒（封顶 4 秒）。
    pub(crate) fn restart_backoff(attempt: usize) -> Duration {
        Duration::from_secs(1u64 << attempt.saturating_sub(1).min(2))
    }

    /// 判断错误是否来自浏览器页面渲染进程假死/失联（需立刻关闭旧页并重启会话）。
    pub(crate) fn is_renderer_hung_error(err: &str) -> bool {
        let lower = err.to_ascii_lowercase();
        lower.contains("renderer is probably hung")
            || lower.contains("still unresponsive")
            || lower.contains("execution could not be confirmed stopped")
            || lower.contains("target closed")
    }

    /// 判断错误是否为 EgoLite「控制权已交还用户」的硬停止信号。
    /// SDK 明确要求不得重试、不得自行夺回控制权，必须等待用户归还后重新发起任务。
    pub(crate) fn is_control_handed_off_error(err: &str) -> bool {
        let lower = err.to_ascii_lowercase();
        lower.contains("control of this task space is with the user")
            || lower.contains("browser commands are paused")
    }

    /// 把当前 URL 进度与已见 SKU 集合持久化为检查点。
    pub(crate) async fn save_checkpoint(
        id: i64,
        checkpoint: &CollectionCheckpoint,
        logs: &mut Vec<String>,
    ) {
        match serde_json::to_string(checkpoint) {
            Ok(state) => {
                if let Err(e) =
                    RusqliteTaskRepository::save_checkpoint(id, &state, &now_str()).await
                {
                    logs.push(format!("[{}] [告警] 采集检查点保存失败: {}", now_str(), e));
                }
            }
            Err(e) => logs.push(format!(
                "[{}] [告警] 采集检查点序列化失败: {}",
                now_str(),
                e
            )),
        }
    }

    /// 会话重启后恢复 1688 / 拼多多货源窗口（进程重建后原窗口已失效）。
    pub(crate) async fn rebuild_source_sessions(
        has_1688: bool,
        a1688_cookie: &str,
        pdd_enabled: bool,
        pdd_cookie: &str,
        driver: Option<Arc<dyn crate::browser_driver::BrowserDriver>>,
    ) -> (
        Option<Box<dyn SourceCollector>>,
        Option<Box<dyn SourceCollector>>,
    ) {
        let mut source_collector = None;
        let mut pdd_collector = None;
        if has_1688 {
            match factory::build_source_collector(a1688_cookie, driver.clone()).await {
                Ok(sc) => source_collector = Some(sc),
                Err(e) => log::warn!("[货源] 重启后恢复 1688 会话失败: {}", e),
            }
        }
        if pdd_enabled {
            match factory::build_pdd_source_collector(pdd_cookie, driver).await {
                Ok(pc) => pdd_collector = Some(pc),
                Err(e) => log::warn!("[货源] 重启后恢复拼多多会话失败: {}", e),
            }
        }
        (source_collector, pdd_collector)
    }

    /// 纯函数：根据「是否用户停止 / 实际入库数 / 是否见过商品候选」判定最终任务状态。
    /// BUG 回归：入库数为 0 一律 failed（不再误判为 done）。
    pub(crate) fn decide_final_status(
        cancelled: bool,
        inserted: i64,
        _saw_candidates: bool,
    ) -> &'static str {
        if cancelled {
            "stopped"
        } else if inserted == 0 {
            "failed"
        } else {
            "done"
        }
    }

    /// 把当前进度与日志刷到 tasks 表。
    pub(crate) async fn update_task_progress(
        id: i64,
        progress: f64,
        processed: i64,
        total: i64,
        logs: &[String],
    ) {
        let _ = RusqliteTaskRepository::update_progress(
            id,
            progress,
            processed,
            total,
            &logs.join("\n"),
        )
        .await;
    }

    /// 滚动停止判定（G3）：入库数 ≥ target、或连续 ≥5 次无新增唯一 SKU、
    /// 或连续 3 次内容未变化，停止。阈值固定 5，供单测沿用历史语义。
    #[cfg(test)]
    pub(crate) fn scroll_stop_reached(
        candidates_len: usize,
        target: usize,
        no_new_streak: usize,
        bottom: bool,
        inserted: i64,
        content_unchanged_streak: usize,
    ) -> bool {
        Self::scroll_stop_reached_with_limit(
            candidates_len,
            target,
            no_new_streak,
            bottom,
            inserted,
            content_unchanged_streak,
            5,
        )
    }

    /// 可配置阈值的版本：生产链路调用，`no_new_limit` 来自 `source.scroll_no_new_limit`
    /// （默认 15）。Ozon 列表页接近底部时懒加载会停顿几轮，5 轮太激进会提前停。
    pub(crate) fn scroll_stop_reached_with_limit(
        _candidates_len: usize,
        target: usize,
        no_new_streak: usize,
        _bottom: bool,
        inserted: i64,
        content_unchanged_streak: usize,
        no_new_limit: usize,
    ) -> bool {
        if inserted >= target as i64 {
            return true;
        }
        if no_new_streak >= no_new_limit {
            return true;
        }
        if content_unchanged_streak >= 3 {
            return true;
        }
        false
    }
}
