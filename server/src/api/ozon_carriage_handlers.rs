//! OGL carriage 发运单 HTTP handler。
//!
//! 本层只做参数解析、服务调用与结果序列化；业务校验与落库在
//! `application/ozon_carriage_service.rs`。
use axum::extract::{Path, Query};
use axum::response::Json;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::application::ozon_carriage_service::OzonCarriageService;

#[derive(Debug, Default, Deserialize)]
pub struct CarriageQuery {
    #[serde(default)]
    pub shop_id: i64,
    #[serde(default)]
    pub limit: i64,
}

fn shop_id(body: &Value) -> i64 {
    body.get("shop_id").and_then(|v| v.as_i64()).unwrap_or(0)
}

fn no_credentials() -> Value {
    json!({ "ok": false, "error": "未配置 Ozon Seller API 凭证" })
}

fn with_id(mut body: Value, id: i64) -> Value {
    if !body.is_object() {
        return json!({ "carriage_id": id });
    }
    body["carriage_id"] = json!(id);
    body
}

/// `GET /api/ozon/carriage/deliveries` — OGL 配送方式与发运单列表（只读）。
pub async fn list_deliveries(Query(q): Query<CarriageQuery>) -> Json<Value> {
    let Some(svc) = OzonCarriageService::from_shop(q.shop_id).await else {
        return Json(no_credentials());
    };
    Json(svc.delivery_list().await)
}

/// `GET /api/ozon/carriages` — 本工具发起过的发运单留痕。
pub async fn list_local(Query(q): Query<CarriageQuery>) -> Json<Value> {
    let Some(svc) = OzonCarriageService::from_shop(q.shop_id).await else {
        return Json(no_credentials());
    };
    Json(svc.local_list(q.limit).await)
}

/// `GET /api/ozon/carriages/:id` — 发运单详情（只读）。
pub async fn get_carriage(Path(id): Path<i64>, Query(q): Query<CarriageQuery>) -> Json<Value> {
    let Some(svc) = OzonCarriageService::from_shop(q.shop_id).await else {
        return Json(no_credentials());
    };
    Json(svc.get(&json!({ "carriage_id": id })).await)
}

/// `POST /api/ozon/carriages` — 创建发运单；body 必须含 `confirmed: true`。
pub async fn create_carriage(Json(body): Json<Value>) -> Json<Value> {
    let Some(svc) = OzonCarriageService::from_shop(shop_id(&body)).await else {
        return Json(no_credentials());
    };
    Json(svc.create(&body).await)
}

/// `POST /api/ozon/carriages/:id/approve` — 确认发运单。
pub async fn approve_carriage(Path(id): Path<i64>, Json(body): Json<Value>) -> Json<Value> {
    let Some(svc) = OzonCarriageService::from_shop(shop_id(&body)).await else {
        return Json(no_credentials());
    };
    Json(svc.approve(&with_id(body, id)).await)
}

/// `POST /api/ozon/carriages/:id/cancel` — 取消发运单。
pub async fn cancel_carriage(Path(id): Path<i64>, Json(body): Json<Value>) -> Json<Value> {
    let Some(svc) = OzonCarriageService::from_shop(shop_id(&body)).await else {
        return Json(no_credentials());
    };
    Json(svc.cancel(&with_id(body, id)).await)
}

/// `POST /api/ozon/carriages/:id/pass` — 自送集运仓进仓通行证。
pub async fn create_pass(Path(id): Path<i64>, Json(body): Json<Value>) -> Json<Value> {
    let Some(svc) = OzonCarriageService::from_shop(shop_id(&body)).await else {
        return Json(no_credentials());
    };
    Json(svc.create_pass(&with_id(body, id)).await)
}

/// `GET /api/ozon/carriages/:id/labels` — 大包（货位）标签，只读。
pub async fn container_labels(Path(id): Path<i64>, Query(q): Query<CarriageQuery>) -> Json<Value> {
    let Some(svc) = OzonCarriageService::from_shop(q.shop_id).await else {
        return Json(no_credentials());
    };
    Json(svc.container_labels(&json!({ "carriage_id": id })).await)
}
