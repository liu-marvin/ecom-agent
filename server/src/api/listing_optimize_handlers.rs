//! P3 · 一键 AI 优化 API handler。
//!
//! 设计依据：AI 模块一键优化设计 §3.5。
//!
//! - `POST /api/ai/listing/optimize` → 202 `{ok, run_id, trace_id}`（不等编排跑完）
//! - `GET /api/ai/listing/optimize/:run_id` → 200 `{ok, run: {stages: {...}}}`
//! - `POST /api/ai/listing/optimize/:run_id/rerun?stage=xxx` → 200 `{ok, run_id, rerun_stage, stages}`
//! - `POST /api/ai/listing/:draft_id/complete-and-publish` → 200 `{ok, task_id, publish_readiness}`
//! - `POST /api/ai/listing/batch/complete-and-publish` → 200 `{ok, success, fail, task_ids, passed, blocked[]}`

use axum::extract::{Path, Query};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::{json, Value};
use std::collections::HashMap;

/// `POST /api/ai/listing/optimize`：创建 run 并后台编排，202 快速返回。
pub async fn listing_optimize(Json(body): Json<Value>) -> Response {
    let result = crate::ai_listing_optimize(&body).await;
    if result.get("ok").and_then(|v| v.as_bool()).unwrap_or(false) {
        (StatusCode::ACCEPTED, Json(result)).into_response()
    } else {
        (
            StatusCode::BAD_REQUEST,
            Json(json!({ "ok": false, "error": result.get("error").and_then(|v| v.as_str()).unwrap_or("创建 run 失败") })),
        )
            .into_response()
    }
}

/// `GET /api/ai/listing/optimize/:run_id`：查询 run 状态（前端轮询）。
pub async fn listing_optimize_get(Path(run_id): Path<String>) -> Response {
    let result = crate::ai_listing_optimize_get(&run_id).await;
    if result.get("ok").and_then(|v| v.as_bool()).unwrap_or(false) {
        (StatusCode::OK, Json(result)).into_response()
    } else {
        (
            StatusCode::NOT_FOUND,
            Json(json!({ "ok": false, "error": result.get("error").and_then(|v| v.as_str()).unwrap_or("run 不存在") })),
        )
            .into_response()
    }
}

/// `POST /api/ai/listing/optimize/:run_id/rerun?stage=vision|category|attributes|params|complete|validate`。
pub async fn listing_optimize_rerun(
    Path(run_id): Path<String>,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    let stage = q.get("stage").map(|s| s.as_str()).unwrap_or("").to_string();
    if stage.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "ok": false, "error": "缺少 stage 参数（vision|category|attributes|params|complete|validate）" })),
        )
            .into_response();
    }
    let result = crate::ai_listing_optimize_rerun(&run_id, &stage).await;
    if result.get("ok").and_then(|v| v.as_bool()).unwrap_or(false) {
        (StatusCode::OK, Json(result)).into_response()
    } else {
        // run 不存在 → 404（与 GET 一致）；其他错误（未知段等）→ 400。
        let err = result
            .get("error")
            .and_then(|v| v.as_str())
            .unwrap_or("重跑失败");
        let status = if err.contains("run 不存在") {
            StatusCode::NOT_FOUND
        } else {
            StatusCode::BAD_REQUEST
        };
        (status, Json(json!({ "ok": false, "error": err }))).into_response()
    }
}

/// `POST /api/ai/listing/:draft_id/complete-and-publish`：一键补全并发布（D3）。
///
/// 编排 ⑤→⑥→`build_ozon_items`→`import_products_v3`，返回 `task_id` + `publish_readiness`。
/// 本地校验未通过（`publish_readiness.ok == false`）时**阻断**发布，返回 200 + `{ok:false, blocked:true}`，
/// 由前端渲染缺失/复核清单（E3 本地优先）。
pub async fn listing_optimize_complete_and_publish(
    Path(draft_id): Path<i64>,
    Json(body): Json<Value>,
) -> Response {
    let shop_id = body.get("shop_id").and_then(|v| v.as_i64()).unwrap_or(0);
    let result = crate::ai_listing_optimize_complete_and_publish(draft_id, shop_id).await;
    if result.get("ok").and_then(|v| v.as_bool()).unwrap_or(false) {
        (StatusCode::OK, Json(result)).into_response()
    } else {
        // 阻断（本地校验未通过）属预期业务结果 → 200，便于前端渲染清单；
        // 其它硬错误（draft_id 无效 / submit 失败）→ 400。
        let blocked = result
            .get("blocked")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let status = if blocked {
            StatusCode::OK
        } else {
            StatusCode::BAD_REQUEST
        };
        (status, Json(result)).into_response()
    }
}

/// `POST /api/ai/listing/batch/complete-and-publish`：批量一键补全并发布。
///
/// 对每个草稿跑 ⑤→⑥ 校验，仅通过者走单次 `import_products_v3`。返回聚合结果；
/// 有草稿被校验阻断（`blocked_count > 0`）时返回 200 + 阻断清单，便于前端渲染。
pub async fn listing_optimize_batch_complete_and_publish(Json(body): Json<Value>) -> Response {
    let ids: Vec<i64> = body
        .get("ids")
        .and_then(|v| v.as_array())
        .map(|a| a.iter().filter_map(|x| x.as_i64()).collect())
        .unwrap_or_default();
    let shop_id = body.get("shop_id").and_then(|v| v.as_i64()).unwrap_or(0);
    if ids.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "ok": false, "error": "未选择草稿" })),
        )
            .into_response();
    }
    let result = crate::ai_listing_optimize_batch_complete_and_publish(ids, shop_id).await;
    if result.get("ok").and_then(|v| v.as_bool()).unwrap_or(false) {
        (StatusCode::OK, Json(result)).into_response()
    } else {
        // 有草稿被本地校验阻断属预期业务结果 → 200；其它硬错误 → 400。
        let blocked = result
            .get("blocked")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let status = if blocked {
            StatusCode::OK
        } else {
            StatusCode::BAD_REQUEST
        };
        (status, Json(result)).into_response()
    }
}
