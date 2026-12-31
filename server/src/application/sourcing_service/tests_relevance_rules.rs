//! `relevance_rules.rs` 的回归测试：跨语言标题不得被数字锚点误杀。
//!
//! 2026-11-12 故障：Ozon 标题多为俄语，`CATEGORY_FAMILIES` 以中文为主，
//! 于是「两侧都无品类证据」几乎恒成立，`AnchorMismatch` 兜底对所有商品生效；
//! 实测打火机图搜召回的前 10 条货源 100% 被拒 → 1688 通道 0 条 → 商品不入库。

use super::*;
use crate::domain::relevance::{RelevanceConfig, RelevanceContext};
use crate::source_collector::SourceProduct;

fn source_product(spec: &str) -> SourceProduct {
    SourceProduct {
        platform: "1688".into(),
        product_name: spec.into(),
        spec: spec.into(),
        image: String::new(),
        description: String::new(),
        images: Vec::new(),
        monthly_sales: 0,
        price: 0.0,
        stock: 0,
        moq: 1,
        link: String::new(),
        freight_price: 0.0,
        weight_kg: 0.0,
        length_cm: 0.0,
        width_cm: 0.0,
        height_cm: 0.0,
        shipping_time: String::new(),
        reference_images: Vec::new(),
        skus: Vec::new(),
    }
}

/// 俄语 Ozon 标题 + 中文货源，数字锚点零交集是常态，不得判「型号锚点」。
#[test]
fn test_cross_language_anchor_mismatch_not_rejected() {
    let ctx = RelevanceContext {
        title: "Зажигалка керосиновая ZORRO, артикул 1673671650".into(),
        ..Default::default()
    };
    let sp = source_product("ZORRO佐罗黄铜精雕金葫聚福款煤油打火机 902");
    let ozon_text = ctx.full_text();
    let source_text = format!("{} {}", sp.spec, sp.product_name);
    assert!(
        cross_language(&ozon_text, &source_text),
        "俄语/中文组合应被识别为跨语言"
    );
    let out = evaluate_basic(&ctx, &sp, &RelevanceConfig::default());
    assert!(
        !out.is_rejected(),
        "跨语言同款不得因数字锚点被误杀: {:?}",
        out.reasons
    );
}

/// 同语言（中文/中文）且锚点零交集仍必须拒绝，确保修复没有整体关掉判据。
#[test]
fn test_same_language_anchor_mismatch_still_rejected() {
    let ctx = RelevanceContext {
        title: "保温杯 500ml 型号 A100".into(),
        ..Default::default()
    };
    let sp = source_product("玻璃水杯 300ml 型号 B200");
    let source_text = format!("{} {}", sp.spec, sp.product_name);
    assert!(!cross_language(&ctx.full_text(), &source_text));
    let out = evaluate_basic(&ctx, &sp, &RelevanceConfig::default());
    assert!(out.is_rejected(), "同语言锚点零交集仍应拒绝");
    assert!(out.reasons.contains(&RejectReason::AnchorMismatch));
}

/// 有品类正证据时不走锚点兜底，避免修复影响原有品类冲突判定。
#[test]
fn test_category_positive_evidence_skips_anchor() {
    let ctx = RelevanceContext {
        title: "Зажигалка 1673671650".into(),
        category_name: "手机壳 保护套".into(),
        ..Default::default()
    };
    let sp = source_product("研磨液 抛光膏 B200");
    let out = evaluate_basic(&ctx, &sp, &RelevanceConfig::default());
    assert!(
        !out.reasons.contains(&RejectReason::AnchorMismatch),
        "有品类族命中时不该走锚点兜底: {:?}",
        out.reasons
    );
}

// ─────────────────────────────────────────────────────────────────────────────
// O1（2026-11-15）：「仅在同源可比时硬否决 + 其余软降权」的失败用例。
// 先红：当前 collect_magnitude_reasons / collect_anchor_reasons 一律硬否决，
// 整箱毛重与跨语言零锚点都会被误杀（任务 164 实测 565 / 477 / 222 次拒因）。
// 这三个用例只用现有 API，保证红灯阶段编译可通过、断言失败来自行为而非编译错误。
// ─────────────────────────────────────────────────────────────────────────────

/// 整箱 50 个装的毛重（2.5kg）与 Ozon 单件净重（0.05kg）口径不可比，
/// 对称 5× ratio 会算出 50× 并硬否决；正确行为是软降权放行。
#[test]
fn test_bulk_pack_weight_not_hard_rejected() {
    let ctx = RelevanceContext {
        title: "Зажигалка керосиновая ZORRO".into(),
        weight_kg: 0.05,
        ..Default::default()
    };
    let mut sp = source_product("ZORRO 煤油打火机 整箱 50 个装 批发");
    sp.weight_kg = 2.5;
    let out = evaluate_basic(&ctx, &sp, &RelevanceConfig::default());
    assert!(
        !out.is_rejected(),
        "整箱毛重与单件净重不可比，应软降权而非硬否决: {:?}",
        out.reasons
    );
    assert!(
        out.has_warning(RejectReason::WeightMagnitude),
        "口径不可比必须留下软降权痕迹，便于 A/B 归因: {:?}",
        out.warnings
    );
}

/// 跨语言（俄语 Ozon / 中文货源）且货源侧完全没有数字时，
/// 俄语规格数字与中文型号零交集是常态，不得据此硬否决。
#[test]
fn test_cross_language_no_source_anchor_not_hard_rejected() {
    let ctx = RelevanceContext {
        title: "Зажигалка ZORRO 902 артикул 1673671650".into(),
        ..Default::default()
    };
    let sp = source_product("煤油打火机 黄铜 复古 礼品");
    let out = evaluate_basic(&ctx, &sp, &RelevanceConfig::default());
    assert!(
        !out.is_rejected(),
        "跨语言且货源无数字锚点时不可硬否决: {:?}",
        out.reasons
    );
    assert!(
        out.has_warning(RejectReason::AnchorMismatch),
        "跨语言零锚点必须留下软降权痕迹: {:?}",
        out.warnings
    );
}

/// 守护：拉丁/英文 Ozon 标题 + 中文货源零锚点**仍硬否决**。
/// `cross_language()` 把英文也算跨语言，若把 O1 软降权扩大到所有跨语言，
/// 会打掉 `tests_relevance.rs` 的泛化负例并抬高误收率（Go 硬门槛 ≤5%）。
#[test]
fn test_latin_cross_language_zero_anchor_still_hard_rejected() {
    let ctx = RelevanceContext {
        title: "Mixer 700W 3L".into(),
        ..Default::default()
    };
    let sp = source_product("手工陶艺装饰品");
    let out = evaluate_basic(&ctx, &sp, &RelevanceConfig::default());
    assert!(
        out.is_rejected(),
        "拉丁侧锚点仍具判别力，不得整体放行: {:?}",
        out.reasons
    );
    assert!(out.reasons.contains(&RejectReason::AnchorMismatch));
    assert!(!out.has_warning(RejectReason::AnchorMismatch));
}

/// 回归守护：同语言、无整包标记、重量确实差 50× 时仍必须硬否决，
/// 防止 O1 把量级判据整体关掉导致劣品入库（Go 硬门槛误收率 ≤5%）。
#[test]
fn test_comparable_weight_mismatch_still_hard_rejected() {
    let ctx = RelevanceContext {
        title: "保温杯 500ml".into(),
        weight_kg: 0.05,
        ..Default::default()
    };
    let mut sp = source_product("玻璃水杯 300ml");
    sp.weight_kg = 2.5;
    let out = evaluate_basic(&ctx, &sp, &RelevanceConfig::default());
    assert!(
        out.reasons.contains(&RejectReason::WeightMagnitude),
        "同源可比的真实量级差仍应硬否决: {:?}",
        out.reasons
    );
}

#[test]
fn watch_accessory_is_removed_before_ranking_and_profit() {
    use crate::application::sourcing_service::{relevance, SourcingService};
    use crate::source_collector::SourceFindResult;
    let item = crate::collectors::RawOzonItem {
        title: "Смарт часы ULTRA".into(),
        ..Default::default()
    };
    let ctx = relevance::context_from_item(&item, 0.0);
    let mut strap = source_product("黑色");
    strap.product_name = "适配 ULTRA 智能手表硅胶表带".into();
    strap.price = 100.0;
    let mut watch = source_product("ULTRA 智能手表带蓝牙通话");
    watch.description = "另售替换表带".into();
    for enabled in [true, false] {
        let cfg = RelevanceConfig {
            enabled,
            ..Default::default()
        };
        let gate = relevance::SourceGate::new(ctx.clone(), cfg);
        assert_eq!(
            gate.reject_reason(&strap).as_deref(),
            Some("整表误配手表配件")
        );
        let kept = relevance::filter_results_sync(
            vec![
                SourceFindResult::Found(strap.clone()),
                SourceFindResult::Found(watch.clone()),
            ],
            &ctx,
            &cfg,
            &mut Vec::new(),
        );
        assert!(matches!(kept.as_slice(), [SourceFindResult::Found(sp)] if sp == &watch));
    }
    assert!(SourcingService::source_mismatch_reason(&item, &strap, 200.0).is_some());
    assert!(SourcingService::source_mismatch_reason(&item, &watch, 200.0).is_none());
}

#[test]
fn watch_only_checks_variants_used_for_pricing() {
    let ctx = RelevanceContext {
        category_name: "电子产品/智能手表".into(),
        ..Default::default()
    };
    let mut sp = source_product("运动智能手表");
    sp.skus.push(crate::domain::source::SourceSku {
        spec: "黑色双表带（钢带+硅胶表带）".into(),
        selected: true,
        ..Default::default()
    });
    sp.skus.push(crate::domain::source::SourceSku {
        spec: "仅表带不含主机".into(),
        ..Default::default()
    });
    assert!(!evaluate_basic(&ctx, &sp, &RelevanceConfig::default()).is_rejected());
    sp.skus[1].selected = true;
    assert!(evaluate_basic(&ctx, &sp, &RelevanceConfig::default()).is_rejected());
}
