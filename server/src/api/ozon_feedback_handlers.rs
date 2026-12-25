//! Ozon 上架后反馈 / 仓库配置 API handler。
//!
//! 本层只做参数解析、服务调用与结果序列化；业务判定在
//! `application/ozon_feedback_service.rs` 与 `ozon_warehouse_service.rs`。
use axum::extract::{Path, Query};
use axum::response::Json;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::adapter_port::ozon_port::is_credential_error_text;
use crate::application::ozon_feedback_service::OzonFeedbackService;
use crate::application::ozon_warehouse_service::OzonWarehouseService;
use crate::persistence::repositories::OzonFeedbackRepository;

#[derive(Debug, Default, Deserialize)]
pub struct ShopQuery {
    #[serde(default)]
    pub shop_id: i64,
}

#[derive(Debug, Default, Deserialize)]
pub struct FeedbackQuery {
    #[serde(default)]
    pub shop_id: i64,
    #[serde(default)]
    pub offer_id: String,
    #[serde(default)]
    pub limit: i64,
}

#[derive(Debug, Default, Deserialize)]
pub struct RunsQuery {
    #[serde(default)]
    pub limit: i64,
}

fn blocked_err(e: &str) -> Value {
    json!({ "ok": false, "error": e, "blocked": is_credential_error_text(e) })
}

/// `POST /api/ozon/feedback/sync` — 手动触发一轮回拉，可只刷新指定 offer_ids。
pub async fn sync_feedback(Json(body): Json<Value>) -> Json<Value> {
    let shop_id = body.get("shop_id").and_then(|v| v.as_i64()).unwrap_or(0);
    let offer_ids = body.get("offer_ids").and_then(|v| v.as_array()).map(|a| {
        a.iter()
            .filter_map(|x| x.as_str().map(|s| s.to_string()))
            .collect::<Vec<String>>()
    });
    match OzonFeedbackService::from_shop(shop_id).await {
        None => Json(json!({
            "ok": false,
            "error": "未配置 Ozon Seller API 凭证：请在系统配置或店铺配置里填写 Client-Id 与 Api-Key",
        })),
        Some(svc) => match svc.sync_once(shop_id, offer_ids).await {
            Ok(v) => Json(v),
            Err(e) => Json(blocked_err(&e)),
        },
    }
}

/// `GET /api/ozon/feedback` — 已落库的平台反馈列表。
pub async fn list_feedback(Query(q): Query<FeedbackQuery>) -> Json<Value> {
    let filters = json!({
        "shop_id": q.shop_id,
        "offer_id": q.offer_id,
        "limit": if q.limit > 0 { q.limit } else { 200 },
    });
    match OzonFeedbackRepository::list_feedback(&filters).await {
        Ok(items) => Json(json!({ "ok": true, "items": items, "total": items.len() })),
        Err(e) => Json(json!({ "ok": false, "error": e.to_string() })),
    }
}

/// `GET /api/ozon/feedback/runs/:run_id` — 单轮同步状态（前端轮询用）。
pub async fn get_run(Path(run_id): Path<String>) -> Json<Value> {
    match OzonFeedbackRepository::get_run(&run_id).await {
        Ok(Some(run)) => Json(json!({ "ok": true, "run": run })),
        Ok(None) => Json(json!({ "ok": false, "error": "run not found" })),
        Err(e) => Json(json!({ "ok": false, "error": e.to_string() })),
    }
}

/// `GET /api/ozon/feedback/runs` — 最近同步批次。
pub async fn list_runs(Query(q): Query<RunsQuery>) -> Json<Value> {
    let limit = if q.limit > 0 { q.limit } else { 20 };
    match OzonFeedbackRepository::list_runs(limit).await {
        Ok(items) => Json(json!({ "ok": true, "items": items })),
        Err(e) => Json(json!({ "ok": false, "error": e.to_string() })),
    }
}

/// `GET /api/ozon/permissions?shop_id=` — 逐个探测只读接口，返回可用性与 code 7/16 诊断。
pub async fn check_permissions(Query(q): Query<ShopQuery>) -> Json<Value> {
    match OzonFeedbackService::from_shop(q.shop_id).await {
        None => Json(json!({ "ok": false, "error": "未配置店铺凭证" })),
        Some(svc) => Json(svc.check_permissions().await),
    }
}

/// `GET /api/ozon/warehouses?shop_id=` — FBS / rFBS 仓库列表。
pub async fn list_warehouses(Query(q): Query<ShopQuery>) -> Json<Value> {
    match OzonWarehouseService::from_shop(q.shop_id).await {
        None => Json(json!({ "ok": false, "error": "未配置店铺凭证" })),
        Some(svc) => Json(svc.list_warehouses().await),
    }
}

/// `POST /api/ozon/warehouses/:warehouse_id/stocks` — 设置商品库存。
/// body: `{shop_id, items: [{offer_id, stock}]}`；前端必须让用户确认真实备货量。
pub async fn apply_stocks(Path(warehouse_id): Path<i64>, Json(body): Json<Value>) -> Json<Value> {
    let shop_id = body.get("shop_id").and_then(|v| v.as_i64()).unwrap_or(0);
    let items = body.get("items").cloned().unwrap_or_else(|| json!([]));
    match OzonWarehouseService::from_shop(shop_id).await {
        None => Json(json!({ "ok": false, "error": "未配置店铺凭证" })),
        Some(svc) => Json(svc.apply_stocks(warehouse_id, &items).await),
    }
}
