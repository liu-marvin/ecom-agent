//! 回归护栏：打包态外链打开端点 `POST /api/open-external` 已注册且会拒绝危险 URL。
//!
//! 只覆盖拒绝路径——合法 URL 会真的唤起系统浏览器，不适合在 CI 里跑。
//! 打开动作本身由 `application::external_browser` 的单测与本地冒烟验证覆盖。

use axum::body::Body;
use axum::http::{header::CONTENT_TYPE, Request, StatusCode};
use axum::Router;
use tower::ServiceExt;

async fn post_url(url: &str) -> axum::response::Response {
    let req = Request::builder()
        .method("POST")
        .uri("/api/open-external")
        .header(CONTENT_TYPE, "application/json")
        .body(Body::from(serde_json::json!({ "url": url }).to_string()))
        .expect("构造请求失败");
    ai_tool_core::api::register_routes(Router::new())
        .oneshot(req)
        .await
        .expect("路由应可用")
}

#[tokio::test]
async fn rejects_non_http_scheme() {
    let resp = post_url("javascript:alert(1)").await;
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn rejects_empty_url() {
    let resp = post_url("").await;
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn rejects_scheme_relative_url() {
    let resp = post_url("//ozon.ru/product/1").await;
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
}
