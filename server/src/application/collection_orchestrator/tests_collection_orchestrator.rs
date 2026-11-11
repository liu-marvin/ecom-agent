//! `collection_orchestrator.rs` 中 `mod tests` 的测试代码。
//!
//! 从生产文件抽出，避免实现与测试混排；模块内 `use super::*;` 指向原生产模块，
//! 语义与抽出前一致。

use super::*;
use crate::source_collector::{SourceFindResult, SourceProduct};
use std::time::Duration;

/// 滚动停止条件单测（G3）：入库数≥target / 连续5次无新增唯一 SKU，任一即停。
#[test]
fn test_scroll_stop_reached() {
    // 入库数已达目标 → 停
    assert!(CollectionOrchestrator::scroll_stop_reached(
        50, 50, 0, false, 50, 0
    ));
    assert!(CollectionOrchestrator::scroll_stop_reached(
        60, 50, 0, false, 60, 0
    ));
    // 入库数未达目标且未触底、连续新增不足 → 不停
    assert!(!CollectionOrchestrator::scroll_stop_reached(
        10, 50, 0, false, 10, 0
    ));
    assert!(!CollectionOrchestrator::scroll_stop_reached(
        10, 50, 2, false, 10, 0
    ));
    // 连续 5 次无新增唯一 SKU → 停（无论是否触底）
    assert!(CollectionOrchestrator::scroll_stop_reached(
        10, 50, 5, true, 10, 0
    ));
    assert!(CollectionOrchestrator::scroll_stop_reached(
        10, 50, 5, false, 10, 0
    ));
    // 触底但连续无新增不足5次 → 不停
    assert!(!CollectionOrchestrator::scroll_stop_reached(
        10, 50, 3, true, 10, 0
    ));
    // 边界：恰好连续 4 次无新增不应停
    assert!(!CollectionOrchestrator::scroll_stop_reached(
        10, 50, 4, true, 10, 0
    ));
    assert!(!CollectionOrchestrator::scroll_stop_reached(
        10, 50, 4, false, 10, 0
    ));
    // 滚动连续 3 次未触发内容变化 → 停
    assert!(CollectionOrchestrator::scroll_stop_reached(
        10, 50, 0, false, 10, 3
    ));
}

/// 滚动主循环停止语义的序列模拟：候选数随轮次增长，某轮后不再新增。
/// 期望：连续 5 轮无新增后停。
#[test]
fn test_scroll_loop_simulation() {
    // 每轮新增候选数序列（模拟懒加载逐步加载，随后枯竭）
    let deltas = [5usize, 5, 5, 0, 0, 0, 0, 0];
    let target = 100usize;
    let mut candidates = 0usize;
    let mut no_new_streak = 0usize;
    let mut stopped = false;
    let inserted = 5i64; // 模拟已入库数量
    for d in deltas {
        candidates += d;
        if d == 0 {
            no_new_streak += 1;
        } else {
            no_new_streak = 0;
        }
        // 模拟触底：连续无新增 3 次后假设触底
        let bottom = no_new_streak >= 3;
        if CollectionOrchestrator::scroll_stop_reached(
            candidates,
            target,
            no_new_streak,
            bottom,
            inserted,
            0,
        ) {
            stopped = true;
            break;
        }
    }
    assert!(stopped, "应在连续 5 次无新增后停止");
    // 第 8 个 delta(=0) 时 no_new_streak=5 → 停，candidates=15
    assert_eq!(candidates, 15);
}

/// 滚动停止序列（G3）：一上来真实容器就触底（bottom=true）→ 连续5次无新增唯一 SKU 后停。
#[test]
fn test_scroll_loop_bottom_immediately() {
    let target = 50usize;
    let candidates = 8usize; // 初始已渲染的卡片
    let mut no_new_streak = 0usize;
    let mut rounds = 0usize;
    let mut stopped = false;
    let inserted = 5i64; // 模拟已入库数量
    for _ in 0..10 {
        rounds += 1;
        no_new_streak += 1; // 已到底，本轮无新增
        if CollectionOrchestrator::scroll_stop_reached(
            candidates,
            target,
            no_new_streak,
            true,
            inserted,
            0,
        ) {
            stopped = true;
            break;
        }
    }
    assert!(stopped, "真实触底且连续5次无新增应停止");
    assert_eq!(rounds, 5, "需要连续5次无新增才停止");
    assert_eq!(candidates, 8, "初始卡片应被保留");
}

/// 滚动停止序列（G3）：入库数达到 target 立即停。
#[test]
fn test_scroll_loop_reach_target() {
    let deltas = [10usize, 10, 10, 10]; // 累计 40
    let target = 20usize;
    let mut candidates = 0usize;
    let mut no_new_streak = 0usize;
    let mut stopped = false;
    let mut inserted = 0i64;
    for d in deltas {
        candidates += d;
        // 模拟入库：每轮新增的候选中有部分入库
        inserted += (d / 2) as i64;
        if d == 0 {
            no_new_streak += 1;
        } else {
            no_new_streak = 0;
        }
        if CollectionOrchestrator::scroll_stop_reached(
            candidates,
            target,
            no_new_streak,
            false,
            inserted,
            0,
        ) {
            stopped = true;
            break;
        }
    }
    assert!(stopped, "入库数达到 target 应停止");
    // 第 4 轮后 inserted = 5+5+5+5 = 20 >= 20 (target)
    assert_eq!(inserted, 20, "入库数应达到目标");
}

/// 最终任务状态判定回归（严过关 / 选品任务「立刻 done 但 0 入库」bug）：
/// 抽成纯函数 decide_final_status，覆盖「用户停止 / 0 入库 / 部分成功」三条主路径。
#[test]
fn test_decide_final_status() {
    // 核心回归：后台确实执行了，但因无目标 URL / 无 1688 cookie / 商品全被过滤等原因
    // 最终 0 个商品入库，且非用户停止 → 必须 failed（旧逻辑误判为 done）。
    assert_eq!(
        CollectionOrchestrator::decide_final_status(false, 0, false),
        "failed",
        "入库数为 0 且未停止 → 应判 failed（核心回归，旧逻辑误判 done）"
    );
    // saw_candidates=true 不影响状态判定，0 入库仍 failed。
    assert_eq!(
        CollectionOrchestrator::decide_final_status(false, 0, true),
        "failed",
        "即便见过商品候选，0 入库仍应 failed"
    );

    // 用户显式停止（无论是否入库）→ stopped，优先级最高。
    assert_eq!(
        CollectionOrchestrator::decide_final_status(true, 0, false),
        "stopped",
        "用户停止且 0 入库 → 应判 stopped"
    );
    assert_eq!(
        CollectionOrchestrator::decide_final_status(true, 5, true),
        "stopped",
        "用户停止且已入库 → 应判 stopped"
    );

    // 真正执行并至少入库 1 个商品 → done（含部分失败的部分成功场景）。
    assert_eq!(
        CollectionOrchestrator::decide_final_status(false, 1, true),
        "done",
        "已入库 ≥1 个商品 → 应判 done"
    );
    assert_eq!(
        CollectionOrchestrator::decide_final_status(false, 42, true),
        "done",
        "多商品入库 → 应判 done"
    );
}

/// SourceFindStats 计数 + 汇总（P0-2 差异指标）。
#[test]
fn test_source_find_stats() {
    let mut s = SourceFindStats::default();
    s.record(&SourceFindResult::Found(SourceProduct {
        platform: "1688".to_string(),
        product_name: String::new(),
        spec: String::new(),
        image: String::new(),
        description: String::new(),
        images: vec![],
        monthly_sales: 0,
        price: 1.0,
        stock: 0,
        moq: 0,
        link: String::new(),
        freight_price: 0.0,
        weight_kg: 0.0,
        length_cm: 0.0,
        width_cm: 0.0,
        height_cm: 0.0,
        shipping_time: String::new(),
        reference_images: vec![],
        skus: vec![],
    }));
    s.record(&SourceFindResult::Ali1688NotLoggedIn);
    s.record(&SourceFindResult::ImageSearchNoResult);
    s.record(&SourceFindResult::NoMainImage);
    let summary = s.summary("1688");
    assert!(summary.contains("[1688] 货源统计"));
    assert!(summary.contains("命中1"));
    assert!(summary.contains("未登录1"));
    assert!(summary.contains("图搜无同款1"));
    assert!(summary.contains("无主图1"));
}

#[test]
fn test_missing_monthly_sales_is_not_zero() {
    assert!(!CollectionOrchestrator::should_discard_for_monthly_sales(
        None
    ));
    assert!(CollectionOrchestrator::should_discard_for_monthly_sales(
        Some(0)
    ));
    assert!(!CollectionOrchestrator::should_discard_for_monthly_sales(
        Some(1)
    ));
}

#[test]
fn test_restart_backoff_is_bounded() {
    assert_eq!(
        CollectionOrchestrator::restart_backoff(1),
        Duration::from_secs(1)
    );
    assert_eq!(
        CollectionOrchestrator::restart_backoff(2),
        Duration::from_secs(2)
    );
    assert_eq!(
        CollectionOrchestrator::restart_backoff(3),
        Duration::from_secs(4)
    );
    assert_eq!(
        CollectionOrchestrator::restart_backoff(99),
        Duration::from_secs(4)
    );
}

/// 提取失败不应被当成「无新增」：连续 5 次失败也不能靠 no_new_streak 触发停止。
#[test]
fn test_next_no_new_streak_ignores_failed_round() {
    assert_eq!(CollectionOrchestrator::next_no_new_streak(0, 0, false), 1);
    assert_eq!(CollectionOrchestrator::next_no_new_streak(4, 0, false), 5);
    assert_eq!(CollectionOrchestrator::next_no_new_streak(4, 3, false), 0);
    // 失败轮保持原值，不累计
    assert_eq!(CollectionOrchestrator::next_no_new_streak(4, 0, true), 4);
    assert_eq!(CollectionOrchestrator::next_no_new_streak(0, 0, true), 0);
}

#[test]
fn test_checkpoint_round_trip() {
    let checkpoint = CollectionCheckpoint {
        url_index: 2,
        seen_skus: vec![101, 202],
    };
    let encoded = serde_json::to_string(&checkpoint).unwrap();
    let decoded: CollectionCheckpoint = serde_json::from_str(&encoded).unwrap();
    assert_eq!(decoded, checkpoint);
}

/// 月销量=0 视为无销量信号应丢弃；>0 或缺失均保留（缺失不误杀）。
#[test]
fn test_should_discard_for_monthly_sales() {
    assert!(CollectionOrchestrator::should_discard_for_monthly_sales(Some(0)));
    assert!(!CollectionOrchestrator::should_discard_for_monthly_sales(Some(1)));
    assert!(!CollectionOrchestrator::should_discard_for_monthly_sales(Some(100)));
    assert!(!CollectionOrchestrator::should_discard_for_monthly_sales(None));
}

/// 任务启动时某通道会话打开失败，不能让整批商品永久缺这个平台；
/// 每 SKU 前允许按冷却重建（None = 从未尝试过）。
#[test]
fn test_channel_retry_cooldown() {
    let cooldown = Duration::from_secs(60);
    assert!(
        CollectionWorker::should_retry_channel(None, cooldown),
        "从未尝试过应立即重建"
    );
    assert!(
        !CollectionWorker::should_retry_channel(Some(Duration::from_secs(5)), cooldown),
        "冷却期内不得反复开窗"
    );
    assert!(
        CollectionWorker::should_retry_channel(Some(Duration::from_secs(61)), cooldown),
        "冷却结束后应允许再次重建"
    );
}
