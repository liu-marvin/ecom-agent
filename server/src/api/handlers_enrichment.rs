//! 素材增强（Enrichment）HTTP handler。
//!
//! 路由（见 `api/mod.rs::register_routes`）：
//! - GET  /api/enrichment-jobs?product_id=: 轮询某商品最新 job 摘要（含 bucket 聚合）
//! - GET  /api/enrichment-jobs/:id/reviews?page=&page_size=: 分页读取任务评论详情
//! - POST /api/enrichment-jobs/:id/retry: 重新采集
//! - POST /api/enrichment-jobs/:id/stop:  停止
//! - GET  /api/products/:id/review-summary: 评论 AI 总结洞察
//!
//! 行为等价：handler 经 `core::`（lib.rs shim）调用业务逻辑，REST 契约稳定。
use crate as core;
use axum::extract::{Path, Query};
use axum::Json;
use serde_json::{json, Value};
use std::collections::HashMap;

/// GET `/api/enrichment-jobs?product_id=` —— 轮询素材增强任务摘要。
pub async fn list_jobs(Query(q): Query<HashMap<String, String>>) -> Json<Value> {
    let product_id = q
        .get("product_id")
        .and_then(|s| s.parse::<i64>().ok())
        .unwrap_or(0);
    let summary = core::enrichment_get_by_product(product_id).await;
    Json(json!({
        "ok": true,
        "job": summary.get("job").cloned().unwrap_or(Value::Null),
        "buckets": summary.get("buckets").cloned().unwrap_or(Value::Array(vec![])),
    }))
}

/// GET `/api/enrichment-jobs/:id/reviews?page=&page_size=` —— 分页读取评论详情。
pub async fn list_reviews(
    Path(id): Path<i64>,
    Query(q): Query<HashMap<String, String>>,
) -> Json<Value> {
    let page = q
        .get("page")
        .and_then(|s| s.parse::<i64>().ok())
        .unwrap_or(1);
    let page_size = q
        .get("page_size")
        .and_then(|s| s.parse::<i64>().ok())
        .unwrap_or(20);
    let data = core::enrichment_reviews(id, page, page_size).await;
    Json(json!({
        "ok": true,
        "data": data,
    }))
}

/// POST `/api/enrichment-jobs/:id/retry` —— 重新采集（completed/failed/stopped 均可触发）。
pub async fn retry_job(Path(id): Path<i64>) -> Json<Value> {
    Json(core::enrichment_retry(id).await)
}

/// POST `/api/enrichment-jobs/:id/stop` —— 停止进行中的采集。
pub async fn stop_job(Path(id): Path<i64>) -> Json<Value> {
    Json(core::enrichment_stop(id).await)
}

/// GET `/api/products/:id/review-summary` —— 评论 AI 总结洞察（好评/差评/优缺点）。
pub async fn review_summary(Path(id): Path<i64>) -> Json<Value> {
    Json(core::review_summary(id).await)
}

/// POST `/api/products/deep-collect` —— 对指定商品执行 PDP 详情页深度采集。
///
/// 请求体：`{ "product_ids": [1,2,3] }`
/// 补齐列表页拿不到的字段：价格体系（黑标/绿标/钱包价）、卖家、库存、发货模式、
/// 跟卖、销售统计、面包屑、变体、主题标签、富文本描述、视频封面。
/// 单个商品失败不中断整批，失败原因在 `failed` 数组中返回。
pub async fn deep_collect(axum::Json(body): axum::Json<Value>) -> axum::Json<Value> {
    let product_ids: Vec<i64> = body
        .get("product_ids")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|x| {
                    x.as_i64()
                        .or_else(|| x.as_str().and_then(|s| s.parse::<i64>().ok()))
                })
                .collect()
        })
        .unwrap_or_default();

    if product_ids.is_empty() {
        return Json(json!({ "ok": false, "error": "product_ids 为空" }));
    }

    match crate::application::pdp_field_service::deep_collect(product_ids).await {
        Ok(v) => Json(json!({ "ok": true, "data": v })),
        Err(e) => Json(json!({ "ok": false, "error": format!("{}", e) })),
    }
}
