//! 货源相关性判定测试。
//!
//! 复现 2026-11-05 事故：Ozon「Bone Crusher 食物垃圾处理器」的图搜结果里
//! 混进了研磨液、实验室升降台、贴标胶机，且被当成货源入库并参与定价。
//! 结论是二值：相关放行 / 不相关直接丢弃。

use crate::application::sourcing_service::relevance::{
    context_from_item, filter_results_sync, filter_sources, source_text,
};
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

/// compact_text 供 LLM 直判用：含标题/类目/品牌，不含冗长 attributes。
#[test]
fn test_compact_text_excludes_attributes() {
    let ctx = RelevanceContext {
        title: "realme Наушники".to_string(),
        category_name: "Наушники".to_string(),
        brand: "realme".to_string(),
        attributes: "{\"很长\":\"一堆规格属性...\"}".to_string(),
        ..Default::default()
    };
    let compact = ctx.compact_text();
    assert!(compact.contains("realme"));
    assert!(compact.contains("Наушники"));
    assert!(!compact.contains("很长"), "attributes 不应进入精简文本");
    assert!(!compact.contains("规格属性"));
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
        (
            "小型实验室升降台加厚手动不锈钢支架铝氧化水平仪实验室升降台",
            15.54,
        ),
        (
            "得赛贴标胶标签玻璃瓶啤酒瓶酱菜瓶高速贴标自动贴标胶机1L",
            26997.00,
        ),
    ];
    for (title, price) in cases {
        let reason = rejected(&ctx, &source(title, price));
        assert!(!reason.is_empty(), "拒因必须可追溯：{title}");
    }
}

/// 真实同款：同品类族、共享型号与功率锚点，必须放行。
#[test]
fn test_relevance_accepts_same_item() {
    let sp = source(
        "Bone Crusher 食物垃圾处理器 520W 3500转 厨房厨余粉碎机",
        60.0,
    );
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

/// 价格量级改为单向：只拦「进货价远高于售价（必亏）」，便宜方向（高利润）放行。
#[test]
fn test_price_magnitude_only_rejects_overpriced_source() {
    let ctx = ozon_ctx();
    let base = "食物垃圾处理器 520W 3500转 厨余粉碎机";
    // 进货价高于售价 6 倍 → 必亏 → 拒
    rejected(&ctx, &source(base, ctx.price_cny * 6.0));
    // 进货价低于售价 6 倍（高利润）→ 放行，不被价格量级误杀
    let cheap6 = evaluate_basic(
        &ctx,
        &source(base, ctx.price_cny / 6.0),
        &RelevanceConfig::default(),
    );
    assert_eq!(
        cheap6.verdict,
        RelevanceVerdict::Relevant,
        "便宜 6 倍是高利润，不得按价格量级误杀 | 原因={}",
        cheap6.reason_text()
    );
    // 便宜 4 倍也放行
    let out = evaluate_basic(
        &ctx,
        &source(base, ctx.price_cny / 4.0),
        &RelevanceConfig::default(),
    );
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
    assert_eq!(
        out.verdict,
        RelevanceVerdict::Relevant,
        "缺价不得误杀 | 原因={}",
        out.reason_text()
    );
}

/// 同一套规则对 1688 与拼多多通用，不按 platform 分支。
#[test]
fn test_same_rule_for_both_platforms() {
    let ctx = ozon_ctx();
    let mut a = source("食物垃圾处理器 520W 3500转 厨余粉碎机", 60.0);
    a.platform = "1688".to_string();
    let mut b = a.clone();
    b.platform = "pdd".to_string();
    assert_eq!(
        evaluate_basic(&ctx, &a, &RelevanceConfig::default()),
        evaluate_basic(&ctx, &b, &RelevanceConfig::default())
    );
    assert_eq!(
        evaluate_basic(&ctx, &a, &RelevanceConfig::default()).verdict,
        RelevanceVerdict::Relevant
    );
}

/// 闸门：不相关直接丢弃，非 Found 状态原样保留，日志留拒因。
#[test]
fn test_filter_results_drops_irrelevant_sources() {
    let ctx = ozon_ctx();
    let cfg = RelevanceConfig::default();
    let results = vec![
        SourceFindResult::Found(source("研磨机光亮剂磁力抛光机金属抛光清洗剂", 4.0)),
        SourceFindResult::Found(source(
            "Bone Crusher 食物垃圾处理器 520W 3500转 厨余粉碎机",
            60.0,
        )),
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
        stock: Some(1),
        selected: false,
    });
    assert!(
        source_text(&sp).contains("520W"),
        "SKU 规格必须参与锚点比对"
    );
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
    assert!(
        (ctx.price_cny - 246.3).abs() < 0.01,
        "实际={}",
        ctx.price_cny
    );
}

/// AI 信号全部不可用时，不得误杀基础层已放行的货源（降级不中断采集）。
#[tokio::test]
async fn test_ai_failure_falls_back_to_basic_verdict() {
    let ctx = ozon_ctx();
    let cfg = RelevanceConfig::default();
    let results = vec![SourceFindResult::Found(source(
        "食物垃圾处理器 520W 3500转 厨余粉碎机",
        60.0,
    ))];
    let mut logs = Vec::new();
    let kept = filter_sources(results, &ctx, &cfg, true, None, &mut logs).await;
    assert_eq!(kept.len(), 1, "AI 不可用时应保留基础层结论，而非清空货源");
}

// ---------------------------------------------------------------------------
// AI 层纯函数
// ---------------------------------------------------------------------------

use crate::application::sourcing_service::relevance_ai::{
    cosine, embedding_at, has_han, parse_json_object,
};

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

#[test]
fn test_signals_never_include_fingerprint() {
    use crate::application::sourcing_service::relevance_ai::signals;
    // 即便用户旧配置显式把 fingerprint=true，废弃信号也不得被挂载。
    let cfg = crate::domain::relevance::RelevanceConfig {
        ai_signals: crate::domain::relevance::AiSignalFlags {
            fingerprint: true,
            ..Default::default()
        },
        ..Default::default()
    };
    let names: Vec<&str> = signals(&cfg).iter().map(|s| s.name()).collect();
    assert!(
        !names.contains(&"fingerprint"),
        "fingerprint 已废弃，signals() 不得挂载，实际={:?}",
        names
    );
    assert!(names.contains(&"llm_direct"), "llm_direct 应仍挂载");
    assert!(names.contains(&"anchor"), "anchor 应仍挂载（软信号）");
}

// ---------------------------------------------------------------------------
// AI 交叉否决聚合（保守策略：≥N 个高置信信号才否决）
// ---------------------------------------------------------------------------

#[cfg(test)]
mod ai_vote_tests {
    use crate::application::sourcing_service::relevance_ai::{
        aggregate_verdicts, SignalStrength, SignalVerdict,
    };
    use crate::domain::relevance::RejectReason;

    fn verdict(name: &'static str, strength: SignalStrength) -> SignalVerdict {
        SignalVerdict {
            name,
            reason: RejectReason::AiDirectReject,
            strength,
        }
    }

    #[test]
    fn test_aggregate_single_hard_vote_passes() {
        let (reject, warnings) =
            aggregate_verdicts(vec![verdict("llm_direct", SignalStrength::Hard)], 2);
        assert!(reject.is_none(), "1 票 Hard 未达阈值 2，应放行");
        assert!(warnings.is_empty(), "Hard 票不进 warnings");
    }

    #[test]
    fn test_aggregate_two_hard_votes_rejects() {
        let (reject, _) = aggregate_verdicts(
            vec![
                verdict("llm_direct", SignalStrength::Hard),
                verdict("embedding", SignalStrength::Hard),
            ],
            2,
        );
        assert!(reject.is_some(), "2 票 Hard 达阈值，应否决");
        assert_eq!(reject.unwrap(), RejectReason::AiDirectReject);
    }

    #[test]
    fn test_aggregate_soft_votes_never_reject() {
        let (reject, warnings) = aggregate_verdicts(
            vec![
                verdict("anchor", SignalStrength::Soft),
                verdict("anchor2", SignalStrength::Soft),
                verdict("anchor3", SignalStrength::Soft),
            ],
            2,
        );
        assert!(reject.is_none(), "再多的 Soft 票也不能否决");
        assert_eq!(warnings.len(), 3, "Soft 票全部留痕");
    }

    #[test]
    fn test_aggregate_hard_plus_soft_not_enough() {
        let (reject, warnings) = aggregate_verdicts(
            vec![
                verdict("llm_direct", SignalStrength::Hard),
                verdict("anchor", SignalStrength::Soft),
            ],
            2,
        );
        assert!(reject.is_none(), "1 Hard + 1 Soft 未达 2 票 Hard，应放行");
        assert_eq!(warnings.len(), 1, "仅 Soft 票留痕");
    }

    #[test]
    fn test_aggregate_threshold_one_rejects_single() {
        let (reject, _) = aggregate_verdicts(vec![verdict("llm_direct", SignalStrength::Hard)], 1);
        assert!(reject.is_some(), "阈值 1 时单票 Hard 即可否决");
    }

    #[test]
    fn test_default_config_single_vote_reject() {
        use crate::domain::relevance::{AiSignalFlags, RelevanceConfig};
        let cfg = RelevanceConfig::default();
        assert_eq!(
            cfg.ai_vote_reject_threshold, 1,
            "默认交叉否决门槛应为 1（单票否决）"
        );
        assert!(!cfg.ai_signals.fingerprint, "fingerprint 默认应关闭");
        assert!(cfg.ai_signals.llm_direct, "llm_direct 默认开启（高置信）");
        assert!(
            AiSignalFlags::default().sku_select,
            "AI 选价在 AI 采集中默认启用"
        );
    }
}

#[cfg(test)]
mod ai_sku_pick_tests {
    use crate::application::sourcing_service::relevance_ai::should_ai_pick_sku;
    use crate::domain::source::SourceSku;
    use crate::source_collector::SourceProduct;

    fn sku(spec: &str, price: f64) -> SourceSku {
        SourceSku {
            spec: spec.to_string(),
            price,
            moq: 1,
            stock: Some(1),
            selected: false,
        }
    }

    #[test]
    fn test_should_ai_pick_sku_big_price_gap() {
        let sp = SourceProduct {
            skus: vec![
                sku("F11D 打印机", 161.10),
                sku("打印纸", 26.10),
                sku("F12D 打印机", 233.10),
            ],
            ..Default::default()
        };
        assert!(should_ai_pick_sku(&sp), "价格差异 >2 倍应触发 AI 选价");
    }

    #[test]
    fn test_should_ai_pick_sku_small_price_gap() {
        let sp = SourceProduct {
            skus: vec![sku("红色", 100.0), sku("蓝色", 110.0)],
            ..Default::default()
        };
        assert!(!should_ai_pick_sku(&sp), "价格接近无需 AI，省调用");
    }

    #[test]
    fn test_should_ai_pick_sku_single_or_empty() {
        let mut sp = SourceProduct::default();
        assert!(!should_ai_pick_sku(&sp), "无 SKU 不触发");
        sp.skus = vec![sku("唯一规格", 100.0)];
        assert!(!should_ai_pick_sku(&sp), "单 SKU 不触发");
    }
}
