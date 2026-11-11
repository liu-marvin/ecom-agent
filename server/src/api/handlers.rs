//! HTTP handler 函数（原 `main.rs` 64–304，逐字节平移）。
//!
//! 行为等价：所有 handler 的入参、返回形态、响应 JSON 与 M1 前完全一致。
//! 16 个原「同步 shim」调用点已追加 `.await`（lib.rs 对应 shim 在 M1 改为 async）。
//! 其余已为 async 的调用点（run/stop/source/add_source/pricing/list/batch_list/
//! exchange 等）保持不变。
//!
//! 设计依据：docs/refactor_m1_design.md §1.1 / §3.1。
use crate as core;
use axum::extract::{Path, Query};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use reqwest::header::CONTENT_TYPE;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::time::Duration;
use url::Url;

pub async fn health() -> Json<Value> {
    Json(json!({ "ok": true }))
}

/// 在系统默认浏览器打开外部链接（不依赖 Tauri IPC 的兜底路径）。
///
/// 只做参数转发与错误码映射，URL 校验与打开动作在 application 层。
pub async fn open_external(Json(b): Json<Value>) -> Response {
    let url = b.get("url").and_then(|v| v.as_str()).unwrap_or("");
    match core::open_external_url(url) {
        Ok(()) => Json(json!({ "ok": true })).into_response(),
        Err(msg) => (
            StatusCode::BAD_REQUEST,
            Json(json!({ "ok": false, "error": msg })),
        )
            .into_response(),
    }
}

pub async fn get_config() -> Json<Value> {
    Json(core::config_get())
}

pub async fn set_config(Json(b): Json<Value>) -> Json<Value> {
    Json(core::config_set(&b))
}

pub async fn tasks_list() -> Json<Value> {
    Json(json!(core::list_tasks().await))
}

pub async fn task_create(Json(b): Json<Value>) -> Json<Value> {
    Json(core::create_task(&b).await)
}

pub async fn task_get(Path(id): Path<i64>) -> Json<Value> {
    Json(
        core::get_task(id)
            .await
            .unwrap_or(json!({ "error": "not found" })),
    )
}

/// `enable_ai=true` 时叠加 AI 相关性信号；不传 body 等价普通采集。
/// 用 `Option<Json<_>>` 是为了兼容旧前端「POST 无请求体」的调用方式。
pub async fn task_run(Path(id): Path<i64>, body: Option<Json<Value>>) -> Json<Value> {
    let enable_ai = body
        .and_then(|Json(b)| b.get("enable_ai").and_then(|v| v.as_bool()))
        .unwrap_or(false);
    Json(core::run_task(id, Some(enable_ai)).await)
}

pub async fn task_stop(Path(id): Path<i64>) -> Json<Value> {
    Json(core::stop_task(id).await)
}

pub async fn task_copy(Path(id): Path<i64>) -> Json<Value> {
    Json(core::copy_task(id).await)
}

pub async fn task_source(Path(id): Path<i64>, Json(b): Json<Value>) -> Json<Value> {
    let product_ids = b
        .get("product_ids")
        .map(|v| v.as_array())
        .flatten()
        .map(|a| a.iter().filter_map(|x| x.as_i64()).collect::<Vec<i64>>());
    // 默认两个平台都补：单一平台货源是合法结果，但不应因调用方没传 platform 就只跑 1688。
    let platform = b.get("platform").and_then(|v| v.as_str()).unwrap_or("both");
    Json(core::run_source_collection(id, product_ids, platform).await)
}

pub async fn task_delete(Path(id): Path<i64>) -> Json<Value> {
    core::delete_task(id).await;
    Json(json!({ "ok": true }))
}

pub async fn products_list(Query(q): Query<HashMap<String, String>>) -> Json<Value> {
    Json(core::list_products(&q).await)
}

pub async fn products_clear(Query(q): Query<HashMap<String, String>>) -> Json<Value> {
    // 未传 task_id 时清空全部商品；传入时仅清空该任务的商品。
    // 注意：不能简单 unwrap_or(0)，否则会把缺省值当成 task_id=0 的条件删除，导致全部数据无法清空。
    let task_id = q.get("task_id").and_then(|s| s.parse::<i64>().ok());
    core::clear_products(task_id).await;
    Json(json!({ "ok": true }))
}

pub async fn products_export(Query(q): Query<HashMap<String, String>>) -> impl IntoResponse {
    let csv = core::export_products(&q).await;
    Response::builder()
        .header("Content-Type", "text/csv; charset=utf-8")
        .header(
            "Content-Disposition",
            "attachment; filename=\"products.csv\"",
        )
        .body(csv)
        .unwrap()
}

pub async fn product_get(Path(id): Path<i64>) -> Json<Value> {
    match core::get_product(id).await {
        Some(p) => Json(json!({ "ok": true, "product": p })),
        None => Json(json!({ "ok": false, "error": "not found" })),
    }
}

pub async fn product_delete(Path(id): Path<i64>) -> Json<Value> {
    core::delete_product(id).await;
    Json(json!({ "ok": true }))
}

pub async fn sources(Path(id): Path<i64>) -> Json<Value> {
    Json(json!(core::get_sources(id).await))
}

pub async fn select_source(Path(id): Path<i64>, Json(b): Json<Value>) -> Json<Value> {
    let sid = b.get("source_id").and_then(|v| v.as_i64()).unwrap_or(0);
    Json(core::select_source(id, sid).await)
}

pub async fn delete_source(Path((id, sid)): Path<(i64, i64)>) -> Json<Value> {
    Json(core::delete_source(id, sid).await)
}

pub async fn clear_sources(Path(id): Path<i64>) -> Json<Value> {
    Json(core::clear_sources(id).await)
}

pub async fn add_source(Path(id): Path<i64>, Json(b): Json<Value>) -> Json<Value> {
    Json(core::add_source(id, &b).await)
}

pub async fn pricing(Path(id): Path<i64>, Json(b): Json<Value>) -> Json<Value> {
    Json(core::update_pricing(id, &b).await)
}

pub async fn exchange_rate() -> Json<Value> {
    Json(core::exchange::rate_info())
}

pub async fn exchange_refresh() -> Json<Value> {
    Json(core::exchange::refresh_rate().await)
}

pub async fn product_list(Path(id): Path<i64>, Json(b): Json<Value>) -> Json<Value> {
    let shop_id = b.get("shop_id").and_then(|v| v.as_i64()).unwrap_or(0);
    Json(core::list_product(id, shop_id, &b).await)
}

pub async fn batch_list(Json(b): Json<Value>) -> Json<Value> {
    let ids: Vec<i64> = b
        .get("ids")
        .and_then(|v| v.as_array())
        .map(|a| a.iter().filter_map(|x| x.as_i64()).collect())
        .unwrap_or_default();
    let shop_id = b.get("shop_id").and_then(|v| v.as_i64()).unwrap_or(0);
    Json(core::batch_list(ids, shop_id).await)
}

pub async fn shops_list() -> Json<Value> {
    Json(json!(core::list_shops().await))
}

pub async fn shop_create(Json(b): Json<Value>) -> Json<Value> {
    let name = b.get("name").and_then(|v| v.as_str()).unwrap_or("");
    let cid = b.get("client_id").and_then(|v| v.as_str()).unwrap_or("");
    let key = b.get("api_key").and_then(|v| v.as_str()).unwrap_or("");
    Json(core::create_shop(name, cid, key).await)
}

pub async fn shop_delete(Path(id): Path<i64>) -> Json<Value> {
    match core::delete_shop(id).await {
        Ok(n) if n > 0 => Json(json!({ "ok": true, "deleted": n })),
        Ok(_) => Json(json!({ "ok": false, "error": "店铺不存在或已被删除" })),
        Err(e) => Json(json!({ "ok": false, "error": e })),
    }
}

pub async fn llm_opt(Json(b): Json<Value>) -> Json<Value> {
    let title = b.get("title").and_then(|v| v.as_str()).unwrap_or("");
    let lang = b
        .get("target_lang")
        .and_then(|v| v.as_str())
        .unwrap_or("ru");
    Json(core::llm_optimize_api(title, lang).await)
}

pub async fn app_config_get_handler(Path(key): Path<String>) -> Json<Value> {
    Json(core::app_config_get(&key).await)
}

pub async fn app_config_set_handler(Path(key): Path<String>, Json(b): Json<Value>) -> Json<Value> {
    let is_encrypted = b
        .get("is_encrypted")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let value = b.get("value").cloned().unwrap_or(Value::Null);
    Json(core::app_config_set(&key, &value, is_encrypted).await)
}

pub async fn app_config_migrate_handler() -> Json<Value> {
    // 迁移端点必须读 config.json 文件（而非已被 DB 化的 config::load 结果），
    // 避免把 DB 里的值又写回 DB 造成"自我覆盖"。
    let cfg = core::config_read_file();
    Json(core::app_config_migrate(&cfg).await)
}

pub async fn collection_completeness(Path(id): Path<i64>) -> Json<Value> {
    Json(core::collection_completeness(id).await)
}

pub async fn collection_enrich(Path(id): Path<i64>) -> Json<Value> {
    Json(core::collection_enrich(id).await)
}

pub async fn ai_optimize_text(Json(b): Json<Value>) -> Json<Value> {
    let product_id = b.get("product_id").and_then(|v| v.as_i64()).unwrap_or(0);
    let field = b.get("field").and_then(|v| v.as_str()).unwrap_or("title");
    let context = b.get("context").cloned().unwrap_or(Value::Null);
    Json(core::ai_optimize_text(product_id, field, &context).await)
}

/// POST `/api/ai/meta/fill` —— AI 一键填充型号名称 / 主题标签 / 分类要点。
///
/// body: `{ product_info: {...}, product_id?: number }`
/// 经 `core::ai_fill_meta` shim 调用 `MetaFillService::fill`。
/// 返回 `{ ok, result: { model_name?, theme_tags, bullets: [{type,text}] } }`。
pub async fn ai_fill_meta(Json(b): Json<Value>) -> Json<Value> {
    let product_info = b.get("product_info").cloned().unwrap_or(Value::Null);
    let product_id = b.get("product_id").and_then(|v| v.as_i64()).unwrap_or(0);
    Json(core::ai_fill_meta(product_id, &product_info).await)
}

pub async fn ai_edit_image(Json(b): Json<Value>) -> Json<Value> {
    let product_id = b.get("product_id").and_then(|v| v.as_i64()).unwrap_or(0);
    Json(core::ai_edit_image(product_id, &b).await)
}

/// P4 批量改图：`{ items: [...] }` → 部分成功的逐条结果。
///
/// 始终 200——批量语义下「3 成 2 败」不是一个 HTTP 错误，
/// 调用方按 `results[i].ok` 分支即可。
pub async fn ai_edit_image_batch(Json(b): Json<Value>) -> Json<Value> {
    Json(core::ai_edit_image_batch(&b).await)
}

/// 把 [`core::ai::AiError`] 映射为 `(状态码, 统一错误 JSON)`。
///
/// 关键点：feature flag 关闭时走到这里是 **403 + `{"code":"DISABLED"}`**，
/// 而不是让请求打到模型再回一个语焉不详的 400。
fn ai_error_response(e: core::ai::AiError) -> Response {
    let status = StatusCode::from_u16(e.http_status()).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    (status, Json(e.to_error_value())).into_response()
}

/// P4 卖点图三段链：`POST /api/ai/selling-point-image`。
///
/// 受 `ai.flags.selling_point_image_enabled` 保护（默认关闭 → 403 DISABLED）。
/// 传 `{"stage":"image","trace_id":"..."}` 只重跑第 ③ 段。
pub async fn ai_selling_point_image(Json(b): Json<Value>) -> Response {
    match core::ai_selling_point_image(&b).await {
        Ok(v) => (StatusCode::OK, Json(v)).into_response(),
        Err(e) => ai_error_response(e),
    }
}

/// 读取一份卖点图草稿：`GET /api/ai/selling-point-image/:trace_id`。
pub async fn ai_selling_point_image_get(Path(trace_id): Path<String>) -> Response {
    match core::ai_selling_point_image_get(&trace_id).await {
        Ok(v) => (StatusCode::OK, Json(v)).into_response(),
        Err(e) => ai_error_response(e),
    }
}

/// P4 视觉理解：`POST /api/ai/vision/analyze`，受 `ai.flags.vision_enabled` 保护。
pub async fn ai_analyze_image(Json(b): Json<Value>) -> Response {
    match core::ai_analyze_image(&b).await {
        Ok(v) => (StatusCode::OK, Json(v)).into_response(),
        Err(e) => ai_error_response(e),
    }
}

pub async fn category_mapping_recommend(Json(b): Json<Value>) -> Json<Value> {
    let source = b
        .get("source_category")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    Json(core::category_mapping_recommend(source).await)
}

/// 上下文叶子级推荐：`POST /api/category-mappings/recommend-contextual`。
pub async fn category_mapping_recommend_contextual(Json(b): Json<Value>) -> Json<Value> {
    let product_info = b.get("product_info").cloned().unwrap_or(json!({}));
    let vision_json = b.get("vision_json").cloned().unwrap_or(json!({}));
    Json(core::category_mapping_recommend_contextual(&product_info, &vision_json).await)
}

pub async fn category_mapping_save(Json(b): Json<Value>) -> Json<Value> {
    Json(core::category_mapping_save(&b).await)
}

pub async fn category_mapping_list() -> Json<Value> {
    Json(core::category_mapping_list().await)
}

pub async fn listing_drafts_generate(Json(b): Json<Value>) -> Json<Value> {
    let product_ids: Vec<i64> = b
        .get("product_ids")
        .and_then(|v| v.as_array())
        .map(|a| a.iter().filter_map(|x| x.as_i64()).collect())
        .unwrap_or_default();
    let shop_id = b.get("shop_id").and_then(|v| v.as_i64()).unwrap_or(0);
    Json(core::listing_drafts_generate(product_ids, shop_id).await)
}

pub async fn listing_drafts_list(Query(q): Query<HashMap<String, String>>) -> Json<Value> {
    let mut filters = json!({});
    if let Some(sid) = q.get("shop_id").and_then(|s| s.parse::<i64>().ok()) {
        filters["shop_id"] = json!(sid);
    }
    if let Some(status) = q.get("status") {
        filters["status"] = json!(status);
    }
    Json(core::listing_drafts_list(&filters).await)
}

pub async fn listing_draft_get(Path(id): Path<i64>) -> Json<Value> {
    Json(core::listing_draft_get(id).await)
}

pub async fn listing_draft_update(Path(id): Path<i64>, Json(b): Json<Value>) -> Json<Value> {
    Json(core::listing_draft_update(id, &b).await)
}

pub async fn listing_draft_submit(Path(id): Path<i64>) -> Json<Value> {
    Json(core::listing_draft_submit(id).await)
}

pub async fn listing_drafts_batch_submit(Json(b): Json<Value>) -> Json<Value> {
    let ids: Vec<i64> = b
        .get("ids")
        .and_then(|v| v.as_array())
        .map(|a| a.iter().filter_map(|x| x.as_i64()).collect())
        .unwrap_or_default();
    Json(core::listing_drafts_batch_submit(ids).await)
}

pub async fn listing_draft_retry(Path(id): Path<i64>) -> Json<Value> {
    Json(core::listing_draft_retry(id).await)
}

pub async fn listing_draft_delete(Path(id): Path<i64>) -> Json<Value> {
    Json(core::listing_drafts_delete(vec![id]).await)
}

pub async fn listing_drafts_batch_delete(Json(b): Json<Value>) -> Json<Value> {
    let ids: Vec<i64> = b
        .get("ids")
        .and_then(|v| v.as_array())
        .map(|a| a.iter().filter_map(|x| x.as_i64()).collect())
        .unwrap_or_default();
    Json(core::listing_drafts_delete(ids).await)
}

pub async fn logistics_providers() -> Json<Value> {
    Json(core::logistics_providers())
}

pub async fn logistics_get() -> Json<Value> {
    Json(core::get_logistics_config())
}

pub async fn logistics_put(Json(b): Json<Value>) -> Json<Value> {
    Json(core::save_logistics_config(&b))
}

/// `POST /api/logistics/sync`：把随包最新物流数据合并进当前配置。
///
/// 合并含文件读写，放阻塞线程池执行，避免占住 async worker。
pub async fn logistics_sync() -> Json<Value> {
    match tokio::task::spawn_blocking(core::sync_logistics_data).await {
        Ok(v) => Json(v),
        Err(e) => Json(json!({ "ok": false, "error": format!("同步任务异常: {}", e) })),
    }
}

pub async fn logistics_price(Json(b): Json<Value>) -> Json<Value> {
    let provider = b
        .get("provider")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
        .unwrap_or_default();
    let method = b
        .get("method")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
        .unwrap_or_default();
    let weight = b.get("weight").and_then(|v| v.as_f64()).unwrap_or(0.0);
    let length = b.get("length").and_then(|v| v.as_f64()).unwrap_or(0.0);
    let width = b.get("width").and_then(|v| v.as_f64()).unwrap_or(0.0);
    let height = b.get("height").and_then(|v| v.as_f64()).unwrap_or(0.0);
    Json(core::logistics_price(
        &provider, &method, weight, length, width, height,
    ))
}

/// 尾程运费试算 handler：接收重量、尺寸、目的地区域，调用 logistics::calculate_tail 返回结果。
pub async fn logistics_tail_price(Json(b): Json<Value>) -> Json<Value> {
    let weight = b.get("weight").and_then(|v| v.as_f64()).unwrap_or(0.0);
    let length = b.get("length").and_then(|v| v.as_f64()).unwrap_or(0.0);
    let width = b.get("width").and_then(|v| v.as_f64()).unwrap_or(0.0);
    let height = b.get("height").and_then(|v| v.as_f64()).unwrap_or(0.0);
    let region = b
        .get("region")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
        .unwrap_or_default();
    Json(core::logistics_tail_price(
        weight, length, width, height, &region,
    ))
}

pub async fn commission_rate(Json(b): Json<Value>) -> Json<Value> {
    let cat = b.get("category_id").and_then(|v| v.as_i64()).unwrap_or(0);
    Json(core::ozon_commission_rate(cat).await)
}

/// 图片代理：移动端 WebView 无法直接加载 Ozon/1688 等外部 HTTPS/HTTP 图片
/// （iOS ATS 拦截 http、Android 网络/防盗链限制），统一经同源 /api/proxy-image 获取，
/// 由 Rust 后端（拥有完整网络能力与 TLS 栈）服务端拉取后回传，规避上述平台限制。
/// 仅允许 http(s) 协议，避免 file:// 等造成 SSRF；限制体积与超时，防止资源耗尽。
pub async fn proxy_image(Query(q): Query<HashMap<String, String>>) -> impl IntoResponse {
    let url = match q.get("url") {
        Some(u) if !u.is_empty() => u.clone(),
        _ => return (StatusCode::BAD_REQUEST, "missing url").into_response(),
    };
    // 仅放行 http(s)，阻止 file:// / ftp:// 等非常规协议（SSRF 防护）
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        return (StatusCode::BAD_REQUEST, "only http(s) allowed").into_response();
    }

    let client = crate::egress::direct_builder()
        .timeout(Duration::from_secs(20))
        .build()
        .unwrap_or_else(|_| crate::egress::direct_client());

    // 浏览器化请求头，规避 Ozon/1688 基于 Referer/UA 的防盗链拦截
    let origin = Url::parse(&url)
        .ok()
        .and_then(|u| u.host_str().map(|h| format!("{}://{}", u.scheme(), h)))
        .unwrap_or_default();

    let resp = client
        .get(&url)
        .header(
            "User-Agent",
            "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/120.0.0.0 Safari/537.36",
        )
        .header(
            "Accept",
            "image/avif,image/webp,image/apng,image/*,*/*;q=0.8",
        )
        .header("Referer", origin)
        .send()
        .await;

    let resp = match resp {
        Ok(r) => r,
        Err(e) => {
            log::warn!("[proxy-image] 上游请求失败: {} -> {}", url, e);
            return (StatusCode::BAD_GATEWAY, "upstream request failed").into_response();
        }
    };

    if !resp.status().is_success() {
        return (
            StatusCode::BAD_GATEWAY,
            format!("upstream status {}", resp.status().as_u16()),
        )
            .into_response();
    }

    // 先按 Content-Length 粗筛，再读取；双重限制，避免超大图片撑爆内存
    // 先提取 Content-Type（resp 随后会被 .bytes() 消费，必须在消费前读取）
    let content_type = resp
        .headers()
        .get(CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("application/octet-stream")
        .to_string();

    if let Some(len) = resp.content_length() {
        if len > 16 * 1024 * 1024 {
            return (StatusCode::BAD_GATEWAY, "image too large").into_response();
        }
    }
    let bytes = match resp.bytes().await {
        Ok(b) => b,
        Err(e) => {
            log::warn!("[proxy-image] 读取响应失败: {}", e);
            return (StatusCode::BAD_GATEWAY, "read failed").into_response();
        }
    };
    if bytes.len() > 16 * 1024 * 1024 {
        return (StatusCode::BAD_GATEWAY, "image too large").into_response();
    }

    Response::builder()
        .status(StatusCode::OK)
        .header("Content-Type", content_type)
        .header("Cache-Control", "public, max-age=86400")
        .header("Access-Control-Allow-Origin", "*")
        .body(axum::body::Body::from(bytes))
        .unwrap()
        .into_response()
}

/// P1：Ozon 类目树 reverse lookup 转发到 `category_tree_handlers`。
pub async fn category_tree_lookup(Path(id): Path<i64>) -> Json<Value> {
    super::category_tree_handlers::category_tree_lookup(Path(id)).await
}
