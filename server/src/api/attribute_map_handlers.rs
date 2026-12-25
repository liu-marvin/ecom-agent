//! 俄语类目匹配与属性库映射 REST handler。
//!
//! 端点：
//! - `POST /api/category-mappings/match-ru`          采集俄语类目 → cid/type_id
//! - `POST /api/category-mappings/match-ru/confirm`  人工确认类目映射
//! - `POST /api/ai/attributes/map-library`           采集特征 → Ozon 属性（AI 预填）
//!
//! 类目与属性的读取/同步已统一到 [`super::ozon_catalog_handlers`]
//! （`/api/ozon/catalog/*`，读 `ozon_category_catalog`）。

use axum::Json;
use serde_json::Value;

/// POST /api/category-mappings/match-ru —— 俄语类目名匹配 cid/type_id。
pub async fn match_category_ru(Json(body): Json<Value>) -> Json<Value> {
    Json(crate::match_category_ru(&body).await)
}

/// POST /api/category-mappings/match-ru/confirm —— 人工确认类目映射。
pub async fn confirm_category_ru(Json(body): Json<Value>) -> Json<Value> {
    Json(crate::confirm_category_ru(&body).await)
}

/// POST /api/ai/attributes/map-library —— 采集特征 → Ozon 属性映射。
pub async fn map_attributes_from_library(Json(body): Json<Value>) -> Json<Value> {
    Json(crate::map_attributes_from_library(&body).await)
}
