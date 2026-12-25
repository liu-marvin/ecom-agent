//! 拦截池漏斗、拦截列表、人工捞回与商品蓝海评分 HTTP Handler（零业务逻辑、零 SQL、零 panic）。

use axum::{
    extract::{Extension, Path, Query},
    http::StatusCode,
    response::IntoResponse,
    Json,
};
use platform_spi::ExecutionContext;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::application::rejection_service::{RejectionQuery, RejectionService};

/// 拦截列表查询参数（全部强类型绑定）。
#[derive(Debug, Deserialize)]
pub struct RejectionListQuery {
    pub stage: Option<String>,
    pub reject_code: Option<String>,
    pub overridden: Option<bool>,
    pub redesign_only: Option<bool>,
    pub sort_by: Option<String>,
    pub sort_order: Option<String>,
    pub page: Option<u32>,
    pub page_size: Option<u32>,
}

/// 人工推翻捞回请求体。
#[derive(Debug, Deserialize)]
pub struct OverrideRejectionBody {
    pub reason: String,
    #[serde(default)]
    pub fetch_sources: bool,
}

/// GET /api/tasks/:id/funnel
pub async fn get_task_funnel(
    Extension(ctx): Extension<ExecutionContext>,
    Path(id): Path<i64>,
) -> impl IntoResponse {
    let result = RejectionService::funnel(&ctx, id).await;
    if result.get("error").is_some() && result.get("seen").is_none() {
        return (StatusCode::INTERNAL_SERVER_ERROR, Json(result)).into_response();
    }
    Json(result).into_response()
}

/// GET /api/tasks/:id/rejections
pub async fn list_task_rejections(
    Extension(ctx): Extension<ExecutionContext>,
    Path(id): Path<i64>,
    Query(query): Query<RejectionListQuery>,
) -> impl IntoResponse {
    let query = RejectionQuery {
        stage: query.stage,
        reject_code: query.reject_code,
        overridden: query.overridden,
        redesign_only: query.redesign_only,
        sort_by: query.sort_by,
        sort_order: query.sort_order,
        page: query.page.unwrap_or(1),
        page_size: query.page_size.unwrap_or(20),
    };
    let result = RejectionService::list(&ctx, id, query).await;
    if result.get("error").is_some() && result.get("items").is_none() {
        return (StatusCode::INTERNAL_SERVER_ERROR, Json(result)).into_response();
    }
    Json(result).into_response()
}

/// POST /api/rejections/:id/override
pub async fn override_rejection(
    Extension(ctx): Extension<ExecutionContext>,
    Path(id): Path<i64>,
    Json(body): Json<OverrideRejectionBody>,
) -> impl IntoResponse {
    let result =
        RejectionService::override_rejection(&ctx, id, &body.reason, body.fetch_sources).await;
    let ok = matches!(result.get("ok").and_then(Value::as_bool), Some(true));
    if ok {
        Json(result).into_response()
    } else {
        (StatusCode::BAD_REQUEST, Json(result)).into_response()
    }
}

/// GET /api/products/:id/blue-ocean
pub async fn get_product_blue_ocean(
    Extension(ctx): Extension<ExecutionContext>,
    Path(id): Path<i64>,
) -> impl IntoResponse {
    match RejectionService::get_product_blue_ocean(&ctx, id).await {
        Ok(Some(report)) => Json(report).into_response(),
        Ok(None) => (
            StatusCode::NOT_FOUND,
            Json(json!({ "error": format!("商品 {id} 不存在") })),
        )
            .into_response(),
        Err(msg) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": msg })),
        )
            .into_response(),
    }
}
