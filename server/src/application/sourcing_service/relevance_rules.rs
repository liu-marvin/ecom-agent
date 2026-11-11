//! 基础硬规则层（永远执行，不依赖 AI）。
//!
//! 一路命中即判不相关：品类硬门、耗材配件、价格/重量/尺寸量级、型号尺寸锚点。
//! 缺失字段一律跳过对应判据，不把「未知」当成「不匹配」。纯函数、无 IO，可直接单测。

use super::relevance_text as text;
use crate::domain::relevance::{RejectReason, RelevanceConfig, RelevanceContext, RelevanceOutcome};
use crate::source_collector::SourceProduct;

/// 基础层结论。把所有命中的拒因一次收齐，便于日志说明「差在哪个字段」。
pub fn evaluate_basic(
    ctx: &RelevanceContext,
    sp: &SourceProduct,
    cfg: &RelevanceConfig,
) -> RelevanceOutcome {
    let ozon_text = ctx.full_text();
    let source_text = rule_source_text(sp);
    let ozon_families = text::detect_families(&ozon_text);
    let source_families = text::detect_families(&source_text);

    let mut reasons = Vec::new();
    collect_text_reasons(&ozon_text, &source_text, &ozon_families, &source_families, &mut reasons);
    collect_magnitude_reasons(ctx, sp, cfg, &mut reasons);
    collect_anchor_reasons(&ozon_text, &source_text, &ozon_families, &source_families, &mut reasons);

    if reasons.is_empty() {
        RelevanceOutcome::relevant()
    } else {
        RelevanceOutcome {
            verdict: crate::domain::relevance::RelevanceVerdict::Irrelevant,
            reasons,
        }
    }
}

/// 品类硬门 + 耗材配件。
fn collect_text_reasons(
    ozon_text: &str,
    source_text: &str,
    ozon_families: &[&str],
    source_families: &[&str],
    reasons: &mut Vec<RejectReason>,
) {
    if text::family_conflict(ozon_families, source_families) {
        reasons.push(RejectReason::CategoryConflict);
    }
    let same_family = ozon_families.iter().any(|f| source_families.contains(f));
    if !same_family && text::consumable_hits(source_text).len() >= 2 {
        reasons.push(RejectReason::ConsumableOrAccessory);
    }
    let _ = ozon_text;
}

/// 价格 / 重量 / 尺寸量级。价格是双向 5 倍（贵太多与便宜太多都算可疑）。
fn collect_magnitude_reasons(
    ctx: &RelevanceContext,
    sp: &SourceProduct,
    cfg: &RelevanceConfig,
    reasons: &mut Vec<RejectReason>,
) {
    if text::ratio(ctx.price_cny, sp.price) > cfg.price_ratio_limit {
        reasons.push(RejectReason::PriceMagnitude);
    }
    if text::ratio(ctx.weight_kg, sp.weight_kg) > cfg.weight_ratio_limit {
        reasons.push(RejectReason::WeightMagnitude);
    }
    if max_size_ratio(ctx, sp) > cfg.size_ratio_limit {
        reasons.push(RejectReason::SizeMagnitude);
    }
}

/// 三边逐对比，取最大偏差；任一维缺失只影响该维，不连带跳过其它维。
fn max_size_ratio(ctx: &RelevanceContext, sp: &SourceProduct) -> f64 {
    [
        (ctx.length_cm, sp.length_cm),
        (ctx.width_cm, sp.width_cm),
        (ctx.height_cm, sp.height_cm),
    ]
    .iter()
    .map(|(a, b)| text::ratio(*a, *b))
    .fold(0.0, f64::max)
}

/// 型号/尺寸锚点兜底：两侧都没有品类正证据，且 Ozon 的显著数字锚点一个都没对上。
/// 有品类交集时不做此判据——同款不同规格（不同功率/尺寸）是常见的，不能误杀。
fn collect_anchor_reasons(
    ozon_text: &str,
    source_text: &str,
    ozon_families: &[&str],
    source_families: &[&str],
    reasons: &mut Vec<RejectReason>,
) {
    if !ozon_families.is_empty() || !source_families.is_empty() {
        return;
    }
    let ozon_anchors = text::numeric_anchors(ozon_text);
    let source_anchors = text::numeric_anchors(source_text);
    if !ozon_anchors.is_empty()
        && text::anchor_coverage(&ozon_anchors, &source_anchors) == 0.0
    {
        reasons.push(RejectReason::AnchorMismatch);
    }
}

/// 规则层用的货源文本：标题、商品名、SKU 规格、描述。
fn rule_source_text(sp: &SourceProduct) -> String {
    let mut parts = vec![sp.spec.clone(), sp.product_name.clone(), sp.description.clone()];
    for sku in &sp.skus {
        parts.push(sku.spec.clone());
    }
    parts.join(" ")
}
