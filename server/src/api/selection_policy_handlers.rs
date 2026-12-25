//! 选品策略包 HTTP Handler：路由提取、上下文透传与响应装配（零业务逻辑、零 SQL、零 panic）。

use axum::{
    body::Body,
    extract::{Extension, Path, Query},
    http::{header, HeaderMap, HeaderValue, StatusCode},
    response::{IntoResponse, Response},
    Json,
};
use platform_spi::{ExecutionContext, MetricValue};
use selection_core::{SelectionPolicy, SelectionPolicyRecord, StoreError};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::application::selection_policy_service::SelectionPolicyService;

/// 内置门禁插件白名单（与 `GateEngine::with_builtins()` 一致）。
fn known_plugins() -> Vec<String> {
    selection_core::gate::GateEngine::with_builtins()
        .registry()
        .known_ids()
        .into_iter()
        .map(str::to_string)
        .collect()
}

fn init_service() -> Result<SelectionPolicyService, Response> {
    SelectionPolicyService::instance().map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
            .into_response()
    })
}

/// 从策略门禁提取供列表页展示的阈值摘要（避免前端硬编码与模板漂移）。
fn policy_thresholds(policy: &SelectionPolicy) -> Value {
    let find = |metric: &str| {
        policy
            .gates
            .iter()
            .find(|g| g.enabled && g.metric.as_deref() == Some(metric))
            .and_then(|g| g.value.as_ref())
    };
    let as_i64 = |v: Option<&MetricValue>| match v {
        Some(MetricValue::Int(i)) => Some(*i),
        Some(MetricValue::Decimal(d)) => d.to_string().parse::<i64>().ok(),
        _ => None,
    };
    let as_f64 = |v: Option<&MetricValue>| match v {
        Some(MetricValue::Decimal(d)) => d.to_string().parse::<f64>().ok(),
        Some(MetricValue::Int(i)) => Some(*i as f64),
        _ => None,
    };
    json!({
        "min_profit_margin": as_f64(find("post.expected_margin")),
        "max_competition_count": as_i64(find("competition.count")),
        "max_return_cancel_rate": as_f64(find("risk.return_cancel_rate")),
        "min_monthly_sales": as_i64(find("demand.monthly_sales")),
    })
}

fn store_err_response(id: &str, err: StoreError) -> Response {
    match err {
        StoreError::NotFound(_) => (
            StatusCode::NOT_FOUND,
            Json(json!({ "error": format!("策略 {id} 不存在") })),
        )
            .into_response(),
        StoreError::Conflict(msg) => {
            (StatusCode::BAD_REQUEST, Json(json!({ "error": msg }))).into_response()
        }
        StoreError::Serialization(msg) => {
            (StatusCode::BAD_REQUEST, Json(json!({ "error": msg }))).into_response()
        }
        StoreError::Validation(errors) => (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": errors.join("；"), "errors": errors })),
        )
            .into_response(),
        e => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
            .into_response(),
    }
}

/// 清洗导出文件名，仅保留 ASCII 字母/数字/`-`/`_`，防止 Header 注入或非法 HeaderValue panic。
pub(crate) fn sanitize_filename_id(id: &str) -> String {
    let clean: String = id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .take(80)
        .collect();
    if clean.is_empty() {
        "policy".to_string()
    } else {
        clean
    }
}

/// 列表查询参数。
#[derive(Deserialize)]
pub struct ListPoliciesQuery {
    pub platform: Option<String>,
}

/// 导入响应：成功返回策略记录，失败返回错误清单。
#[derive(Serialize)]
pub struct ImportPolicyResponse {
    pub success: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub policy: Option<SelectionPolicyRecord>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub errors: Option<Vec<String>>,
}

/// GET /api/selection/policies?platform=ozon
pub async fn list_selection_policies(
    Extension(ctx): Extension<ExecutionContext>,
    Query(query): Query<ListPoliciesQuery>,
) -> impl IntoResponse {
    let service = match init_service() {
        Ok(s) => s,
        Err(resp) => return resp,
    };
    match service.list(&ctx, query.platform.as_deref()).await {
        Ok(policies) => {
            let items: Vec<Value> = policies
                .into_iter()
                .map(|rec| {
                    let thresholds = policy_thresholds(&rec.policy);
                    json!({
                        "policy_id": rec.policy.policy_id,
                        "name": rec.policy.name,
                        "platform": rec.policy.platform.as_str(),
                        "builtin": rec.policy.builtin,
                        "description": rec.policy.description,
                        "pricing_basis_chain": rec.policy.pricing_basis_chain,
                        "gates_count": rec.policy.gates.len(),
                        "scoring_plugin": rec.policy.scoring.plugin,
                        "min_profit_margin": thresholds["min_profit_margin"],
                        "max_competition_count": thresholds["max_competition_count"],
                        "max_return_cancel_rate": thresholds["max_return_cancel_rate"],
                        "min_monthly_sales": thresholds["min_monthly_sales"],
                        "created_at": rec.created_at.to_rfc3339(),
                        "updated_at": rec.updated_at.to_rfc3339(),
                    })
                })
                .collect();
            Json(json!({ "items": items })).into_response()
        }
        Err(e) => store_err_response("", e),
    }
}

/// POST /api/selection/policies
pub async fn create_selection_policy(
    Extension(ctx): Extension<ExecutionContext>,
    Json(payload): Json<SelectionPolicy>,
) -> impl IntoResponse {
    let service = match init_service() {
        Ok(s) => s,
        Err(resp) => return resp,
    };
    let plugins = known_plugins();
    let plugin_refs: Vec<&str> = plugins.iter().map(String::as_str).collect();
    let errors = payload.validation_errors(&plugin_refs);
    if !errors.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": errors.join("；"), "errors": errors })),
        )
            .into_response();
    }
    let id = payload.policy_id.clone();
    match service.create(&ctx, payload).await {
        Ok(rec) => (
            StatusCode::CREATED,
            Json(json!({
                "policy_id": rec.policy.policy_id,
                "name": rec.policy.name,
                "builtin": rec.policy.builtin,
            })),
        )
            .into_response(),
        Err(StoreError::Conflict(msg)) => {
            (StatusCode::CONFLICT, Json(json!({ "error": msg }))).into_response()
        }
        Err(e) => store_err_response(&id, e),
    }
}

/// GET /api/selection/policies/:id
pub async fn get_selection_policy(
    Extension(ctx): Extension<ExecutionContext>,
    Path(id): Path<String>,
) -> impl IntoResponse {
    let service = match init_service() {
        Ok(s) => s,
        Err(resp) => return resp,
    };
    match service.get_or_export(&ctx, &id).await {
        Ok(policy) => Json(policy).into_response(),
        Err(e) => store_err_response(&id, e),
    }
}

/// PUT /api/selection/policies/:id
pub async fn update_selection_policy(
    Extension(ctx): Extension<ExecutionContext>,
    Path(id): Path<String>,
    Json(mut payload): Json<SelectionPolicy>,
) -> impl IntoResponse {
    payload.policy_id = id.clone();
    let service = match init_service() {
        Ok(s) => s,
        Err(resp) => return resp,
    };
    let plugins = known_plugins();
    let plugin_refs: Vec<&str> = plugins.iter().map(String::as_str).collect();
    let errors = payload.validation_errors(&plugin_refs);
    if !errors.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": errors.join("；"), "errors": errors })),
        )
            .into_response();
    }
    match service.update(&ctx, payload).await {
        Ok(rec) => Json(json!({
            "policy_id": rec.policy.policy_id,
            "name": rec.policy.name,
            "builtin": rec.policy.builtin,
        }))
        .into_response(),
        Err(e) => store_err_response(&id, e),
    }
}

/// DELETE /api/selection/policies/:id
pub async fn delete_selection_policy(
    Extension(ctx): Extension<ExecutionContext>,
    Path(id): Path<String>,
) -> impl IntoResponse {
    let service = match init_service() {
        Ok(s) => s,
        Err(resp) => return resp,
    };
    match service.delete(&ctx, &id).await {
        Ok(_) => Json(json!({ "deleted": id })).into_response(),
        Err(e) => store_err_response(&id, e),
    }
}

/// GET /api/selection/policies/:id/export
pub async fn export_selection_policy(
    Extension(ctx): Extension<ExecutionContext>,
    Path(id): Path<String>,
) -> impl IntoResponse {
    let service = match init_service() {
        Ok(s) => s,
        Err(resp) => return resp,
    };
    let policy = match service.get_or_export(&ctx, &id).await {
        Ok(p) => p,
        Err(e) => return store_err_response(&id, e),
    };
    let json_str = match policy.to_json_pretty() {
        Ok(s) => s,
        Err(e) => {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": format!("序列化策略失败：{e}") })),
            )
                .into_response();
        }
    };
    let safe_id = sanitize_filename_id(&id);
    let mut headers = HeaderMap::new();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json; charset=utf-8"),
    );
    if let Ok(disp) =
        HeaderValue::from_str(&format!("attachment; filename=\"{safe_id}.policy.json\""))
    {
        headers.insert(header::CONTENT_DISPOSITION, disp);
    }
    (StatusCode::OK, headers, Body::from(json_str)).into_response()
}

/// POST /api/selection/policies/import
/// 手工解析请求体：无论非法 JSON、字段缺失还是语义校验失败，都统一返回
/// HTTP 400 + `{ success: false, errors: string[] }` 逐字段中文错误清单。
pub async fn import_selection_policy(
    Extension(ctx): Extension<ExecutionContext>,
    body: String,
) -> impl IntoResponse {
    let service = match init_service() {
        Ok(s) => s,
        Err(resp) => return resp,
    };
    let plugins = known_plugins();
    let plugin_refs: Vec<&str> = plugins.iter().map(String::as_str).collect();
    let bad_request = |errors: Vec<String>| {
        (
            StatusCode::BAD_REQUEST,
            Json(ImportPolicyResponse {
                success: false,
                policy: None,
                errors: Some(errors),
            }),
        )
            .into_response()
    };
    let raw_value: Value = match serde_json::from_str(&body) {
        Ok(v) => v,
        Err(e) => return bad_request(vec![format!("请求体不是合法 JSON：{e}")]),
    };
    let policy_json_text = match &raw_value {
        Value::String(s) => s.clone(),
        Value::Object(_) => raw_value.to_string(),
        _ => {
            return bad_request(vec![
                "导入内容必须是策略 JSON 对象或 JSON 字符串".to_string()
            ])
        }
    };
    let policy: SelectionPolicy = match serde_json::from_str(&policy_json_text) {
        Ok(p) => p,
        Err(e) => return bad_request(vec![format!("策略 JSON 解析失败：{e}")]),
    };
    match service.import_policy(&ctx, policy, &plugin_refs).await {
        Ok(rec) => Json(ImportPolicyResponse {
            success: true,
            policy: Some(rec),
            errors: None,
        })
        .into_response(),
        Err(StoreError::Validation(errors)) => bad_request(errors),
        Err(StoreError::Serialization(msg)) | Err(StoreError::Conflict(msg)) => {
            bad_request(vec![msg])
        }
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(ImportPolicyResponse {
                success: false,
                policy: None,
                errors: Some(vec![e.to_string()]),
            }),
        )
            .into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::sanitize_filename_id;

    #[test]
    fn test_sanitize_filename_id_strips_unsafe_chars() {
        assert_eq!(sanitize_filename_id("ozon-balanced-v1"), "ozon-balanced-v1");
        assert_eq!(sanitize_filename_id("my_policy_01"), "my_policy_01");
        assert_eq!(sanitize_filename_id("bad\"\r\n../id"), "badid");
        assert_eq!(sanitize_filename_id("纯中文策略"), "policy");
    }
}
