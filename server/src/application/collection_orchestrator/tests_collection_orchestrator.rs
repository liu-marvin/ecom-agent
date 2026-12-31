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

/// 可配置阈值版本：生产链路用 source.scroll_no_new_limit（默认 15）。
#[test]
fn test_scroll_stop_reached_with_configurable_limit() {
    // limit=15：连续 5/10 轮无新增不应停，15 轮才停。
    assert!(!CollectionOrchestrator::scroll_stop_reached_with_limit(
        10, 50, 5, false, 10, 0, 15
    ));
    assert!(!CollectionOrchestrator::scroll_stop_reached_with_limit(
        10, 50, 14, false, 10, 0, 15
    ));
    assert!(CollectionOrchestrator::scroll_stop_reached_with_limit(
        10, 50, 15, false, 10, 0, 15
    ));
    // 入库达标仍优先停止，与阈值无关。
    assert!(CollectionOrchestrator::scroll_stop_reached_with_limit(
        10, 50, 0, false, 50, 0, 15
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
    assert!(CollectionOrchestrator::should_discard_for_monthly_sales(
        Some(0)
    ));
    assert!(!CollectionOrchestrator::should_discard_for_monthly_sales(
        Some(1)
    ));
    assert!(!CollectionOrchestrator::should_discard_for_monthly_sales(
        Some(100)
    ));
    assert!(!CollectionOrchestrator::should_discard_for_monthly_sales(
        None
    ));
}

/// 毛子面板三态判定：有值放行、没加载/没值丢弃、未检查兼容放行。
#[test]
fn test_decide_by_panel_three_states() {
    use crate::application::collection_orchestrator::orchestrator_core::{
        decide_by_panel, PanelDecision,
    };
    use crate::collectors::MaoziPanelState;

    // 面板已渲染 + 销量>0 → 正常入库
    assert_eq!(
        decide_by_panel(MaoziPanelState::Present, Some(6)),
        PanelDecision::Keep
    );
    // 面板已渲染 + 销量=0 → 本来没值，不放过
    assert_eq!(
        decide_by_panel(MaoziPanelState::Present, Some(0)),
        PanelDecision::DiscardNoValue
    );
    // 面板已渲染 + 无销量字段 → 本来没值，不放过
    assert_eq!(
        decide_by_panel(MaoziPanelState::Present, None),
        PanelDecision::DiscardNoValue
    );
    // 面板没加载（懒加载未就绪），无论销量 → 本轮不消费，下轮重采
    assert_eq!(
        decide_by_panel(MaoziPanelState::Absent, None),
        PanelDecision::DeferNotLoaded
    );
    assert_eq!(
        decide_by_panel(MaoziPanelState::Absent, Some(0)),
        PanelDecision::DeferNotLoaded
    );
    // 未走面板补全链路 → 向后兼容放行
    assert_eq!(
        decide_by_panel(MaoziPanelState::NotChecked, None),
        PanelDecision::KeepUnchecked
    );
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

/// 拼多多通道启用判定：EgoLite 下自动启用（与 1688 一致），Electron 下看配置开关。
#[test]
fn test_resolve_pdd_enabled() {
    use super::worker_setup::resolve_pdd_enabled;
    // EgoLite：无论配置开关如何，都启用（复用浏览器登录态）
    assert!(
        resolve_pdd_enabled(true, false),
        "EgoLite 下应自动启用拼多多"
    );
    assert!(
        resolve_pdd_enabled(true, true),
        "EgoLite + 配置开启也应启用"
    );
    // Electron：仅当配置开关开启时启用
    assert!(
        !resolve_pdd_enabled(false, false),
        "Electron 下配置关闭则禁用"
    );
    assert!(
        resolve_pdd_enabled(false, true),
        "Electron 下配置开启则启用"
    );
}

#[test]
fn test_resolve_source_channels_respects_preference() {
    use super::worker_setup::resolve_source_channels;
    assert_eq!(resolve_source_channels("both", true, true), (true, true));
    assert_eq!(resolve_source_channels("1688", true, true), (true, false));
    assert_eq!(resolve_source_channels("pdd", true, true), (false, true));
    assert_eq!(
        resolve_source_channels("pdd", true, false),
        (false, false),
        "拼多多偏好必须尊重 pdd_enabled，未启用时不得强行拉起通道"
    );
    assert_eq!(resolve_source_channels("1688", false, true), (false, false));
}

#[test]
fn test_resolve_effective_logistics_fallback_and_strict_block() {
    // 1) 任务级配置优先
    assert_eq!(
        CollectionOrchestrator::resolve_effective_logistics("ogl", "ogl_big", "custom", "auto"),
        Ok(("ogl".to_string(), "ogl_big".to_string()))
    );
    // 2) 任务级为空时回退系统全局默认
    assert_eq!(
        CollectionOrchestrator::resolve_effective_logistics("", "   ", "ogl", "auto"),
        Ok(("ogl".to_string(), "auto".to_string()))
    );
    // 3) 仅缺运输方式且全局也未配时直接拦截
    let err_missing_method =
        CollectionOrchestrator::resolve_effective_logistics("ogl", "", "ogl", "");
    assert!(
        err_missing_method
            .as_ref()
            .is_err_and(|m| m.contains("系统设置") && m.contains("默认物流商")),
        "缺失运输方式应直接拒绝：{err_missing_method:?}"
    );
    // 4) 均未配置时绝不自动兜底
    assert!(CollectionOrchestrator::resolve_effective_logistics("", "", "", "").is_err());
}

#[test]
fn test_is_renderer_hung_error_and_format_code_breakdown() {
    use super::worker_finalize::format_code_breakdown;

    assert!(CollectionOrchestrator::is_renderer_hung_error(
        "EgoLite 命令 scroll_once 失败: page.evaluate on Page p11 timed out after 15000ms ... renderer is probably hung."
    ));
    assert!(CollectionOrchestrator::is_renderer_hung_error(
        "Execution could not be confirmed stopped; Page still unresponsive"
    ));
    assert!(!CollectionOrchestrator::is_renderer_hung_error(
        "普通网络超时 timeout"
    ));

    let mut counts = std::collections::HashMap::new();
    counts.insert("deal_price_out_of_range".to_string(), 27);
    counts.insert("negative_monthly_turnover".to_string(), 169);
    counts.insert("red_ocean_sellers".to_string(), 17);
    assert_eq!(
        format_code_breakdown(&counts, 2),
        "negative_monthly_turnover=169, deal_price_out_of_range=27"
    );
    assert_eq!(
        format_code_breakdown(&std::collections::HashMap::new(), 3),
        "无"
    );
}

#[test]
fn test_dynamic_page_url_preserves_query_and_advances() {
    use super::orchestrator_run::{next_page_url, page_url_at, start_page_of};

    let base = "https://www.ozon.ru/highlight/tovary-iz-kitaya-935133/?currency_price=1200.000%3B8631.000&sorting=score";
    assert_eq!(start_page_of(base), 1);
    let p1 = page_url_at(base, 1);
    let p2 = next_page_url(&p1).expect("合法 URL 应能生成下一页");
    let p3 = next_page_url(&p2).expect("合法 URL 应能生成下一页");
    for (i, u) in [&p1, &p2, &p3].iter().enumerate() {
        let parsed = url::Url::parse(u).expect("分页 URL 应可解析");
        let pairs: std::collections::HashMap<String, String> = parsed
            .query_pairs()
            .map(|(k, v)| (k.into_owned(), v.into_owned()))
            .collect();
        assert_eq!(pairs.get("page"), Some(&(i + 1).to_string()));
        assert_eq!(pairs.get("sorting").map(String::as_str), Some("score"));
        assert_eq!(
            pairs.get("currency_price").map(String::as_str),
            Some("1200.000;8631.000")
        );
    }

    let with_page = format!("{}&page=3", base);
    assert_eq!(start_page_of(&with_page), 3);
    let p4 = next_page_url(&with_page).expect("显式 page 应能递增");
    assert!(p4.contains("page=4"));
    assert_eq!(start_page_of(&p4), 4);

    assert_eq!(page_url_at("not-a-url", 2), "not-a-url");
    assert_eq!(next_page_url("not-a-url"), None);
}

#[test]
fn test_seed_api_path_strips_page_and_keeps_filters() {
    use super::worker_setup::seed_api_path;

    let url = "https://www.ozon.ru/highlight/tovary-iz-kitaya-935133/?currency_price=1200.000%3B8631.000&sorting=score&page=5";
    let path = seed_api_path(url);
    assert!(path.starts_with("/highlight/tovary-iz-kitaya-935133/?"));
    assert!(!path.contains("page="));
    assert!(path.contains("sorting=score"));
    assert!(path.contains("currency_price=1200.000%3B8631.000"));
    assert_eq!(seed_api_path("not-a-url"), "not-a-url");
}

#[test]
fn test_api_interruption_reason_distinguishes_from_policy_rejection() {
    let reason = worker_finalize::format_api_interruption_reason(
        22,
        20,
        "page.evaluate timed out after 15000ms",
    );
    assert!(reason.contains("采集中断"));
    assert!(reason.contains("page.evaluate timed out after 15000ms"));
    assert!(reason.contains("并非策略门槛问题"));
    assert!(!reason.contains("均未达到策略包入库门槛"));
}

#[test]
fn test_is_control_handed_off_error_is_hard_stop() {
    let handed_off = "EgoLite 命令 scroll_wheel 失败: Control of this task space is with the user, either through task.handOff() or a takeover in the browser, so browser commands are paused.";
    assert!(CollectionOrchestrator::is_control_handed_off_error(
        handed_off
    ));
    assert!(!CollectionOrchestrator::is_renderer_hung_error(handed_off));
    assert!(!CollectionOrchestrator::is_control_handed_off_error(
        "page.evaluate timed out after 15000ms, renderer is probably hung"
    ));
}

#[test]
fn test_panel_diagnostic_reports_absent_widget_and_open_error() {
    let diag = serde_json::json!({
        "reason": "widget_absent",
        "widget_found": false,
        "text_len": 0,
        "lines": 0,
        "fields": 0,
        "sku": "",
        "attempts": 16,
        "poll_ms": 8000,
        "eval_error": "",
        "target_id": "target-1",
        "goto_seq": 2,
        "goto_elapsed_ms": 321,
        "url_mismatch": "true"
    });
    let text = worker_collect::format_panel_diagnostic(&diag, "page.goto timed out");
    assert!(text.contains("open_error=page.goto timed out"));
    assert!(text.contains("reason=widget_absent"));
    assert!(text.contains("attempts=16"));
    assert!(text.contains("poll_ms=8000"));
    assert!(text.contains("eval_error=-"));
    assert!(text.contains("target_id=target-1"));
    assert!(text.contains("goto_seq=2"));
    assert!(text.contains("goto_elapsed_ms=321"));
    assert!(text.contains("url_mismatch=true"));

    let empty = worker_collect::format_panel_diagnostic(&serde_json::Value::Null, "");
    assert!(empty.contains("open_error=- reason=-"));
}
