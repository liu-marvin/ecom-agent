//! 货源相关性闸门：三处入库链路统一调用。
//!
//! 二值裁决：基础硬规则命中即丢弃；`enable_ai=true` 时再跑 AI 信号层，
//! 指纹关键词包含是必要条件。AI 不可用则保留基础层结论，绝不中断采集。

use std::sync::Arc;

use crate::collectors;
use crate::domain::relevance::{RejectReason, RelevanceConfig, RelevanceContext, RelevanceOutcome};
use crate::source_collector::{SourceFindResult, SourceProduct};

use super::relevance_ai::{self, AiRuntime};
use super::relevance_rules::evaluate_basic;
use super::relevance_text as text;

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
pub(crate) fn stored_context(product: &serde_json::Value, rate: f64) -> RelevanceContext {
    let mut ctx = RelevanceContext::from_product_row(product, rate);
    ctx.title = super::unit_quote::stored_target(product, &ctx.title);
    ctx
}

pub fn context_from_item(item: &collectors::RawOzonItem, rate: f64) -> RelevanceContext {
    let mut images = item.images.clone();
    if images.is_empty() && !item.image.is_empty() {
        images.push(item.image.clone());
    }
    RelevanceContext {
        title: super::unit_quote::item_target(item),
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
    variant: Option<String>,
    pub(crate) recall: Option<super::variant_recall::Recall>,
}

impl SourceGate {
    pub fn new(ctx: RelevanceContext, cfg: RelevanceConfig) -> Self {
        SourceGate { ctx, cfg, variant: None, recall: None }
    }

    pub(super) fn for_variant(mut self,spec:&str)->Self {
        self.variant=Some(spec.trim().to_string());
        self
    }

    pub(crate) fn search_terms(&self)->Option<(String,String)> {
        self.variant.as_ref()?;
        let title = self.ctx.title.to_lowercase();
        let model = title.split(|c:char| !c.is_ascii_alphanumeric()).find(|s| {
            (2..=18).contains(&s.len()) && s.starts_with(|c:char|c.is_ascii_alphabetic())
                && s.contains(|c:char|c.is_ascii_digit()) && !s.starts_with("ip")
        });
        let brand = self.ctx.brand.trim();
        let anchor = model.or_else(|| {
            (brand.len()>=2 && brand.len()<=35 && !matches!(brand.to_lowercase().as_str(),"no brand"|"none"|"other") &&
                brand.chars().all(|c| c.is_ascii_alphanumeric() || c=='-')).then_some(brand)
        })?;
        let category=if title.contains("часы") || title.contains("watch") {"智能手表"}
            else if title.contains("приставк") || title.contains("консол") {"掌机"} else {""};
        Some((anchor.to_ascii_lowercase(),format!("{anchor} {category}").trim().to_string()))
    }

    pub(crate) fn queries(&self) -> Vec<(String,String)> {
        let mut terms: Vec<_> = self.search_terms().into_iter().collect();
        if let Some(plan) = &self.recall {
            terms.extend(plan.terms.clone());
        }
        terms
    }

    /// 基础硬规则判定。返回 `Some(拒因文本)` 表示否决，`None` 表示放行。
    ///
    /// O1：口径不可比的量级/锚点不再进 `reasons`，改由 `warnings` 留痕放行，
    /// 这里补一行日志让软降权在运行期可观测（不带 `[定价]`/`[pricing]` 前缀）。
    pub fn reject_reason(&self, sp: &SourceProduct) -> Option<String> {
        let mut bound = sp.clone();
        let check = super::unit_quote::bind(&self.ctx.title, &self.ctx.brand, &mut bound);
        let out = evaluate_basic(&self.ctx, &bound, &self.cfg);
        if !out.warnings.is_empty() {
            let warnings = out
                .warnings
                .iter()
                .map(|r| r.as_str())
                .collect::<Vec<_>>()
                .join("；");
            let spec: String = sp.spec.chars().take(60).collect();
            log::info!(
                "[相关性闸门][软降权] 口径不可比，放行留痕 | 原因={} | 标题={}",
                warnings,
                spec
            );
        }
        if out.is_rejected() {
            Some(out.reason_text())
        } else {
            if let Err(reason)=check { return Some(format!("单件采购：{reason}")); }
            if let Some(spec)=&self.variant {
                let selected=bound.skus.iter().find(|s|s.selected).map(|s|s.spec.as_str()).unwrap_or(&bound.spec);
                if !selection_core::unit_quote::verified_variant(spec,selected) {
                    return Some("未验证同规格，继续搜索".into())
                }
            }
            None
        }
    }

    /// O5：结果页卡片粗预筛，在发详情请求之前砍掉「注定被拒」的访问。
    ///
    /// 只保留两类**同源可比**的硬判据（与 O1 的规则层同源）：
    /// ① 卡片价 > Ozon 售价 × 倍数（必亏，价格是售价/进货价同量纲）；
    /// ② 两侧都命中品类族且无交集。
    /// 中文卡片标题与俄语 Ozon 标题 token 零重合是常态，**绝不做文本相似度否决**，
    /// 否则会重演任务 164 的 51.6% 系统性误杀。返回 `None` 一律进详情页。
    pub fn prescreen_card(&self, title: &str, price: f64) -> Option<String> {
        if !self.cfg.enabled {
            return None;
        }
        if price > 0.0
            && self.ctx.price_cny > 0.0
            && price > self.ctx.price_cny * self.cfg.price_ratio_limit
        {
            return Some("价格量级".to_string());
        }
        let ozon_families = text::detect_families(&self.ctx.full_text());
        let card_families = text::detect_families(title);
        if text::family_conflict(&ozon_families, &card_families) {
            return Some("品类冲突".to_string());
        }
        None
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
    let ctx = stored_context(product, crate::exchange::current_rate());
    let enable_ai = task
        .get("enable_ai")
        .map(|v| {
            v.as_i64()
                .map(|n| n != 0)
                .or_else(|| v.as_bool())
                .unwrap_or(false)
        })
        .unwrap_or(false);
    let runtime = if enable_ai && cfg.enabled {
        AiRuntime::load().await.map(Arc::new)
    } else {
        None
    };
    let mut logs = Vec::new();
    let results = super::unit_quote::filter(results, &ctx, &mut logs);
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
    if !crate::ai::is_llm_enabled_live().await {
        logs.push(format!(
            "[{}] [相关性] LLM 请求总开关已关闭，跳过相关性 AI 校验与 AI 选价，沿用基础规则结果",
            crate::application::now_str()
        ));
        return basic_kept;
    }
    let mut kept = Vec::with_capacity(basic_kept.len());
    for res in basic_kept {
        match res {
            SourceFindResult::Found(mut sp) => {
                let text = source_text(&sp);
                let outcome = relevance_ai::refine(runtime.as_deref(), ctx, &sp, &text, cfg).await;
                if let Some(r) = outcome.reject {
                    // 高置信否决：多个独立信号都判"不同款"才走到这里。
                    log_reject(logs, &RelevanceOutcome::reject(r), &sp.spec);
                    continue;
                }
                // Soft 信号只留痕放行：合入 warnings 供上游观测，不丢弃货源。
                if !outcome.warnings.is_empty() {
                    let names: Vec<&str> = outcome.warnings.iter().map(|v| v.name).collect();
                    logs.push(format!(
                        "[{}] [相关性][AI] 放行（软信号未达否决阈值）：{} | {}",
                        crate::application::now_str(),
                        names.join(","),
                        sp.spec
                    ));
                }
                // AI 语义选主 SKU（AI 采集默认启用）：从全部 SKU 里识别商家故意设置的
                // 低价引流款，用主商品规格价算利润。普通采集（enable_ai=false）不会进入
                // 这个分支，保持原有规则选价逻辑。仅价格差异明显的货源才调 AI，省成本。
                // 已绑定的单件报价不可由模型切换为别的规格。
                if !sp.skus.iter().any(|s| s.selected)
                    && cfg.ai_signals.sku_select
                    && relevance_ai::should_ai_pick_sku(&sp)
                {
                    let old_price = sp.price;
                    if let Some(pick) =
                        relevance_ai::pick_primary_sku(ctx, &sp, runtime.as_deref()).await
                    {
                        let idx = pick.index;
                        for (i, sku) in sp.skus.iter_mut().enumerate() {
                            sku.selected = i == idx;
                        }
                        // AI 换规格后必须复核，否则可能重新选中低价表带。
                        if let Some(reason) = super::relevance_rules::watch_conflict(
                            &ctx.title,
                            &ctx.category_name,
                            &sp,
                        ) {
                            log_reject(logs, &RelevanceOutcome::reject(reason), &sp.skus[idx].spec);
                            continue;
                        }
                        sp.price = sp.skus[idx].price;
                        sp.moq = sp.skus[idx].moq;
                        logs.push(format!(
                            "[{}] [相关性][AI选价] 规则价 {:.2} → AI价 {:.2} | SKU={} | 理由={}",
                            crate::application::now_str(),
                            old_price,
                            sp.price,
                            sp.skus[idx].spec,
                            truncate_log(&pick.reason, 80)
                        ));
                    } else {
                        logs.push(format!(
                            "[{}] [相关性][AI选价] AI 判定失败/降级，沿用规则价 {:.2}",
                            crate::application::now_str(),
                            sp.price
                        ));
                    }
                }
                kept.push(SourceFindResult::Found(sp));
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
            SourceFindResult::Found(sp) => {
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

/// 按字符截断日志文本（中文按 char 计，避免日志被模型长理由撑爆）。
fn truncate_log(text: &str, max_chars: usize) -> String {
    let s = text.trim();
    if s.chars().count() <= max_chars {
        return s.to_string();
    }
    let head: String = s.chars().take(max_chars).collect();
    format!("{}…", head)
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
