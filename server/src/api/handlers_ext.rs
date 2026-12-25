//! 扩展相关 HTTP handler（M7-T3 / M7-T4 服务端部分）。
//!
//! - `issue_session`：签发一次性本地会话 token（决策 #2 收敛：扩展账号改为 M1 签发的一次性
//!   本地会话，移除 login/register）。GET `/api/session/issue`。
//! - `receive_extension_products`：接收浏览器扩展 push 的采集结果，校验会话 token 后写入
//!   `ExtensionCollector` 共享 inbox。POST `/api/browser-sync/products`。
//!
//! 设计依据：docs/refactor_m7_design.md（决策 #2 扩展账号收敛 / 决策 #3 四端合并）。
//!
//! 注意：本文件与 `collector_port::adapters::extension_collector` 存在双向类型引用
//! （`ScrapedProduct` 在此定义、`ExtensionCollector` 在此调用），Rust 单 crate 内模块级
//! 互引用可正常解析，无编译期循环问题。
use std::sync::OnceLock;

use axum::extract::Json;
use axum::http::{HeaderMap, StatusCode};
use axum::response::IntoResponse;
use chrono::Utc;
use rand::distributions::Alphanumeric;
use rand::Rng;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::sync::Mutex;

use crate::collector_port::adapters::extension_collector::ExtensionCollector;

/// 一次性会话有效期（秒）：1 小时。
const SESSION_TTL_SECS: i64 = 3600;

/// 签发的会话 token 载荷（仅进程内存，单例存储）。
#[derive(Clone, Serialize)]
pub struct SessionToken {
    pub token: String,
    pub expires_at: i64,
}

/// 扩展推送的商品（字段全 `Option` 以兼容扩展任意字段组合）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScrapedProduct {
    pub title: Option<String>,
    pub url: Option<String>,
    pub price: Option<f64>,
    pub currency: Option<String>,
    pub image_url: Option<String>,
    pub extra: Option<std::collections::HashMap<String, String>>,
}

/// 扩展推送请求体。
#[derive(Debug, Deserialize)]
pub struct ExtensionPush {
    pub products: Vec<ScrapedProduct>,
}

/// 接收回执。
#[derive(Debug, Serialize)]
pub struct AcceptReceipt {
    pub accepted: usize,
}

/// 进程内唯一会话存储：仅保存最近一次签发的 token（一次性，覆盖式）。
static SESSION: OnceLock<Mutex<Option<SessionToken>>> = OnceLock::new();

/// 获取进程内会话存储单例。
fn session_store() -> &'static Mutex<Option<SessionToken>> {
    SESSION.get_or_init(|| Mutex::new(None))
}

/// GET `/api/session/issue` —— 签发一次性本地会话。
///
/// 用既有 `rand`(0.8) 生成 32 位字母数字 token；`expires_at = now + 3600s`；
/// token 存入进程内单例，供 `receive_extension_products` 比对。零新依赖（复用 rand / chrono）。
pub async fn issue_session() -> Json<SessionToken> {
    let expires_at = Utc::now().timestamp() + SESSION_TTL_SECS;
    let token: String = rand::thread_rng()
        .sample_iter(&Alphanumeric)
        .take(32)
        .map(char::from)
        .collect();

    let session = SessionToken {
        token: token.clone(),
        expires_at,
    };
    *session_store().lock().await = Some(session.clone());
    Json(session)
}

/// POST `/api/browser-sync/products` —— 接收扩展采集结果。
///
/// 校验请求头 `X-Session-Token` 与签发 token 一致（且未过期），否则返回 401；
/// 校验通过后把 `products` 推送进 `ExtensionCollector` 共享 inbox，返回 `{ accepted }`。
///
/// 返回类型用 `impl IntoResponse`（而非字面 `Json<AcceptReceipt>`）以正确返回 401；
/// 成功路径仍是 `Json<AcceptReceipt>`，与契约一致。
pub async fn receive_extension_products(
    headers: HeaderMap,
    Json(body): Json<ExtensionPush>,
) -> impl IntoResponse {
    let provided = headers
        .get("X-Session-Token")
        .and_then(|v| v.to_str().ok())
        .map(|s| s.to_string());

    let valid = {
        let guard = session_store().lock().await;
        match (&*guard, provided) {
            (Some(stored), Some(provided)) => {
                stored.token == provided && stored.expires_at > Utc::now().timestamp()
            }
            _ => false,
        }
    };

    if !valid {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({ "error": "invalid or expired session token" })),
        )
            .into_response();
    }

    let accepted = body.products.len();
    ExtensionCollector::global().push(body.products).await;
    (StatusCode::OK, Json(AcceptReceipt { accepted })).into_response()
}

/// POST `/api/ai/attributes/fill` —— AI 智能填充 Ozon 商品属性。
///
/// body: `{ product_info: {...}, shop_id?: number }`
/// 经 `crate::ai_fill_attributes_api` shim 调用 `AttributeFillService::fill`。
/// 返回 `{ ok, description_category_id, type_id, attributes: [...], complex_attributes: [], confidence }`。
pub async fn ai_fill_attributes(Json(body): Json<Value>) -> impl IntoResponse {
    let result = crate::ai_fill_attributes_api(&body).await;
    Json(result)
}

/// POST `/api/ai/params/fill` —— AI 填充「属性参数」面板的补充字段。
///
/// body: `{ product_info: {...}, product_id?: number, shop_id?: number }`
/// 经 `crate::ai_fill_params_api` shim 调用 `AttributeFillService::fill_params_entry`。
/// 返回 `{ ok, params: { 字段名: 值, ... }, filled_count }`。
pub async fn ai_fill_params(Json(body): Json<Value>) -> impl IntoResponse {
    let result = crate::ai_fill_params_api(&body).await;
    Json(result)
}

/// POST `/api/pdd/channel/reset` —— 人工完成滑块验证后显式复位 PDD 通道。
///
/// 三态归零并进入 smoke（绝不直接 enabled）；后续须靠一次成功冒烟才回 enabled。
/// 该入口只能由用户主动调用，窗口重建 / 自愈不得触发。
pub async fn pdd_channel_reset() -> Json<Value> {
    crate::pdd_source_collector::pdd_channel_human_reset();
    Json(json!({ "ok": true, "state": "smoke" }))
}
