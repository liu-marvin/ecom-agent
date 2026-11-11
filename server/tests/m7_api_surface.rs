//! M7 回归护栏：两个新增服务端端点（M7-T3 一次性会话签发 / M7-T4 扩展采集接收）的
//! API 表面 + 功能行为。
//!
//! 设计依据：docs/refactor_m7_design.md（决策 #2 扩展账号收敛 / 决策 #3 四端合并）。
//!
//! A) 编译期 / 存在性守卫：
//!    - 引用 `ai_tool_core::api::handlers_ext::issue_session` 与
//!      `ai_tool_core::api::handlers_ext::receive_extension_products` 两个函数项，
//!      证明它们存在、路径正确、可见性为 `pub`；
//!    - 断言 `ai_tool_core::api::register_routes(axum::Router::new())` 可构建，
//!      证明路由注册无冲突（含两新路由 + security_headers 中间件 + ServeDir fallback）。
//!
//! B) 功能测试（axum oneshot / tower::ServiceExt，纯内存、无端口、无 SQLite、无 CDP）：
//!    1) GET  /api/session/issue           → 200，响应含非空 token 与 expires_at > now；
//!    2) POST /api/browser-sync/products（无 X-Session-Token 头）→ 401；
//!    3) POST /api/browser-sync/products（携带步骤 1 的 token）  → 200，accepted == 1；
//!    4) POST /api/browser-sync/products（携带错误 token）        → 401。
//!
//! 关键实现细节（避免编译失败 / 415 误判）：
//!    - axum 0.7 的 `Json` 提取器在缺少 `content-type: application/json` 时会先于 handler
//!      返回 415（Unsupported Media Type），故所有 POST 都必须带上该头；
//!    - 响应体读取用 `axum::body::to_bytes`（其参数类型即 `axum::body::Body`，与
//!      `Response::into_body()` 返回类型一致），无需引入 `hyper` dev 依赖；
//!    - oneshot 驱动来自 `tower::ServiceExt`（axum::ServiceExt 不含 oneshot），
//!      已在 Cargo.toml `[dev-dependencies]` 声明 `tower = "0.5"`。
//!
//! 注意：本测试不改动任何业务源码；不 bind 端口、不触网、不依赖前端 dist 目录存在。
use ai_tool_core::api::handlers_ext::{issue_session, receive_extension_products};
use ai_tool_core::api::register_routes;
use axum::body::{to_bytes, Body};
use axum::http::{Method, Request, StatusCode};
use axum::Router;
use serde_json::Value;
use tower::ServiceExt; // 提供 Router::oneshot（消费 self，无需 mut）

// ---------- A) 编译期 / 存在性守卫 ----------

#[test]
fn m7_api_surface_exists() {
    // 1) 引用两个 handler 函数项：证明存在 / 路径正确 / 可见性 pub。
    //    若 M7 改坏函数名 / 移动模块 / 收窄可见性，下方引用将编译失败。
    let _ = issue_session;
    let _ = receive_extension_products;

    // 2) register_routes 可成功构建 Router（运行期 smoke，无端口绑定、无 IO）。
    //    证明路由注册（含两新路由 + security_headers 中间件 + ServeDir fallback）无冲突。
    let app = register_routes(Router::new());
    drop(app);

    assert!(
        true,
        "M7 handlers_ext::{{issue_session, receive_extension_products}} 存在且路径正确；\
         register_routes 可成功构建（含两新路由 + security_headers + ServeDir fallback）"
    );
}

// ---------- B) 功能测试（axum oneshot） ----------

#[tokio::test]
async fn m7_extension_endpoints_behavior() {
    // ---- 1) GET /api/session/issue → 200，token 非空、expires_at > now ----
    let (token, expires_at) = {
        let app = register_routes(Router::new());
        let req = Request::builder()
            .method(Method::GET)
            .uri("/api/session/issue")
            .body(Body::empty())
            .unwrap();
        let resp = app.oneshot(req).await.unwrap();
        assert_eq!(
            resp.status(),
            StatusCode::OK,
            "GET /api/session/issue 应返回 200"
        );
        let bytes = to_bytes(resp.into_body(), usize::MAX).await.unwrap();
        let json: Value = serde_json::from_slice(&bytes).unwrap();
        let token = json
            .get("token")
            .and_then(|v| v.as_str())
            .expect("响应应含字符串字段 token")
            .to_string();
        let expires_at = json
            .get("expires_at")
            .and_then(|v| v.as_i64())
            .expect("响应应含整数字段 expires_at");
        (token, expires_at)
    };

    assert!(!token.is_empty(), "token 不应为空");
    let now = chrono::Utc::now().timestamp();
    assert!(
        expires_at > now,
        "expires_at({expires_at}) 应大于当前时间戳({now})"
    );

    // ---- 2) POST /api/browser-sync/products（无 X-Session-Token 头）→ 401 ----
    let no_token_status = {
        let app = register_routes(Router::new());
        let body = r#"{"products":[]}"#;
        let req = Request::builder()
            .method(Method::POST)
            .uri("/api/browser-sync/products")
            .header("content-type", "application/json")
            .body(Body::from(body.to_string()))
            .unwrap();
        app.oneshot(req).await.unwrap().status()
    };
    assert_eq!(
        no_token_status,
        StatusCode::UNAUTHORIZED,
        "无 X-Session-Token 头应返回 401"
    );

    // ---- 3) 携带步骤 1 的 token → 200，accepted == 1 ----
    let ok_body =
        r#"{"products":[{"title":"测试商品","url":"https://www.ozon.ru/product/1","price":99.9}]}"#;
    let accepted = {
        let app = register_routes(Router::new());
        let req = Request::builder()
            .method(Method::POST)
            .uri("/api/browser-sync/products")
            .header("content-type", "application/json")
            .header("X-Session-Token", token.as_str())
            .body(Body::from(ok_body.to_string()))
            .unwrap();
        let resp = app.oneshot(req).await.unwrap();
        assert_eq!(
            resp.status(),
            StatusCode::OK,
            "携带有效 session token 应返回 200"
        );
        let bytes = to_bytes(resp.into_body(), usize::MAX).await.unwrap();
        let json: Value = serde_json::from_slice(&bytes).unwrap();
        json.get("accepted")
            .and_then(|v| v.as_u64())
            .expect("响应应含整数字段 accepted")
    };
    assert_eq!(accepted, 1, "应接受 1 个商品");

    // ---- 4) 携带错误 token → 401 ----
    let bad_token_status = {
        let app = register_routes(Router::new());
        let req = Request::builder()
            .method(Method::POST)
            .uri("/api/browser-sync/products")
            .header("content-type", "application/json")
            .header("X-Session-Token", "wrong-token")
            .body(Body::from(ok_body.to_string()))
            .unwrap();
        app.oneshot(req).await.unwrap().status()
    };
    assert_eq!(
        bad_token_status,
        StatusCode::UNAUTHORIZED,
        "携带错误 session token 应返回 401"
    );
}
