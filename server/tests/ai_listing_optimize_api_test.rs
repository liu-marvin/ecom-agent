//! P3 · 一键 AI 优化 handler 层回归护栏。
//!
//! 不调用真实 AI/Ozon 服务（测试环境无 AI 凭证，provider 会快速失败），
//! 只验证 3 个端点的**契约**：
//!
//! 1. `POST /api/ai/listing/optimize` → 202 + `{ok, run_id, trace_id}`（快速返回）；
//! 2. `GET /api/ai/listing/optimize/:run_id` → 200 + `{ok, run: {stages: {...}}}`；
//! 3. `POST /api/ai/listing/optimize/:run_id/rerun?stage=xxx` → 200（或 400 缺 stage）。
//!
//! 依赖 `ai_listing_optimization_runs` 表（P3-T1 已建），经临时 DATA_DIR 隔离。

use axum::extract::{Path, Query};
use axum::http::StatusCode;
use axum::Json;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::PathBuf;

use ai_tool_core::api::listing_optimize_handlers::{
    listing_optimize, listing_optimize_get, listing_optimize_rerun,
};

/// 全局测试锁：4 个测试共享 DATA_DIR + 全局 DB，必须串行执行，
/// 否则并发 `reset_for_test()` 会互相删库（lib.rs 测试同款 ENV_LOCK 模式）。
static TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn temp_data_dir() -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "ai-product-tool-listing-opt-test-{}",
        std::process::id()
    ));
    let _ = std::fs::create_dir_all(&dir);
    std::env::set_var("DATA_DIR", dir.to_str().unwrap());
    dir
}

fn reset_db() {
    temp_data_dir();
    ai_tool_core::db::reset_for_test();
}

/// 插入一条采集商品 + 草稿，返回 (product_id, draft_id)。
fn insert_product_and_draft() -> (i64, i64) {
    let now = chrono::Local::now().to_rfc3339();
    let pid = ai_tool_core::db::execute_vals_result(
        "INSERT INTO collected_products (title, description, images, category_name, my_price, collected_at) VALUES (?,?,?,?,?,?)",
        vec![
            json!("316不锈钢保温杯 500ml"),
            json!("轻便防漏，适合户外旅行。"),
            json!(["https://example.com/img1.jpg"]),
            json!("厨房用品"),
            json!(100.0f64),
            json!(now),
        ],
    )
    .unwrap();

    let did = ai_tool_core::db::execute_vals_result(
        "INSERT INTO listing_drafts (product_id, shop_id, offer_id, name, description, status, created_at, updated_at) VALUES (?,?,?,?,?,?,?,?)",
        vec![
            json!(pid),
            json!(0i64),
            json!("APT-TEST"),
            json!("316不锈钢保温杯 500ml"),
            json!("轻便防漏，适合户外旅行。"),
            json!("pending"),
            json!(now.clone()),
            json!(now),
        ],
    )
    .unwrap();
    (pid, did)
}

/// 从 axum Response 解析 JSON。
async fn response_json(resp: axum::response::Response) -> Value {
    let body = axum::body::to_bytes(resp.into_body(), 1024 * 1024)
        .await
        .unwrap();
    serde_json::from_slice(&body).unwrap_or(json!({}))
}

#[tokio::test]
async fn test_listing_optimize_flow_202_then_get_then_rerun() {
    let _g = TEST_LOCK.lock().unwrap();
    reset_db();
    let (pid, did) = insert_product_and_draft();

    // 1) POST optimize → 202 + {ok, run_id, trace_id}。
    let resp = listing_optimize(Json(json!({
        "product_id": pid,
        "draft_id": did,
        "shop_id": 0,
        "force_rerun": false,
    })))
    .await;
    assert_eq!(resp.status(), StatusCode::ACCEPTED, "创建 run 应 202");
    let v = response_json(resp).await;
    assert_eq!(v["ok"].as_bool(), Some(true));
    let run_id = v["run_id"].as_str().unwrap().to_string();
    assert!(!v["trace_id"].as_str().unwrap_or("").is_empty());
    assert!(!run_id.is_empty());

    // 2) GET run → 200 + {ok, run: {stages: {vision, category, attributes, params}}}。
    let resp = listing_optimize_get(Path(run_id.clone())).await;
    assert_eq!(resp.status(), StatusCode::OK, "查询 run 应 200");
    let v = response_json(resp).await;
    assert_eq!(v["ok"].as_bool(), Some(true));
    let run = &v["run"];
    assert_eq!(run["run_id"].as_str(), Some(run_id.as_str()));
    for stage in ["vision", "category", "attributes", "params"] {
        assert!(
            run["stages"][stage].is_object(),
            "stages.{} 应存在: {}",
            stage,
            v
        );
    }
    // 后台编排可能已完成（无 AI 凭证时各段失败落库）或仍在跑——只验证结构，不验证成功。

    // 3) POST rerun?stage=vision → 200（run 存在即可，不要求成功）。
    let q = HashMap::from([("stage".to_string(), "vision".to_string())]);
    let resp = listing_optimize_rerun(Path(run_id), Query(q)).await;
    assert_eq!(resp.status(), StatusCode::OK, "重跑已存在 run 应 200");
    let v = response_json(resp).await;
    assert_eq!(v["ok"].as_bool(), Some(true));
    assert_eq!(v["rerun_stage"].as_str(), Some("vision"));
}

#[tokio::test]
async fn test_listing_optimize_rerun_missing_stage_400() {
    let _g = TEST_LOCK.lock().unwrap();
    reset_db();
    let (pid, did) = insert_product_and_draft();
    // 先创建 run。
    let resp = listing_optimize(Json(json!({
        "product_id": pid,
        "draft_id": did,
        "shop_id": 0,
        "force_rerun": false,
    })))
    .await;
    assert_eq!(resp.status(), StatusCode::ACCEPTED);
    let v = response_json(resp).await;
    let run_id = v["run_id"].as_str().unwrap().to_string();

    // 缺 stage → 400。
    let q = HashMap::new();
    let resp = listing_optimize_rerun(Path(run_id), Query(q)).await;
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST, "缺 stage 应 400");
    let v = response_json(resp).await;
    assert_eq!(v["ok"].as_bool(), Some(false));
}

#[tokio::test]
async fn test_listing_optimize_get_missing_run_404() {
    let _g = TEST_LOCK.lock().unwrap();
    reset_db();
    let resp = listing_optimize_get(Path("no-such-run".to_string())).await;
    assert_eq!(resp.status(), StatusCode::NOT_FOUND, "不存在的 run 应 404");
    let v = response_json(resp).await;
    assert_eq!(v["ok"].as_bool(), Some(false));
}

#[tokio::test]
async fn test_listing_optimize_rerun_missing_run_404() {
    let _g = TEST_LOCK.lock().unwrap();
    reset_db();
    let q = HashMap::from([("stage".to_string(), "vision".to_string())]);
    let resp = listing_optimize_rerun(Path("no-such-run".to_string()), Query(q)).await;
    assert_eq!(
        resp.status(),
        StatusCode::NOT_FOUND,
        "重跑不存在的 run 应 404"
    );
    let v = response_json(resp).await;
    assert_eq!(v["ok"].as_bool(), Some(false));
    assert!(v["error"].as_str().unwrap_or("").contains("run 不存在"));
}

#[tokio::test]
async fn test_listing_optimize_invalid_body_400() {
    let _g = TEST_LOCK.lock().unwrap();
    reset_db();
    // 无 product_id/draft_id → 400。
    let resp = listing_optimize(Json(json!({ "shop_id": 0 }))).await;
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST, "无效 body 应 400");
    let v = response_json(resp).await;
    assert_eq!(v["ok"].as_bool(), Some(false));
}
