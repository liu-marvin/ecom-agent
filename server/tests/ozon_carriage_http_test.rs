//! OGL carriage HTTP 层冒烟：不绑定端口、不依赖真实 Seller API。
//!
//! 用 `Router::oneshot` 直接驱动路由，验证 8 个新端点在无凭证的隔离 DATA_DIR 下
//! 都返回 200 + 可解析 JSON，并走「未配置凭证」降级而不是误发真实请求。
//! 同时守住 Query / Path / Json 三类 extractor 与路由注册不冲突（若某路由漏注册，
//! ServeDir fallback 会返回非 JSON，断言立即失败）。
use ai_tool_core::api::register_routes;
use axum::body::{to_bytes, Body};
use axum::http::{header::CONTENT_TYPE, Method, Request, StatusCode};
use axum::Router;
use serde_json::Value;
use std::time::{SystemTime, UNIX_EPOCH};
use tower::ServiceExt;

fn isolate_data_dir() {
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("ai-product-tool-test-{}-carriage-http", ts));
    std::fs::create_dir_all(&dir).unwrap();
    std::env::set_var("DATA_DIR", &dir);
}

async fn call(method: Method, uri: &str, body: &str) -> (StatusCode, Value) {
    let app = register_routes(Router::new());
    let req = Request::builder()
        .method(method)
        .uri(uri)
        .header(CONTENT_TYPE, "application/json")
        .body(Body::from(body.to_string()))
        .unwrap();
    let resp = app.oneshot(req).await.unwrap();
    let status = resp.status();
    let bytes = to_bytes(resp.into_body(), usize::MAX).await.unwrap();
    let json: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, json)
}

#[tokio::test]
async fn ogl_carriage_endpoints_degrade_without_credentials() {
    isolate_data_dir();

    let create_body = r#"{"shop_id":1,"delivery_method_id":12,"confirmed":true,
        "first_mile_from_time":"09:00","first_mile_to_time":"18:00"}"#;
    let cases: Vec<(Method, &str, &str)> = vec![
        (Method::GET, "/api/ozon/carriage/deliveries?shop_id=1", "{}"),
        (Method::GET, "/api/ozon/carriages?shop_id=1&limit=5", "{}"),
        (Method::GET, "/api/ozon/carriages/42?shop_id=1", "{}"),
        (Method::POST, "/api/ozon/carriages", create_body),
        (
            Method::POST,
            "/api/ozon/carriages/42/approve",
            r#"{"shop_id":1}"#,
        ),
        (
            Method::POST,
            "/api/ozon/carriages/42/cancel",
            r#"{"shop_id":1}"#,
        ),
        (
            Method::POST,
            "/api/ozon/carriages/42/pass",
            r#"{"shop_id":1,"vehicle_number":"A12345"}"#,
        ),
        (Method::GET, "/api/ozon/carriages/42/labels?shop_id=1", "{}"),
    ];

    for (method, uri, body) in cases {
        let (status, json) = call(method.clone(), uri, body).await;
        assert_eq!(status, StatusCode::OK, "{} 应返回 200", uri);
        assert!(
            json.is_object(),
            "{} 响应应为 JSON 对象（路由可能漏注册而落到静态 fallback），实际 {:?}",
            uri,
            json
        );
        assert_eq!(json["ok"], false, "{} 无凭证时应降级，实际 {:?}", uri, json);
        assert!(
            json["error"].as_str().unwrap_or("").contains("凭证"),
            "{} 应给出凭证提示，实际 {:?}",
            uri,
            json
        );
    }
}
