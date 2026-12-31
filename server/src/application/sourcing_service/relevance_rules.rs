//! 基础硬规则层（永远执行，不依赖 AI）。
//!
//! O1（2026-11-15）：判据分成两类——
//! - **硬否决**（`reasons`）：品类冲突、耗材配件、价格量级，以及**同源可比**的
//!   重量/尺寸量级、同语言锚点零交集；命中即丢弃，不落库。
//! - **软降权**（`warnings`）：口径不可比时的重量/尺寸量级，以及**西里尔/俄语
//!   侧**型号锚点；只留痕放行，不改写二值结论。拉丁/英文侧锚点仍硬否决。
//!   任务 164 实测 1854/3596（51.6%）拒绝、
//!   真实不相关约 2%，主因正是把「整箱毛重 vs 单件净重」「俄语规格数字 vs
//!   中文型号数字」当成可比数据硬否决。
//!
//! 缺失字段一律跳过对应判据，不把「未知」当成「不匹配」。纯函数、无 IO，可直接单测。

use super::relevance_text as text;
use crate::domain::relevance::{RejectReason, RelevanceConfig, RelevanceContext, RelevanceOutcome};
use crate::source_collector::SourceProduct;

/// 明确的主件冲突不受可选的量级、相关性和 AI 开关影响。
pub(super) fn watch_conflict(
    title: &str,
    category: &str,
    sp: &SourceProduct,
) -> Option<RejectReason> {
    use selection_core::watch_match::{watch_mismatch, WatchMismatch};
    let selected = sp
        .skus
        .iter()
        .filter(|s| s.selected)
        .map(|s| s.spec.as_str());
    watch_mismatch(title, category, &sp.product_name, &sp.spec, selected).map(|reason| match reason
    {
        WatchMismatch::Accessory => RejectReason::WatchAccessory,
        WatchMismatch::ChildConnectivity => RejectReason::ChildWatchConnectivity,
    })
}

/// 基础层结论。把所有命中的拒因一次收齐，便于日志说明「差在哪个字段」。
pub fn evaluate_basic(
    ctx: &RelevanceContext,
    sp: &SourceProduct,
    cfg: &RelevanceConfig,
) -> RelevanceOutcome {
    if let Some(reason) = watch_conflict(&ctx.title, &ctx.category_name, sp) {
        return RelevanceOutcome::reject(reason);
    }
    if !cfg.enabled {
        return RelevanceOutcome::relevant();
    }
    let ozon_text = ctx.full_text();
    let source_text = rule_source_text(sp);
    let ozon_families = text::detect_families(&ozon_text);
    let source_families = text::detect_families(&source_text);

    let mut reasons = Vec::new();
    let mut warnings = Vec::new();
    collect_text_reasons(
        &ozon_text,
        &source_text,
        &ozon_families,
        &source_families,
        &mut reasons,
    );
    collect_magnitude_reasons(ctx, sp, cfg, &source_text, &mut reasons, &mut warnings);
    collect_anchor_reasons(
        &ozon_text,
        &source_text,
        &ozon_families,
        &source_families,
        &mut reasons,
        &mut warnings,
    );

    let verdict = if reasons.is_empty() {
        crate::domain::relevance::RelevanceVerdict::Relevant
    } else {
        crate::domain::relevance::RelevanceVerdict::Irrelevant
    };
    RelevanceOutcome {
        verdict,
        reasons,
        warnings,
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

/// 价格 / 重量 / 尺寸量级。
///
/// **价格量级改为单向**：只在「进货价远高于 Ozon 售价（必亏）」时否决。
/// 货源比 Ozon 便宜是选品追求的高利润，绝不该拦截；利润闸门（要求 ≥30%）已负责
/// 拦「进货价过高」。旧逻辑用 `ratio = max(a/b, b/a)` 对称比较，会把便宜 5 倍的
/// 优质货源误杀（实测 1688 同款 2.5 元 vs Ozon 13.32 元被拒，命中率仅 19%）。
/// 仅在 `0 < 进货价 > 售价 × limit` 时判 PriceMagnitude；任意一侧为 0（缺数据）
/// 则跳过，避免把缺价格的商品一刀切拒。
fn collect_magnitude_reasons(
    ctx: &RelevanceContext,
    sp: &SourceProduct,
    cfg: &RelevanceConfig,
    source_text: &str,
    reasons: &mut Vec<RejectReason>,
    warnings: &mut Vec<RejectReason>,
) {
    // 价格是「售价 vs 进货价」的同源可比量，始终硬否决（便宜的货源是选品目标）。
    if ctx.price_cny > 0.0 && sp.price > 0.0 && sp.price > ctx.price_cny * cfg.price_ratio_limit {
        reasons.push(RejectReason::PriceMagnitude);
    }
    // 货源标注整箱/整盒/多件装时，其重量与尺寸是整包毛重，与 Ozon 单件净重
    // 口径不可比。此时对称 5× ratio 必然命中却不能反证不同款（任务 164 实测
    // 重量量级拒因 565 次），改为软降权留痕。
    let bulk_pack = bulk_pack_marker(source_text);
    if text::ratio(ctx.weight_kg, sp.weight_kg) > cfg.weight_ratio_limit {
        if bulk_pack {
            warnings.push(RejectReason::WeightMagnitude);
        } else {
            reasons.push(RejectReason::WeightMagnitude);
        }
    }
    if max_size_ratio(ctx, sp) > cfg.size_ratio_limit {
        if bulk_pack {
            warnings.push(RejectReason::SizeMagnitude);
        } else {
            reasons.push(RejectReason::SizeMagnitude);
        }
    }
}

/// 货源文本是否明示「按整包/多件计量」。刻意不含「批发」——1688 标题几乎都有
/// 这个词，纳入会让重量/尺寸判据整体失效，反而抬高误收率（Go 硬门槛 ≤5%）。
/// 纯字符串匹配，不引正则，与本项目其它文本判据一致。
const BULK_PACK_MARKERS: &[&str] = &[
    "整箱", "整盒", "整包", "整件", "箱装", "盒装", "一箱", "一盒", "个装", "支装", "只装", "件装",
    "套装", "一打", "打装", "多件", "pcs", "PCS", "pack", "Pack", "шт",
];

pub(crate) fn bulk_pack_marker(source_text: &str) -> bool {
    BULK_PACK_MARKERS.iter().any(|m| source_text.contains(m))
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
///
/// 2026-11-12 修复：`CATEGORY_FAMILIES` 以中文为主，Ozon 标题绝大多数是俄语，
/// 于是「两侧都无品类证据」几乎恒成立，这个兜底判据对所有商品都生效；而俄语
/// 标题里的数字多是规格（50 м / 1 шт），中文货源里的数字是型号（250 / 902 /
/// 16pcs），跨语言零交集是常态。实测打火机图搜召回的前 10 条货源被 100% 误杀，
/// 1688 通道 0 条 → 商品不入库 → 采集任务列表看不到该商品。
///
/// O1（2026-11-15）：只有 **Ozon 侧为西里尔/俄语** 时，数字锚点才属「规格
/// （50 м / 1 шт）/ артикул 商品编号 vs 中文型号」的不可比口径，改软降权留痕。
/// 拉丁/英文标题（`cross_language()` 同样判为跨语言）里的数字仍有判别力，
/// 保留原硬否决，守住 `tests_relevance.rs` 的泛化负例与误收率 Go 硬门槛。
/// 同语言且锚点零交集同样硬否决。品类冲突 / 耗材配件 / 价格量级始终生效。
fn collect_anchor_reasons(
    ozon_text: &str,
    source_text: &str,
    ozon_families: &[&str],
    source_families: &[&str],
    reasons: &mut Vec<RejectReason>,
    warnings: &mut Vec<RejectReason>,
) {
    if !ozon_families.is_empty() || !source_families.is_empty() {
        return;
    }
    let ozon_anchors = text::numeric_anchors(ozon_text);
    let source_anchors = text::numeric_anchors(source_text);
    let cross = cross_language(ozon_text, source_text);
    // 2026-11-12 既有修复：跨语言且货源自带数字型号/规格时，数字串不同不反证不同款。
    if cross && !source_anchors.is_empty() {
        return;
    }
    let no_overlap =
        !ozon_anchors.is_empty() && text::anchor_coverage(&ozon_anchors, &source_anchors) == 0.0;
    if !no_overlap {
        return;
    }
    if cross && has_cyrillic(ozon_text) {
        warnings.push(RejectReason::AnchorMismatch);
    } else {
        reasons.push(RejectReason::AnchorMismatch);
    }
}

/// Ozon 标题是否含西里尔字符（俄语 / 乌克兰语等）。纯函数，不引正则。
fn has_cyrillic(s: &str) -> bool {
    s.chars().any(|c| ('\u{0400}'..='\u{04ff}').contains(&c))
}

/// 两侧主要字符集不同（一侧以汉字为主、另一侧以非汉字为主）视为跨语言。
/// 纯函数、不引正则；空白/数字/标点不计入，空文本按「无证据」处理。
fn cross_language(a: &str, b: &str) -> bool {
    fn han_ratio(s: &str) -> f64 {
        let mut han = 0usize;
        let mut letters = 0usize;
        for ch in s.chars() {
            if ch.is_whitespace() || ch.is_ascii_digit() || ch.is_ascii_punctuation() {
                continue;
            }
            letters += 1;
            if ('\u{4e00}'..='\u{9fff}').contains(&ch) {
                han += 1;
            }
        }
        if letters == 0 {
            return 0.0;
        }
        han as f64 / letters as f64
    }
    let (a_han, b_han) = (han_ratio(a), han_ratio(b));
    (a_han < 0.20 && b_han > 0.50) || (b_han < 0.20 && a_han > 0.50)
}

/// 规则层用的货源文本：标题、商品名、SKU 规格、描述。
fn rule_source_text(sp: &SourceProduct) -> String {
    let mut parts = vec![
        sp.spec.clone(),
        sp.product_name.clone(),
        sp.description.clone(),
    ];
    for sku in &sp.skus {
        parts.push(sku.spec.clone());
    }
    parts.join(" ")
}

#[cfg(test)]
#[path = "tests_relevance_rules.rs"]
mod tests_relevance_rules;
