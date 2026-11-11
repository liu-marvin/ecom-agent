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
use crate::persistence::repositories::RusqliteTaskRepository;
use crate::persistence::repositories::TaskRepository;

use super::{CollectionCheckpoint, CollectionOrchestrator, TASK_CANCEL_FLAGS};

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
        driver: Option<Arc<crate::electron_driver::ElectronDriver>>,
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

    /// 滚动停止判定（G3）：入库数 ≥ target、或连续 ≥5 次无新增唯一 SKU、或连续 3 次内容未变化，停止。
    pub(crate) fn scroll_stop_reached(
        _candidates_len: usize,
        target: usize,
        no_new_streak: usize,
        _bottom: bool,
        inserted: i64,
        content_unchanged_streak: usize,
    ) -> bool {
        if inserted >= target as i64 {
            return true;
        }
        if no_new_streak >= 5 {
            return true;
        }
        if content_unchanged_streak >= 3 {
            return true;
        }
        false
    }
}
