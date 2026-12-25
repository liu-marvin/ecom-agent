//! 拦截记录完整构造与落库（强类型仓储 + 蓝海评分 + <2KB 紧凑快照 + 最佳货源留档）。

use std::sync::Arc;

use chrono::Utc;
use platform_spi::{Currency, Decimal, ExecutionContext, Money, PlatformId};
use rust_decimal::prelude::FromPrimitive;
use selection_core::{BlueOceanScorer, GateStage, RejectionRecord, ScoreInput, SelectionPolicy};
use selection_store::SqliteSelectionRejectionRepository;
use serde_json::{json, Value};

use crate::adapters::ozon_russia::OzonMaoziTranslator;
use crate::application::sourcing_service::find_v2::PostGateRejection;
use crate::collectors::RawOzonItem;
use crate::source_collector::SourceProduct;

/// 搜前拦截落库入参（收敛多参数，避免超过函数参数上限）。
pub struct PreGateRejectionInfo<'a> {
    pub task: &'a Value,
    pub item: &'a RawOzonItem,
    pub policy: &'a SelectionPolicy,
    pub rate: f64,
    pub deal_price_rub: Option<f64>,
    pub deal_price_cny: Option<f64>,
    pub deal_price_source: &'a str,
    pub zero_be_cny: Option<f64>,
    pub intl_shipping_cny: Option<f64>,
    pub reject_code: &'a str,
    pub reject_reason: &'a str,
}

struct RecordBuildArgs<'a> {
    task: &'a Value,
    item: &'a RawOzonItem,
    policy: &'a SelectionPolicy,
    rate: f64,
    stage: GateStage,
    reject_code: &'a str,
    reject_reason: &'a str,
    deal_price_rub: Option<f64>,
    deal_price_cny: Option<f64>,
    deal_price_source: &'a str,
    breakeven_price_cny: Option<f64>,
    expected_margin: Option<f64>,
    hypothetical_margin: Option<f64>,
    intl_shipping_cny: Option<f64>,
    purchase_cost_missing: bool,
    best_sources: &'a [SourceProduct],
}

pub(super) async fn record_pre_gate(
    repo: Arc<SqliteSelectionRejectionRepository>,
    ctx: &ExecutionContext,
    info: &PreGateRejectionInfo<'_>,
) -> Result<i64, String> {
    let args = RecordBuildArgs {
        task: info.task,
        item: info.item,
        policy: info.policy,
        rate: info.rate,
        stage: GateStage::PreSource,
        reject_code: info.reject_code,
        reject_reason: info.reject_reason,
        deal_price_rub: info.deal_price_rub,
        deal_price_cny: info.deal_price_cny,
        deal_price_source: info.deal_price_source,
        breakeven_price_cny: info.zero_be_cny,
        expected_margin: None,
        hypothetical_margin: None,
        intl_shipping_cny: info.intl_shipping_cny,
        purchase_cost_missing: true,
        best_sources: &[],
    };
    let record = build_rejection_record(ctx, &args);
    upsert_blocking(repo, ctx.clone(), record).await
}

pub(super) async fn record_post_gate(
    repo: Arc<SqliteSelectionRejectionRepository>,
    ctx: &ExecutionContext,
    task: &Value,
    item: &RawOzonItem,
    policy: &SelectionPolicy,
    rate: f64,
    rejection: &PostGateRejection,
) -> Result<i64, String> {
    let args = RecordBuildArgs {
        task,
        item,
        policy,
        rate,
        stage: GateStage::PostSource,
        reject_code: &rejection.reject_code,
        reject_reason: &rejection.reject_reason,
        deal_price_rub: rejection.deal_price_rub,
        deal_price_cny: rejection.deal_price_cny,
        deal_price_source: &rejection.deal_price_source,
        breakeven_price_cny: rejection.breakeven_price_cny,
        expected_margin: rejection.expected_margin_at_deal,
        hypothetical_margin: rejection.hypothetical_margin,
        intl_shipping_cny: rejection.intl_shipping_cny,
        purchase_cost_missing: false,
        best_sources: &rejection.best_sources,
    };
    let record = build_rejection_record(ctx, &args);
    upsert_blocking(repo, ctx.clone(), record).await
}

async fn upsert_blocking(
    repo: Arc<SqliteSelectionRejectionRepository>,
    ctx: ExecutionContext,
    record: RejectionRecord,
) -> Result<i64, String> {
    tokio::task::spawn_blocking(move || repo.upsert_rejection_sync(&ctx, &record))
        .await
        .map_err(|e| format!("异步写入拦截记录失败：{e}"))?
        .map_err(|e| format!("写入拦截记录失败：{e}"))
}

fn cny_money(v: Option<f64>) -> Option<Money> {
    v.filter(|n| n.is_finite() && *n > 0.0)
        .and_then(|n| Money::from_f64_dp(n, Currency::Cny, 2).ok())
}

fn rub_money(v: Option<f64>) -> Option<Money> {
    v.filter(|n| n.is_finite() && *n > 0.0)
        .and_then(|n| Money::from_f64_dp(n, Currency::Rub, 2).ok())
}

fn dec_opt(v: Option<f64>) -> Option<Decimal> {
    v.filter(|n| n.is_finite())
        .and_then(Decimal::from_f64)
        .map(|d| d.round_dp(4))
}

fn build_rejection_record(ctx: &ExecutionContext, args: &RecordBuildArgs<'_>) -> RejectionRecord {
    let it = args.item;
    let task_id = args.task.get("id").and_then(Value::as_i64).unwrap_or(0);
    let task_name = args
        .task
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let snapshot = OzonMaoziTranslator::translate(it);
    let deal_cny = cny_money(args.deal_price_cny.or_else(|| {
        args.deal_price_rub
            .filter(|&r| r > 0.0 && args.rate > 0.0)
            .map(|r| r * args.rate)
    }));
    let be_cny = cny_money(args.breakeven_price_cny);
    let exp_margin = dec_opt(args.expected_margin);
    let report = BlueOceanScorer::score(&ScoreInput {
        snapshot: &snapshot,
        policy: args.policy,
        deal_price_cny: deal_cny,
        breakeven_price_cny: be_cny,
        expected_margin: exp_margin,
        intl_shipping_cny: cny_money(args.intl_shipping_cny),
        purchase_cost_missing: args.purchase_cost_missing,
    });
    let detail_json = serde_json::to_string(&report).unwrap_or_else(|_| "{}".to_string());
    let weight_g = resolve_weight_g(it);
    let return_rate = snapshot.risk.return_cancel_rate;

    RejectionRecord {
        id: 0,
        tenant_id: ctx.tenant_id.clone(),
        workspace_id: ctx.workspace_id.clone(),
        platform: PlatformId::Ozon,
        currency: "RUB".to_string(),
        task_id,
        task_name,
        item_id: it.sku.to_string(),
        title: it.title.clone(),
        image: it.image.clone(),
        item_url: it.url.clone(),
        category_name: it.category_name.clone(),
        stage: args.stage,
        reject_code: args.reject_code.to_string(),
        reject_reason: args.reject_reason.to_string(),
        listing_price: rub_money(Some(it.price)).unwrap_or_else(|| Money::zero(Currency::Rub)),
        deal_price: rub_money(args.deal_price_rub),
        deal_price_cny: deal_cny,
        deal_price_source: args.deal_price_source.to_string(),
        breakeven_price_cny: be_cny,
        expected_margin_at_deal: exp_margin,
        hypothetical_margin: dec_opt(args.hypothetical_margin),
        monthly_sales: it.maozi.as_ref().map(|m| m.monthly_sales).unwrap_or(0),
        monthly_sales_amount: snapshot
            .demand
            .monthly_sales_revenue
            .unwrap_or_else(|| Money::zero(Currency::Rub)),
        competition_count: it.follow_sellers.max(0),
        return_cancel_rate: return_rate,
        weight_g,
        blue_ocean_score: Some(report.score),
        blue_ocean_grade: format!("{:?}", report.grade),
        blue_ocean_detail_json: detail_json,
        snapshot_json: build_compact_snapshot(it),
        best_source_json: build_best_sources_json(args.best_sources),
        overridden: false,
        override_reason: String::new(),
        overridden_by: String::new(),
        overridden_at: String::new(),
        rescued_product_id: 0,
        created_at: Utc::now(),
    }
}

fn resolve_weight_g(it: &RawOzonItem) -> Option<i64> {
    if it.weight_kg > 0.0 {
        return Some((it.weight_kg * 1000.0).round() as i64);
    }
    it.maozi
        .as_ref()
        .map(|m| m.weight_g.round() as i64)
        .filter(|&g| g > 0)
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    text.chars().take(max_chars).collect()
}

/// 构造严格 `< 2KB` 的恢复用商品紧凑快照（剥离 `follow_offers` / 富文本 / 图集，仅保留基础字段）。
pub(crate) fn build_compact_snapshot(it: &RawOzonItem) -> String {
    let m = it.maozi.as_ref();
    let mut payload = json!({
        "sku": it.sku,
        "title": truncate_chars(&it.title, 160),
        "url": it.url,
        "image": truncate_chars(&it.image, 320),
        "price": it.price,
        "follow_lowest": it.follow_lowest,
        "follow_sellers": it.follow_sellers,
        "category_name": truncate_chars(&it.category_name, 80),
        "category_id": it.description_category_id,
        "weight_kg": if it.weight_kg > 0.0 { it.weight_kg } else { m.map(|x| x.weight_g / 1000.0).unwrap_or(0.0) },
        "length_cm": if it.length_cm > 0.0 { it.length_cm } else { m.map(|x| x.length_mm / 10.0).unwrap_or(0.0) },
        "width_cm": if it.width_cm > 0.0 { it.width_cm } else { m.map(|x| x.width_mm / 10.0).unwrap_or(0.0) },
        "height_cm": if it.height_cm > 0.0 { it.height_cm } else { m.map(|x| x.height_mm / 10.0).unwrap_or(0.0) },
        "delivery_scope": it.delivery_scope,
        "origin_country": it.origin_country,
        "monthly_sales": m.map(|x| x.monthly_sales).unwrap_or(0),
        "monthly_sales_rub": m.map(|x| x.monthly_sales_rub).unwrap_or(0.0),
    });
    let raw = payload.to_string();
    if raw.len() < 2048 {
        return raw;
    }
    payload["title"] = json!(truncate_chars(&it.title, 60));
    payload["url"] = json!(truncate_chars(&it.url, 200));
    payload["image"] = json!(truncate_chars(&it.image, 160));
    payload.to_string()
}

/// 精简序列化搜后前 3 条最佳货源候选（含价格/运费/尺寸，供捞回后直接入库和重算）。
pub(crate) fn build_best_sources_json(sources: &[SourceProduct]) -> String {
    if sources.is_empty() {
        return "[]".to_string();
    }
    let items: Vec<Value> = sources
        .iter()
        .take(3)
        .map(|s| {
            json!({
                "platform": if s.platform.is_empty() { "1688" } else { s.platform.as_str() },
                "product_name": truncate_chars(&s.product_name, 100),
                "spec": truncate_chars(&s.spec, 100),
                "image": truncate_chars(&s.image, 260),
                "monthly_sales": s.monthly_sales,
                "price": s.price,
                "freight_price": s.freight_price,
                "stock": s.stock,
                "moq": s.moq,
                "link": truncate_chars(&s.link, 300),
                "weight_kg": s.weight_kg,
                "length_cm": s.length_cm,
                "width_cm": s.width_cm,
                "height_cm": s.height_cm,
            })
        })
        .collect();
    serde_json::to_string(&items).unwrap_or_else(|_| "[]".to_string())
}
