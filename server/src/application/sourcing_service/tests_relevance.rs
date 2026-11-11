//! 货源相关性判定测试。
//!
//! 复现 2026-11-05 事故：Ozon「Bone Crusher 食物垃圾处理器」的图搜结果里
//! 混进了研磨液、实验室升降台、贴标胶机，且被当成货源入库并参与定价。
//! 结论是二值：相关放行 / 不相关直接丢弃。

use crate::application::sourcing_service::relevance::{context_from_item, filter_results_sync, filter_sources, source_text};
use crate::application::sourcing_service::relevance_rules::evaluate_basic;
use crate::domain::relevance::{RelevanceConfig, RelevanceContext, RelevanceVerdict};
use crate::source_collector::{SourceFindResult, SourceProduct};

fn ozon_ctx() -> RelevanceContext {
    RelevanceContext {
        title: "Bone Crusher 食物垃圾处理器 520 瓦特 3500 转/分钟".to_string(),
        category_name: "Кухонные измельчители".to_string(),
        brand: "Bone Crusher".to_string(),
        price_cny: 246.0,
        weight_kg: 4.5,
        ..Default::default()
    }
}

fn source(title: &str, price: f64) -> SourceProduct {
    SourceProduct {
        spec: title.to_string(),
        product_name: title.to_string(),
        price,
        ..Default::default()
    }
}

fn rejected(ctx: &RelevanceContext, sp: &SourceProduct) -> String {
    let out = evaluate_basic(ctx, sp, &RelevanceConfig::default());
    assert_eq!(
        out.verdict,
        RelevanceVerdict::Irrelevant,
        "应判不相关：{} | 实际={:?} 原因={}",
        sp.spec,
        out.verdict,
        out.reason_text()
    );
    out.reason_text()
}

/// 截图里三条真实错配货源，必须全部判不相关。
#[test]
fn test_relevance_rejects_screenshot_mismatches() {
    let ctx = ozon_ctx();
    let cases = [
        ("研磨机光亮剂磁力抛光机金属抛光除油清洗剂去毛刺研磨液", 4.00),
        ("小型实验室升降台加厚手动不锈钢支架铝氧化水平仪实验室升降台", 15.54),
        ("得赛贴标胶标签玻璃瓶啤酒瓶酱菜瓶高速贴标自动贴标胶机1L", 26997.00),
    ];
    for (title, price) in cases {
        let reason = rejected(&ctx, &source(title, price));
        assert!(!reason.is_empty(), "拒因必须可追溯：{title}");
    }
}

/// 真实同款：同品类族、共享型号与功率锚点，必须放行。
#[test]
fn test_relevance_accepts_same_item() {
    let sp = source("Bone Crusher 食物垃圾处理器 520W 3500转 厨房厨余粉碎机", 60.0);
    let out = evaluate_basic(&ozon_ctx(), &sp, &RelevanceConfig::default());
    assert_eq!(
        out.verdict,
        RelevanceVerdict::Relevant,
        "同款必须放行 | 原因={}",
        out.reason_text()
    );
}

/// 不依赖品类词典的泛化负例：两侧都未命中品类族，也要靠锚点判掉。
#[test]
fn test_relevance_rejects_unrelated_without_category_lexicon() {
    let ctx = RelevanceContext {
        title: "Mixer 700W 3L".to_string(),
        ..Default::default()
    };
    rejected(&ctx, &source("手工陶艺装饰品", 20.0));
}

/// 俄文标题（跨语言）不得被基础层粗暴丢弃。
#[test]
fn test_relevance_handles_cyrillic_title() {
    let ctx = RelevanceContext {
        title: "Измельчитель пищевых отходов Bone Crusher 520 Вт".to_string(),
        ..Default::default()
    };
    let sp = source("食物垃圾处理器 520W 厨房", 60.0);
    let out = evaluate_basic(&ctx, &sp, &RelevanceConfig::default());
    assert_eq!(
        out.verdict,
        RelevanceVerdict::Relevant,
        "跨语言标题不应被误杀 | 原因={}",
        out.reason_text()
    );
}

/// 双向 5 倍价差：贵 6 倍、便宜 6 倍都要拦，差 4 倍不拦。
#[test]
fn test_price_magnitude_is_bidirectional() {
    let ctx = ozon_ctx();
    let base = "食物垃圾处理器 520W 3500转 厨余粉碎机";
    rejected(&ctx, &source(base, ctx.price_cny / 6.0));
    rejected(&ctx, &source(base, ctx.price_cny * 6.0));
    let out = evaluate_basic(&ctx, &source(base, ctx.price_cny / 4.0), &RelevanceConfig::default());
    assert_eq!(
        out.verdict,
        RelevanceVerdict::Relevant,
        "4 倍价差属正常跨境加价，不得误杀 | 原因={}",
        out.reason_text()
    );
}

/// 价格未知时跳过该判据，不因缺数据误杀。
#[test]
fn test_missing_price_skips_price_rule() {
    let ctx = RelevanceContext {
        title: "食物垃圾处理器 520W".to_string(),
        ..Default::default()
    };
    let sp = source("食物垃圾处理器 520W 厨余粉碎机", 0.01);
    let out = evaluate_basic(&ctx, &sp, &RelevanceConfig::default());
    assert_eq!(out.verdict, RelevanceVerdict::Relevant, "缺价不得误杀 | 原因={}", out.reason_text());
}

/// 同一套规则对 1688 与拼多多通用，不按 platform 分支。
#[test]
fn test_same_rule_for_both_platforms() {
    let ctx = ozon_ctx();
    let mut a = source("食物垃圾处理器 520W 3500转 厨余粉碎机", 60.0);
    a.platform = "1688".to_string();
    let mut b = a.clone();
    b.platform = "pdd".to_string();
    assert_eq!(evaluate_basic(&ctx, &a, &RelevanceConfig::default()), evaluate_basic(&ctx, &b, &RelevanceConfig::default()));
    assert_eq!(evaluate_basic(&ctx, &a, &RelevanceConfig::default()).verdict, RelevanceVerdict::Relevant);
}

/// 闸门：不相关直接丢弃，非 Found 状态原样保留，日志留拒因。
#[test]
fn test_filter_results_drops_irrelevant_sources() {
    let ctx = ozon_ctx();
    let cfg = RelevanceConfig::default();
    let results = vec![
        SourceFindResult::Found(source("研磨机光亮剂磁力抛光机金属抛光清洗剂", 4.0)),
        SourceFindResult::Found(source("Bone Crusher 食物垃圾处理器 520W 3500转 厨余粉碎机", 60.0)),
        SourceFindResult::ImageSearchNoResult,
    ];
    let mut logs = Vec::new();
    let kept = filter_results_sync(results, &ctx, &cfg, &mut logs);
    assert_eq!(kept.len(), 2, "只保留相关货源与状态结果");
    assert!(matches!(kept[0], SourceFindResult::Found(_)));
    assert!(matches!(kept[1], SourceFindResult::ImageSearchNoResult));
    assert!(logs.iter().any(|l| l.contains("相关性")), "拒因必须进日志");
}

/// 判定文本要包含 SKU 规格（型号/尺寸常在 SKU 里，而不在标题里）。
#[test]
fn test_source_text_includes_skus() {
    let mut sp = source("食物垃圾处理器", 60.0);
    sp.skus.push(crate::domain::source::SourceSku {
        spec: "520W 3500转".to_string(),
        price: 60.0,
        moq: 1,
    });
    assert!(source_text(&sp).contains("520W"), "SKU 规格必须参与锚点比对");
}

/// 从 RawOzonItem 组装上下文时，采集价（卢布）要按汇率折成人民币。
#[test]
fn test_context_from_item_converts_rub_to_cny() {
    let item = crate::collectors::RawOzonItem {
        title: "食物垃圾处理器".to_string(),
        price: 3000.0,
        ..Default::default()
    };
    let ctx = context_from_item(&item, 0.0821);
    assert!((ctx.price_cny - 246.3).abs() < 0.01, "实际={}", ctx.price_cny);
}

/// AI 信号全部不可用时，不得误杀基础层已放行的货源（降级不中断采集）。
#[tokio::test]
async fn test_ai_failure_falls_back_to_basic_verdict() {
    let ctx = ozon_ctx();
    let cfg = RelevanceConfig::default();
    let results = vec![SourceFindResult::Found(source("食物垃圾处理器 520W 3500转 厨余粉碎机", 60.0))];
    let mut logs = Vec::new();
    let kept = filter_sources(results, &ctx, &cfg, true, None, &mut logs).await;
    assert_eq!(kept.len(), 1, "AI 不可用时应保留基础层结论，而非清空货源");
}

// ---------------------------------------------------------------------------
// AI 层纯函数
// ---------------------------------------------------------------------------

use crate::application::sourcing_service::relevance_ai::{cosine, embedding_at, has_han, parse_json_object};

#[test]
fn test_has_han() {
    assert!(has_han("食物垃圾处理器"));
    assert!(has_han("Bone Crusher 垃圾处理器"));
    assert!(!has_han("Измельчитель пищевых отходов"));
    assert!(!has_han(""));
}

#[test]
fn test_parse_json_object_tolerates_fences_and_noise() {
    assert_eq!(
        parse_json_object("{\"verdict\":\"different\"}").unwrap()["verdict"],
        "different"
    );
    assert_eq!(
        parse_json_object("```json\n{\"verdict\":\"same\"}\n```").unwrap()["verdict"],
        "same"
    );
    assert_eq!(
        parse_json_object("分析结果如下：\n{\"verdict\":\"unsure\"}\n完毕").unwrap()["verdict"],
        "unsure"
    );
    assert!(parse_json_object("无法判断").is_none());
    assert!(parse_json_object("[1,2,3]").is_none());
}

#[test]
fn test_cosine() {
    assert!((cosine(&[1.0, 0.0], &[1.0, 0.0]) - 1.0).abs() < 1e-9);
    assert!(cosine(&[1.0, 0.0], &[0.0, 1.0]).abs() < 1e-9);
    assert_eq!(cosine(&[], &[1.0]), 0.0);
    assert_eq!(cosine(&[1.0, 2.0], &[1.0]), 0.0);
}

#[test]
fn test_embedding_at() {
    let resp = serde_json::json!({
        "data": [
            {"embedding": [1.0, 2.0, 3.0]},
            {"embedding": [1.0, 2.0, 3.0]}
        ]
    });
    assert_eq!(embedding_at(&resp, 0).unwrap().len(), 3);
    assert!(embedding_at(&resp, 2).is_none());
    assert!(embedding_at(&serde_json::json!({"data": []}), 0).is_none());
}

