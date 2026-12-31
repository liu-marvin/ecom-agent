//! `electron_source_collector.rs` 中反爬降速 / 分诊逻辑的行为回归。
//!
//! 只测纯函数：冷却用进程级静态状态，跨测试共享会互相污染，不在此断言。

use super::*;
use crate::application::sourcing_service::relevance::SourceGate;
use crate::domain::relevance::{RelevanceConfig, RelevanceContext};
use crate::source_collector::SourceProduct;

/// 判定标记必须与 `shared/js/extract_detail.js` 的 reject 文案保持一致：
/// 标错会让风控页退化成普通抽取失败，本轮继续撞请求、越撞越深。
#[test]
fn test_is_ali_blocked_error_matches_probe_marker() {
    assert!(is_ali_blocked_error("1688 反爬拦截页：访问被拒绝"));
    // 真实链路：ElectronDriver::source_extract_detail 会给 error 套一层前缀。
    assert!(is_ali_blocked_error(
        "source_extract_detail 失败: 1688 反爬拦截页：访问被拒绝"
    ));
    assert!(is_ali_blocked_error("共享脚本内部错误: 访问被拒绝"));
    assert!(!is_ali_blocked_error("Electron 方法执行失败: (-3) loading"));
    assert!(!is_ali_blocked_error("等待 Electron 响应超时（30s）"));
    assert!(!is_ali_blocked_error("详情页未提取到商品主图"));
}

/// 与拼多多同构：目标间隔必须落在 [配置下界, 下界 + 3s) 抖动带内，
/// 等间隔请求本身就是机器人特征，抖动不能去掉。
#[test]
fn test_ali_detail_interval_stays_in_jitter_band() {
    let min = Duration::from_millis(crate::config::source_detail_interval_ms());
    let upper = min + Duration::from_millis(ALI_DETAIL_INTERVAL_SPAN_MS);
    for _ in 0..200 {
        let d = ali_detail_interval();
        assert!(d >= min, "目标间隔 {:?} 低于配置下界 {:?}", d, min);
        assert!(d < upper, "目标间隔 {:?} 越过抖动上界 {:?}", d, upper);
    }
}

/// 补差等待：首条不等、慢导航不叠加、已耗时超标直接归零。
/// 这是「提速后反而变慢」的核心修复 —— 旧版无条件 sleep 3~7s 会与
/// 1.3~2.9s 的导航叠加成 10s+ 长尾。
#[test]
fn test_ali_detail_wait_compensates_elapsed_and_never_stacks() {
    assert_eq!(
        ali_detail_wait(None),
        Duration::ZERO,
        "首条之前的图搜结果页导航已耗时数秒，不应再等"
    );

    let upper = Duration::from_millis(crate::config::source_detail_interval_ms())
        + Duration::from_millis(ALI_DETAIL_INTERVAL_SPAN_MS);
    let just_now = std::time::Instant::now();
    let w = ali_detail_wait(Some(just_now));
    assert!(
        w > Duration::ZERO && w < upper,
        "刚请求完应补一段随机等待: {:?}",
        w
    );

    let long_ago = std::time::Instant::now()
        .checked_sub(Duration::from_secs(30))
        .unwrap();
    assert_eq!(
        ali_detail_wait(Some(long_ago)),
        Duration::ZERO,
        "上一条已耗时超过目标间隔时不得再叠加等待"
    );
}

// ─────────────────────────────────────────────────────────────────────────────
// O5（2026-11-15）：空壳快速失败与结果页卡片粗预筛。
// ─────────────────────────────────────────────────────────────────────────────

/// 只有「完全无商务字段」才快速失败；缺重量但有价格/尺寸一律放行，
/// 避免把「缺失即 NULL」误当成「不匹配」（任务 164 的 51.6% 误杀正是此型）。
#[test]
fn test_empty_shell_reason_only_rejects_fieldless_source() {
    let mut sp = SourceProduct::default();
    assert!(empty_shell_reason(&sp).is_some(), "完全空壳应快速失败");

    sp.price = 3.5;
    assert!(
        empty_shell_reason(&sp).is_none(),
        "有价格即放行，重量=0 属字段缺失而非空壳"
    );

    sp.price = 0.0;
    sp.length_cm = 10.0;
    assert!(
        empty_shell_reason(&sp).is_none(),
        "无价格但有尺寸仍是可判定的有效货源"
    );
}

/// 卡片预筛只认同源可比证据：价格量级（售价 vs 进货价）与两侧都命中且冲突的
/// 品类族。跨语言 token 零重合、字段缺失一律放行，防止重演系统性误杀。
#[test]
fn test_prescreen_card_rejects_only_comparable_evidence() {
    let ctx = RelevanceContext {
        title: "手机壳 保护套".into(),
        price_cny: 10.0,
        ..Default::default()
    };
    let gate = SourceGate::new(ctx, RelevanceConfig::default());

    assert_eq!(
        gate.prescreen_card("手机壳 批发", 100.0).as_deref(),
        Some("价格量级"),
        "进货价 100 > 售价 10 × 5 倍，必亏，同源可比应跳过详情页"
    );
    assert_eq!(
        gate.prescreen_card("研磨液 抛光膏", 1.0).as_deref(),
        Some("品类冲突"),
        "两侧都命中品类族且无交集才可硬否决"
    );
    assert_eq!(
        gate.prescreen_card("煤油打火机 复古 礼品", 1.0),
        None,
        "无品类正证据时不得凭文本差异否决"
    );
    assert_eq!(
        gate.prescreen_card("", 0.0),
        None,
        "卡片字段缺失一律放行，不把未知当不匹配"
    );
}

#[test]
fn search_verification_is_not_an_empty_result() {
    assert!(needs_verification("验证码拦截", ""));
    assert!(needs_verification("", "https://s.1688.com/selloffer/offer_search.htm/_____tmd_____/verify"));
    assert!(!needs_verification("批发_供应_阿里巴巴", "https://s.1688.com/selloffer/offer_search.htm"));
}
