//! 选品拦截池应用服务：完整落库、漏斗统计、拦截列表、蓝海评分与人工捞回闭环。
//!
//! Handler 零业务逻辑；本模块负责跨仓储编排、阻塞 I/O 隔离（`spawn_blocking`）与租户上下文透传。

mod record;
mod rescue;

use std::sync::Arc;

use platform_spi::{Currency, Decimal, ExecutionContext, Money};
use rust_decimal::prelude::{FromPrimitive, ToPrimitive};
use selection_core::{
    is_redesign_candidate, BlueOceanReport, BlueOceanScorer, DimensionWeight, GateStage,
    PageRequest, RejectionFilter, RejectionRecord, RejectionSortBy, RejectionSortOrder, ScoreInput,
    SelectionPolicy,
};
use selection_store::{FunnelSnapshot, SqliteSelectionRejectionRepository, TaskRejectionStats};
use serde::Serialize;
use serde_json::{json, Value};

use crate::adapters::ozon_russia::{resolve_task_policy, OzonMaoziTranslator};
use crate::config;
use crate::db;
use crate::persistence::blocking;

pub use record::PreGateRejectionInfo;

/// 拦截列表查询参数（Handler 绑定后透传）。
#[derive(Debug, Default, Clone)]
pub struct RejectionQuery {
    pub stage: Option<String>,
    pub reject_code: Option<String>,
    pub overridden: Option<bool>,
    pub redesign_only: Option<bool>,
    pub sort_by: Option<String>,
    pub sort_order: Option<String>,
    pub page: u32,
    pub page_size: u32,
}

/// 拦截列表单行响应 DTO（与前端 `contracts/selection.ts::RejectionRecordDto` 逐字段对齐）。
#[derive(Debug, Clone, Serialize)]
pub struct RejectionItemDto {
    pub id: i64,
    pub tenant_id: String,
    pub workspace_id: String,
    pub platform: String,
    pub currency: String,
    pub task_id: i64,
    pub task_name: String,
    pub item_id: String,
    pub title: String,
    pub image: String,
    pub item_url: String,
    pub category_name: String,
    pub stage: &'static str,
    pub reject_code: String,
    pub reject_reason: String,
    pub listing_price_amount: String,
    pub deal_price_amount: Option<String>,
    pub deal_price_cny: Option<String>,
    pub deal_price_source: String,
    pub breakeven_price_cny: Option<String>,
    pub expected_margin_at_deal: Option<String>,
    pub hypothetical_margin: Option<String>,
    pub monthly_sales: i64,
    pub competition_count: i64,
    pub return_cancel_rate: Option<String>,
    pub weight_g: Option<i64>,
    pub blue_ocean_score: Option<String>,
    pub blue_ocean_grade: String,
    pub blue_ocean_detail_json: String,
    pub snapshot_json: String,
    pub best_source_json: String,
    pub redesign_candidate: bool,
    pub overridden: bool,
    pub override_reason: String,
    pub overridden_by: String,
    pub overridden_at: String,
    pub rescued_product_id: i64,
    pub created_at: String,
}

/// 拦截列表分页响应 DTO。
#[derive(Debug, Clone, Serialize)]
pub struct RejectionPageDto {
    pub items: Vec<RejectionItemDto>,
    pub total: u64,
    pub page: u32,
    pub page_size: u32,
}

impl From<RejectionRecord> for RejectionItemDto {
    fn from(r: RejectionRecord) -> Self {
        let redesign_candidate = is_redesign_candidate(r.stage, &r.reject_code, r.blue_ocean_score);
        Self {
            id: r.id,
            tenant_id: r.tenant_id,
            workspace_id: r.workspace_id,
            platform: r.platform.as_str().to_string(),
            currency: r.currency,
            task_id: r.task_id,
            task_name: r.task_name,
            item_id: r.item_id,
            title: r.title,
            image: r.image,
            item_url: r.item_url,
            category_name: r.category_name,
            stage: match r.stage {
                GateStage::PreSource => "pre_source",
                GateStage::PostSource => "post_source",
            },
            reject_code: r.reject_code,
            reject_reason: r.reject_reason,
            listing_price_amount: r.listing_price.amount.to_string(),
            deal_price_amount: r.deal_price.map(|m| m.amount.to_string()),
            deal_price_cny: r.deal_price_cny.map(|m| m.amount.to_string()),
            deal_price_source: r.deal_price_source,
            breakeven_price_cny: r.breakeven_price_cny.map(|m| m.amount.to_string()),
            expected_margin_at_deal: r.expected_margin_at_deal.map(|v| v.to_string()),
            hypothetical_margin: r.hypothetical_margin.map(|v| v.to_string()),
            monthly_sales: r.monthly_sales,
            competition_count: r.competition_count,
            return_cancel_rate: r.return_cancel_rate.map(|v| v.to_string()),
            weight_g: r.weight_g,
            blue_ocean_score: r.blue_ocean_score.map(|v| v.to_string()),
            blue_ocean_grade: r.blue_ocean_grade,
            blue_ocean_detail_json: r.blue_ocean_detail_json,
            snapshot_json: r.snapshot_json,
            best_source_json: r.best_source_json,
            redesign_candidate,
            overridden: r.overridden,
            override_reason: r.override_reason,
            overridden_by: r.overridden_by,
            overridden_at: r.overridden_at,
            rescued_product_id: r.rescued_product_id,
            created_at: r.created_at.to_rfc3339(),
        }
    }
}

pub struct RejectionService;

impl RejectionService {
    pub(crate) fn repo() -> Arc<SqliteSelectionRejectionRepository> {
        Arc::new(SqliteSelectionRejectionRepository::from_static_connection(
            db::db(),
        ))
    }

    fn parse_stage(raw: Option<&str>) -> Option<GateStage> {
        match raw {
            Some("pre_source") | Some("pre_gate") => Some(GateStage::PreSource),
            Some("post_source") | Some("post_gate") => Some(GateStage::PostSource),
            _ => None,
        }
    }

    fn parse_sort_order(raw: Option<&str>) -> Option<RejectionSortOrder> {
        match raw {
            Some("asc") => Some(RejectionSortOrder::Asc),
            Some("desc") => Some(RejectionSortOrder::Desc),
            _ => None,
        }
    }

    fn parse_sort(raw: Option<&str>) -> Option<RejectionSortBy> {
        match raw {
            Some("blue_ocean_score") => Some(RejectionSortBy::BlueOceanScore),
            Some("monthly_sales") => Some(RejectionSortBy::MonthlySales),
            Some("deal_price") => Some(RejectionSortBy::DealPrice),
            Some("created_at") => Some(RejectionSortBy::CreatedAt),
            _ => None,
        }
    }

    /// 对已入库商品计算并写回蓝海评分（仅 `enable_ai` 链路调用，score 写入数值 `REAL`）。
    pub async fn score_and_write_product(product_id: i64) -> Result<(), String> {
        let rows = blocking::query_vals(
            "SELECT * FROM collected_products WHERE id = ?".to_string(),
            vec![json!(product_id)],
        )
        .await
        .map_err(|e| format!("读取商品失败：{e}"))?;
        let Some(product) = rows.first() else {
            return Ok(());
        };
        let report = compute_report_for_product_row(product).await;
        let detail = serde_json::to_string(&report).unwrap_or_else(|_| "{}".to_string());
        let score_num = report.score.to_f64();
        blocking::execute_vals(
            "UPDATE collected_products SET blue_ocean_score = ?, blue_ocean_grade = ?, blue_ocean_detail = ? WHERE id = ?"
                .to_string(),
            vec![
                json!(score_num),
                json!(format!("{:?}", report.grade)),
                json!(detail),
                json!(product_id),
            ],
        )
        .await
        .map_err(|e| format!("商品 {product_id} 蓝海评分写回失败：{e}"))?;
        Ok(())
    }

    /// 读取商品蓝海评分详情（优先读取已存 JSON，老商品为空时实时计算只读返回）。
    pub async fn get_product_blue_ocean(
        _ctx: &ExecutionContext,
        product_id: i64,
    ) -> Result<Option<BlueOceanReport>, String> {
        let rows = blocking::query_vals(
            "SELECT * FROM collected_products WHERE id = ?".to_string(),
            vec![json!(product_id)],
        )
        .await
        .map_err(|e| format!("读取商品失败：{e}"))?;
        let Some(product) = rows.first() else {
            return Ok(None);
        };
        if let Some(parsed) = parse_stored_report(product.get("blue_ocean_detail")) {
            return Ok(Some(parsed));
        }
        Ok(Some(compute_report_for_product_row(product).await))
    }

    /// 搜前拦截完整落库（走强类型仓储与蓝海评分）。
    pub async fn record_pre_gate_rejection(
        ctx: &ExecutionContext,
        info: &PreGateRejectionInfo<'_>,
    ) -> Result<i64, String> {
        record::record_pre_gate(Self::repo(), ctx, info).await
    }

    /// 搜后拦截完整落库（携带真实成交价、保本底线与前 3 条货源候选）。
    pub async fn record_post_gate_rejection(
        ctx: &ExecutionContext,
        task: &Value,
        item: &crate::collectors::RawOzonItem,
        policy: &SelectionPolicy,
        rate: f64,
        rejection: &crate::application::sourcing_service::find_v2::PostGateRejection,
    ) -> Result<i64, String> {
        record::record_post_gate(Self::repo(), ctx, task, item, policy, rate, rejection).await
    }

    /// GET /api/tasks/:id/funnel：合并任务采集计数与拦截表聚合（兼容对象与字符串 JSON）。
    pub async fn funnel(ctx: &ExecutionContext, task_id: i64) -> Value {
        Self::funnel_with_repo(Self::repo(), ctx, task_id).await
    }

    pub async fn funnel_with_repo(
        repo: Arc<SqliteSelectionRejectionRepository>,
        ctx: &ExecutionContext,
        task_id: i64,
    ) -> Value {
        let ctx_owned = ctx.clone();
        let stats: TaskRejectionStats =
            match tokio::task::spawn_blocking(move || repo.funnel_for_task(&ctx_owned, task_id))
                .await
            {
                Ok(Ok(s)) => s,
                Ok(Err(e)) => return json!({ "error": e.to_string() }),
                Err(e) => return json!({ "error": format!("执行漏斗查询失败：{e}") }),
            };
        let saved = match blocking::query_vals(
            "SELECT funnel_stats_json FROM tasks WHERE id = ?".to_string(),
            vec![json!(task_id)],
        )
        .await
        {
            Ok(rows) => rows,
            Err(e) => return json!({ "error": format!("读取任务漏斗快照失败：{e}") }),
        };
        let snapshot = saved
            .first()
            .and_then(|row| row.get("funnel_stats_json"))
            .map(parse_funnel_snapshot)
            .unwrap_or_default();
        json!({
            "seen": snapshot.seen,
            "zero_sales": snapshot.zero_sales,
            "pre_rejected": stats.pre_rejected.max(snapshot.pre_rejected),
            "post_rejected": stats.post_rejected.max(snapshot.post_rejected),
            "inserted": snapshot.inserted,
            "overridden": stats.overridden,
            "by_code": stats.by_code,
        })
    }

    /// GET /api/tasks/:id/rejections：强类型过滤、排序与分页。
    pub async fn list(ctx: &ExecutionContext, task_id: i64, query: RejectionQuery) -> Value {
        Self::list_with_repo(Self::repo(), ctx, task_id, query).await
    }

    pub async fn list_with_repo(
        repo: Arc<SqliteSelectionRejectionRepository>,
        ctx: &ExecutionContext,
        task_id: i64,
        query: RejectionQuery,
    ) -> Value {
        let filter = RejectionFilter {
            stage: Self::parse_stage(query.stage.as_deref()),
            reject_code: query.reject_code.filter(|s| !s.trim().is_empty()),
            overridden: query.overridden,
            redesign_only: query.redesign_only.unwrap_or(false),
            sort_by: Self::parse_sort(query.sort_by.as_deref()),
            sort_order: Self::parse_sort_order(query.sort_order.as_deref()),
        };
        let page = PageRequest {
            page: query.page.max(1),
            page_size: query.page_size.clamp(1, 100),
        };
        let ctx_owned = ctx.clone();
        let res = tokio::task::spawn_blocking(move || {
            repo.list_for_task_sync(&ctx_owned, task_id, &filter, page)
        })
        .await;
        match res {
            Ok(Ok(page_res)) => {
                let dto = RejectionPageDto {
                    items: page_res
                        .items
                        .into_iter()
                        .map(RejectionItemDto::from)
                        .collect(),
                    total: page_res.total,
                    page: page_res.page,
                    page_size: page_res.page_size,
                };
                match serde_json::to_value(dto) {
                    Ok(v) => v,
                    Err(e) => {
                        log::warn!("[拦截列表] 序列化响应失败: {e}");
                        json!({ "error": format!("拦截列表序列化失败：{e}") })
                    }
                }
            }
            Ok(Err(e)) => json!({ "error": e.to_string() }),
            Err(e) => json!({ "error": format!("查询拦截列表失败：{e}") }),
        }
    }

    /// POST /api/rejections/:id/override：必填理由；幂等捞回入库、写回货源与重算、异步补搜并回标。
    pub async fn override_rejection(
        ctx: &ExecutionContext,
        id: i64,
        reason: &str,
        fetch_sources: bool,
    ) -> Value {
        rescue::override_with_repo(Self::repo(), ctx, id, reason, fetch_sources).await
    }

    pub async fn override_with_repo(
        repo: Arc<SqliteSelectionRejectionRepository>,
        ctx: &ExecutionContext,
        id: i64,
        reason: &str,
        fetch_sources: bool,
    ) -> Value {
        rescue::override_with_repo(repo, ctx, id, reason, fetch_sources).await
    }
}

pub(crate) fn parse_funnel_snapshot(raw: &Value) -> FunnelSnapshot {
    match raw {
        Value::Object(_) => serde_json::from_value(raw.clone()).unwrap_or_default(),
        Value::String(s) => serde_json::from_str(s).unwrap_or_default(),
        _ => FunnelSnapshot::default(),
    }
}

fn parse_stored_report(raw: Option<&Value>) -> Option<BlueOceanReport> {
    let val = raw?;
    let report: Option<BlueOceanReport> = match val {
        Value::Object(map) if !map.is_empty() => serde_json::from_value(val.clone()).ok(),
        Value::String(s) => {
            let trimmed = s.trim();
            if trimmed.is_empty() || trimmed == "{}" {
                None
            } else {
                serde_json::from_str(trimmed).ok()
            }
        }
        _ => None,
    };
    report.filter(|r| !r.dimensions.is_empty())
}

async fn compute_report_for_product_row(product: &Value) -> BlueOceanReport {
    let task_id = product.get("task_id").and_then(Value::as_i64).unwrap_or(0);
    let task_rows = match blocking::query_vals(
        "SELECT * FROM tasks WHERE id = ?".to_string(),
        vec![json!(task_id)],
    )
    .await
    {
        Ok(rows) => rows,
        Err(e) => {
            log::warn!(
                "[蓝海评分] 读取任务 {} 失败，按默认策略评分: {}",
                task_id,
                e
            );
            Vec::new()
        }
    };
    let task = task_rows.first().cloned().unwrap_or_else(|| json!({}));
    let snapshot = OzonMaoziTranslator::from_product_row(product);
    let mut policy = resolve_task_policy(&task);
    apply_global_weights_fallback(&task, &mut policy);
    let money = |v: Option<f64>| -> Option<Money> {
        v.filter(|n| n.is_finite() && *n > 0.0)
            .and_then(Decimal::from_f64)
            .map(|amount| Money::new(amount, Currency::Cny))
    };
    BlueOceanScorer::score(&ScoreInput {
        snapshot: &snapshot,
        policy: &policy,
        deal_price_cny: money(product.get("deal_price_cny").and_then(Value::as_f64)),
        breakeven_price_cny: money(product.get("breakeven_price").and_then(Value::as_f64)),
        expected_margin: product
            .get("profit_margin")
            .and_then(Value::as_f64)
            .and_then(Decimal::from_f64),
        intl_shipping_cny: money(product.get("intl_logistics").and_then(Value::as_f64)),
        purchase_cost_missing: false,
    })
}

/// 若任务未冻结策略快照（历史旧任务或缺少 `policy_snapshot_json`），按系统默认权重回填。
pub(crate) fn apply_global_weights_fallback(task: &Value, policy: &mut SelectionPolicy) {
    let has_snap = match task.get("policy_snapshot_json") {
        Some(Value::Object(m)) => !m.is_empty(),
        Some(Value::String(s)) => {
            let t = s.trim();
            !t.is_empty() && t != "{}"
        }
        _ => false,
    };
    if has_snap && !policy.scoring.dimensions.is_empty() {
        return;
    }
    let weights = config::selection_blue_ocean_weights();
    let Some(map) = weights.as_object() else {
        return;
    };
    if policy.scoring.dimensions.is_empty() {
        for (k, v) in map {
            let w = v.as_u64().unwrap_or(0) as u32;
            policy.scoring.dimensions.push(DimensionWeight {
                key: k.clone(),
                weight: w,
                enabled: w > 0,
            });
        }
        return;
    }
    for dim in &mut policy.scoring.dimensions {
        if let Some(w) = map.get(&dim.key).and_then(Value::as_u64) {
            dim.weight = w as u32;
            dim.enabled = w > 0;
        }
    }
}

#[cfg(test)]
pub(crate) use rescue::{num_field, str_field};

#[cfg(test)]
#[path = "../tests_rejection_service.rs"]
mod tests_rejection_service;
