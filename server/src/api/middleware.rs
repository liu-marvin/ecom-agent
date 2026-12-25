//! 全局安全响应头中间件（原 `main.rs` 312–341），随网关层迁至 `api::middleware`。
//!
//! 行为等价：为所有响应（含静态资源与 /api/proxy-image）附加与改造前完全一致的
//! CSP / X-Content-Type-Options / X-Frame-Options / Access-Control-Allow-Origin 头。
use axum::extract::Request;
use axum::http::{header, HeaderValue};
use axum::middleware::Next;
use axum::response::Response;

/**
 * 全局安全响应头中间件。
 * 打包后的 APP 通过 WebView 加载 http://127.0.0.1:8000，需要显式声明 CSP，
 * 否则 macOS / iOS / Android 的 WebView 默认策略可能拦截同源代理图片或外部链接跳转。
 * 该中间件为所有响应（含静态资源与 /api/proxy-image）附加宽松但可控的安全头。
 */
pub async fn security_headers(request: Request, next: Next) -> Response {
    let mut response = next.run(request).await;
    let headers = response.headers_mut();
    // 允许同源、localhost dev server、图片代理与外部图片地址
    headers.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(
            "default-src 'self'; \
             connect-src 'self' http://127.0.0.1:8000 http://localhost:8000 http://localhost:5173 ws://localhost:5173; \
             img-src 'self' blob: data: http: https:; \
             style-src 'self' 'unsafe-inline'; \
             script-src 'self' 'unsafe-inline'; \
             font-src 'self' data:; \
             frame-src 'self'",
        ),
    );
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
    headers.insert(
        header::ACCESS_CONTROL_ALLOW_ORIGIN,
        HeaderValue::from_static("*"),
    );
    response
}

/// 全局执行上下文注入中间件（单机桌面版默认注入 `local / default / owner`）。
///
/// 未来接入 SaaS JWT/Session 鉴权后，仅需在此中间件从请求头解析真实租户与用户，
/// 下游 Handler / Service / Repository 无需任何改动。
pub async fn inject_execution_context(mut request: Request, next: Next) -> Response {
    request
        .extensions_mut()
        .insert(platform_spi::ExecutionContext::local_default());
    next.run(request).await
}
