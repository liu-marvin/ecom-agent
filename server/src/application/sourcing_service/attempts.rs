//! 按平台记录货源采集终态：区分「采到」「合法无同款」「通道失败」。
//!
//! 商品只有 1688、只有 pdd 或两者都有都是合法结果。这里只解决两件事：
//! 通道整批失败时让任务日志可见，以及补齐任务只重采真正需要重采的平台。

use crate::persistence::repositories::{RusqliteSourceAttemptRepository, SourceAttemptRow};
use crate::source_collector::SourceFindResult;

/// 一条通道在一个商品上的结果摘要。
#[derive(Debug, Clone, PartialEq)]
pub struct ChannelOutcome {
    pub platform: String,
    /// `found` / `no_result` / `failed`。
    pub status: String,
    pub found_count: i64,
    pub reason: String,
}

/// 从通道原始结果归纳终态（纯函数，便于单测）。
///
/// 判定口径：有 `Found` 即 `found`；无结果但命中登录墙 / 页面异常（滑块、频控、
/// 页面未就绪）为 `failed`，需要重采；其余（图搜无同款、无主图、单条详情抽取失败）
/// 是合法的无货源，不反复重采。
pub fn summarize(platform: &str, results: &[SourceFindResult]) -> ChannelOutcome {
    let found_count = results
        .iter()
        .filter(|r| matches!(r, SourceFindResult::Found(_)))
        .count() as i64;
    let mut failure: Option<String> = None;
    for r in results {
        let hint = match r {
            SourceFindResult::Ali1688NotLoggedIn => Some("未登录".to_string()),
            SourceFindResult::PageError(e) => Some(e.clone()),
            _ => None,
        };
        if let Some(h) = hint {
            failure = Some(truncate(&h, 120));
            break;
        }
    }
    let (status, reason) = if found_count > 0 {
        ("found".to_string(), String::new())
    } else if let Some(h) = failure {
        ("failed".to_string(), h)
    } else if results.is_empty() {
        (
            "failed".to_string(),
            "通道未返回结果（会话不可用或被取消）".to_string(),
        )
    } else {
        ("no_result".to_string(), String::new())
    };
    ChannelOutcome {
        platform: platform.to_string(),
        status,
        found_count,
        reason,
    }
}

/// 用实际入库条数校正终态。
///
/// 通道返回了货源、但相关性 / 利润闸门一条都没放行时，真实结果是「这个平台没有可用货源」。
/// 若仍记成 `found`，补齐任务会认为该平台已采过而永不重采。
pub fn mark_written(outcome: &mut ChannelOutcome, written: i64) {
    outcome.found_count = written;
    if written == 0 && outcome.status == "found" {
        outcome.status = "no_result".to_string();
        outcome.reason = "通道有返回，但候选均被相关性 / 利润闸门拒绝".to_string();
    }
}

/// 落库非致命：单条写入失败只告警，不影响商品与其货源入库。
pub async fn record(product_id: i64, task_id: i64, outcomes: &[ChannelOutcome]) {
    for o in outcomes {
        let row = SourceAttemptRow {
            product_id,
            task_id,
            platform: o.platform.clone(),
            status: o.status.clone(),
            found_count: o.found_count,
            reason: o.reason.clone(),
        };
        if let Err(e) = RusqliteSourceAttemptRepository::upsert(&row).await {
            log::warn!(
                "[货源] 商品 {} 记录 {} 通道终态失败: {}",
                product_id,
                o.platform,
                e
            );
        }
    }
}

fn truncate(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        return s.to_string();
    }
    let head: String = s.chars().take(n).collect();
    format!("{}...", head)
}
