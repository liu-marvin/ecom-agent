//! 货源相关性闸门：三处入库链路统一调用。
//!
//! 二值裁决：基础硬规则命中即丢弃；`enable_ai=true` 时再跑 AI 信号层，
//! 指纹关键词包含是必要条件。AI 不可用则保留基础层结论，绝不中断采集。

use std::sync::Arc;

use crate::collectors;
use crate::domain::relevance::{RelevanceConfig, RelevanceContext, RelevanceOutcome, RejectReason};
use crate::source_collector::{SourceFindResult, SourceProduct};

use super::relevance_ai::{self, AiRuntime};
use super::relevance_rules::evaluate_basic;

/// 货源侧参与判定的文本：标题 + 商品名 + SKU 规格。
/// 型号/尺寸常只出现在 SKU 行，漏掉会把真同款判成不匹配。
pub fn source_text(sp: &SourceProduct) -> String {
    let mut parts = vec![sp.spec.clone(), sp.product_name.clone()];
    for sku in &sp.skus {
        parts.push(sku.spec.clone());
    }
    parts.join(" ")
}

/// 从主采集链路的 Ozon 商品组装上下文。`rate` 为 1₽ = rate ¥，<=0 时价格按未知处理。
pub fn context_from_item(item: &collectors::RawOzonItem, rate: f64) -> RelevanceContext {
    let mut images = item.images.clone();
    if images.is_empty() && !item.image.is_empty() {
        images.push(item.image.clone());
    }
    RelevanceContext {
        title: item.title.clone(),
        category_name: item.category_name.clone(),
        brand: item.brand.clone(),
        price_cny: if rate > 0.0 { item.price * rate } else { 0.0 },
        weight_kg: item.weight_kg,
        length_cm: item.length_cm,
        width_cm: item.width_cm,
        height_cm: item.height_cm,
        images,
        ..Default::default()
    }
}

/// 基础规则闸门的同步快照，传给采集器做逐条早停：
/// 每抽出一条详情即判定，攒够目标条数合格货源就停，不把全部候选详情页都抓完。
/// AI 信号是异步的，无法进采集循环，仍在采集完成后由 [`filter_sources`] 兜底。
#[derive(Clone)]
pub struct SourceGate {
    ctx: RelevanceContext,
    cfg: RelevanceConfig,
}

impl SourceGate {
    pub fn new(ctx: RelevanceContext, cfg: RelevanceConfig) -> Self {
        SourceGate { ctx, cfg }
    }

    /// 基础硬规则判定。返回 `Some(拒因文本)` 表示否决，`None` 表示放行。
    pub fn reject_reason(&self, sp: &SourceProduct) -> Option<String> {
        if !self.cfg.enabled {
            return None;
        }
        let out = super::relevance_rules::evaluate_basic(&self.ctx, sp, &self.cfg);
        if out.is_rejected() {
            Some(out.reason_text())
        } else {
            None
        }
    }
}

/// 同步闸门：只跑基础硬规则。供非 AI 路径与单测使用。
pub fn filter_results_sync(
    results: Vec<SourceFindResult>,
    ctx: &RelevanceContext,
    cfg: &RelevanceConfig,
    logs: &mut Vec<String>,
) -> Vec<SourceFindResult> {
    let (kept, _) = filter_basic(results, ctx, cfg, logs);
    kept
}

/// 延迟补源 / 手工添加货源的闸门：从 `collected_products` 行组装上下文。
/// 这两条链路没有 `RawOzonItem`，但规则本身完全一致，不另写一套。
pub async fn filter_for_product_row(
    results: Vec<SourceFindResult>,
    product: &serde_json::Value,
    task: &serde_json::Value,
    top_x: usize,
) -> Vec<SourceFindResult> {
    let cfg = crate::config::relevance_config();
    if !cfg.enabled {
        return super::find::take_top_sources(results, top_x);
    }
    let ctx = RelevanceContext::from_product_row(product, crate::exchange::current_rate());
    let enable_ai = task
        .get("enable_ai")
        .map(|v| {
            v.as_i64()
                .map(|n| n != 0)
                .or_else(|| v.as_bool())
                .unwrap_or(false)
        })
        .unwrap_or(false);
    let runtime = if enable_ai {
        AiRuntime::load().await.map(Arc::new)
    } else {
        None
    };
    let mut logs = Vec::new();
    let kept = filter_sources(results, &ctx, &cfg, enable_ai, runtime, &mut logs).await;
    for line in &logs {
        log::info!("{}", line);
    }
    super::find::take_top_sources(kept, top_x)
}

/// 闸门总入口。AI 运行期依赖由调用方按任务装配一次，避免每条货源重读配置。
pub async fn filter_sources(
    results: Vec<SourceFindResult>,
    ctx: &RelevanceContext,
    cfg: &RelevanceConfig,
    enable_ai: bool,
    runtime: Option<Arc<AiRuntime>>,
    logs: &mut Vec<String>,
) -> Vec<SourceFindResult> {
    let (basic_kept, _) = filter_basic(results, ctx, cfg, logs);
    if !enable_ai || !cfg.enabled {
        return basic_kept;
    }
    let mut kept = Vec::with_capacity(basic_kept.len());
    for res in basic_kept {
        match res {
            SourceFindResult::Found(sp) => {
                let text = source_text(&sp);
                let reason = relevance_ai::refine(runtime.as_deref(), ctx, &sp, &text, cfg).await;
                match reason {
                    Some(r) => log_reject(logs, &RelevanceOutcome::reject(r), &sp.spec),
                    None => kept.push(SourceFindResult::Found(sp)),
                }
            }
            other => kept.push(other),
        }
    }
    kept
}

/// 基础层过滤。返回保留结果与「因价格量级被拦」条数，供日志重点排查。
fn filter_basic(
    results: Vec<SourceFindResult>,
    ctx: &RelevanceContext,
    cfg: &RelevanceConfig,
    logs: &mut Vec<String>,
) -> (Vec<SourceFindResult>, usize) {
    let mut kept = Vec::with_capacity(results.len());
    let mut price_rejects = 0usize;
    for res in results {
        match res {
            SourceFindResult::Found(sp) if cfg.enabled => {
                let out = evaluate_basic(ctx, &sp, cfg);
                if out.is_rejected() {
                    price_rejects += count_reason(&out, RejectReason::PriceMagnitude);
                    log_reject(logs, &out, &sp.spec);
                } else {
                    kept.push(SourceFindResult::Found(sp));
                }
            }
            other => kept.push(other),
        }
    }
    if price_rejects > 0 {
        logs.push(format!(
            "[{}] [相关性][重点排查] 因价差超过 {:.0} 倍被拦 {} 条，请核对图搜质量与币种折算",
            crate::application::now_str(),
            cfg.price_ratio_limit,
            price_rejects
        ));
    }
    (kept, price_rejects)
}

fn count_reason(out: &RelevanceOutcome, reason: RejectReason) -> usize {
    usize::from(out.reasons.contains(&reason))
}

fn log_reject(logs: &mut Vec<String>, out: &RelevanceOutcome, title: &str) {
    let reason = out.reason_text();
    logs.push(format!(
        "[{}] [相关性] 丢弃不相关货源：{} | 原因={}",
        crate::application::now_str(),
        title,
        reason
    ));
    log::info!("[相关性] 丢弃不相关货源: {} | {}", title, reason);
}
