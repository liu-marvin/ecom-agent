//! M1（Full）回归护栏：API 网关层（api 模块：register_routes + security_headers）与
//! D2 闭环（ProductRepository / SourceRepository 4 个新异步 Repository 方法）的 API 表面未被破坏。
//!
//! 设计依据：docs/refactor_m1_design.md
//! - §1.1 / §3.1（Part A 网关层）：API 网关层（main.rs 路由注册 / handler 接线 / security_headers
//!   收口至 api 模块；lib.rs 仅 +1 行 `pub mod api;`）；
//! - §1.2 / §0.4 / §8.5（Part B D2 闭环）：4 个新 Repository 方法 count / list_filtered /
//!   recompute_pricing / get（SQL 与现状 db:: 逐字节一致），28 个 Tier B 同步 db:: 调用全部
//!   经 Repository → persistence::blocking（spawn_blocking）隔离，闭环 review D2。
//!
//! 本测试为 M1「Full」留一道编译期 + 运行期护栏：
//!
//! 1) 编译期解析（M1 改坏任一项即无法编译，立即暴露回归）：
//!    (a) `ai_tool_core::api::register_routes` 存在且签名为 `fn(Router) -> Router`；
//!    (b) `ai_tool_core::api::middleware::security_headers` 存在且签名为
//!        `fn(Request, Next) -> Response`（async）；
//!    (c) 4 个新 Repository 方法签名存在（`ProductRepository::{count, list_filtered,
//!        recompute_pricing}`、`SourceRepository::get`），以 4 个本地 wrapper fn（body 仅类型
//!        检查、从不执行）锁定参数个数 / 参数类型 / 返回类型——若 M1 改坏任一方法签名，
//!        wrapper body 将编译失败，立即暴露回归；
//!    (d) `lib.rs` 暴露 `pub mod api;` —— 由本测试以 `ai_tool_core::api` 模块路径可解析直接证明。
//!
//! 2) 运行期 smoke（纯内存，无网络 / 无 CDP / 无 SQLite）：
//!    - 构造 `ai_tool_core::api::register_routes(axum::Router::new())` 得到一个合法 `Router`，
//!      证明路由注册 + handler 接线在运行期可成功构建（不 bind 端口、不 serve、无 IO）；
//!    - 以 bound 证明 `RusqliteProductRepository: ProductRepository`、
//!      `RusqliteSourceRepository: SourceRepository`，并引用 4 方法项证明可见性。
//!
//! 注意：本测试不改动任何业务源码；不调用需 SQLite 连接 / 网络 / CDP 的 Repository 方法运行期入口。
use ai_tool_core::api::middleware::security_headers as api_security_headers;
use ai_tool_core::api::register_routes;
use ai_tool_core::domain::{Product, Source};
use ai_tool_core::persistence::error::PersistenceError;
use ai_tool_core::persistence::repositories::{
    ProductRepository, RusqliteProductRepository, RusqliteSourceRepository, SourceRepository,
};
use axum::extract::Request;
use axum::middleware::Next;
use axum::response::Response;
use axum::Router;
use serde_json::Value;

// ---------- 编译期 API 表面护栏 ----------

// (a) register_routes 存在且签名合理：精确绑定 fn 指针类型（Router -> Router）。
//     若 M1 改坏其签名（如增删 Router 参数），下方绑定将编译失败。
#[allow(dead_code)]
fn _register_routes_wrapper(r: Router) -> Router {
    register_routes(r)
}

// (b) security_headers 存在且签名合理：async fn，签名 (Request, Next) -> Response。
//     wrapper body 仅类型检查、从不执行，锁定其精确签名。
#[allow(dead_code)]
async fn _security_headers_wrapper(req: Request, next: Next) -> Response {
    api_security_headers(req, next).await
}

// (c) 4 个新 Repository 方法签名锁（wrapper body 仅类型检查、从不执行，避免真实 SQLite 调用）。
//     若 M1 改坏任一方法的参数个数 / 参数类型 / 返回类型，下方 .await 将编译失败。
#[allow(dead_code)]
async fn _product_count_wrapper(
    where_sql: String,
    params: Vec<Value>,
) -> Result<i64, PersistenceError> {
    RusqliteProductRepository::count(where_sql, params).await
}

#[allow(dead_code)]
async fn _product_list_filtered_wrapper(
    where_sql: String,
    params: Vec<Value>,
    order_by: String,
    limit: i64,
    offset: i64,
) -> Result<Vec<Product>, PersistenceError> {
    RusqliteProductRepository::list_filtered(where_sql, params, order_by, limit, offset).await
}

#[allow(dead_code)]
async fn _product_recompute_pricing_wrapper(
    id: i64,
    source_price: f64,
    my_price: f64,
    profit_margin: f64,
    pricing_decision: &str,
    pricing_warnings: &str,
    breakeven_price: f64,
) -> Result<(), PersistenceError> {
    RusqliteProductRepository::recompute_pricing(
        id,
        source_price,
        my_price,
        profit_margin,
        pricing_decision,
        pricing_warnings,
        breakeven_price,
    )
    .await
}

#[allow(dead_code)]
async fn _source_get_wrapper(id: i64) -> Result<Option<Source>, PersistenceError> {
    RusqliteSourceRepository::get(id).await
}

#[test]
fn m1_api_surface_intact() {
    // ---------- 编译期护栏（在 test body 内强制类型检查） ----------
    // (a) register_routes：fn 指针绑定 + 函数项引用，证明名字/可见性/签名均在。
    let _ = _register_routes_wrapper as fn(Router) -> Router;
    let _ = register_routes as fn(Router) -> Router;

    // (b) security_headers：async fn，取函数项证明存在/可见；精确签名由 _security_headers_wrapper 锁。
    let _ = _security_headers_wrapper;
    let _ = api_security_headers;

    // (d) lib.rs 暴露 pub mod api：本测试即以 ai_tool_core::api 路径引用成功，直接证明。
    let _ = ai_tool_core::api::register_routes;

    // (c) 4 个 Repository 方法的 trait + 实现 + 方法项存在性
    fn _assert_product<T: ProductRepository>() {}
    fn _assert_source<T: SourceRepository>() {}
    let _ = _assert_product::<RusqliteProductRepository>;
    let _ = _assert_source::<RusqliteSourceRepository>;

    // 4 个新方法签名锁（wrapper fn 项引用，确保可见性 + 编译期类型检查）
    let _ = _product_count_wrapper;
    let _ = _product_list_filtered_wrapper;
    let _ = _product_recompute_pricing_wrapper;
    let _ = _source_get_wrapper;

    // 直接引用 4 方法项（trait 方法经 impl 结构体暴露），名字/可见性仍在
    let _ = RusqliteProductRepository::count;
    let _ = RusqliteProductRepository::list_filtered;
    let _ = RusqliteProductRepository::recompute_pricing;
    let _ = RusqliteSourceRepository::get;

    // ---------- 运行期 smoke（纯内存，无网络 / 无 CDP / 无 SQLite） ----------
    // 构造 Router：register_routes 仅做内存路由注册（不 bind/serve），证明路由表 + handler
    // 接线在运行期可成功构建。
    let app = register_routes(Router::new());
    // 无法廉价比较 Router 相等性，以「成功构造且为 Router 类型」作为运行期守卫即可。
    drop(app);

    assert!(
        true,
        "M1 API 网关层 (api::register_routes / api::middleware::security_headers) \
         + D2 闭环 4 方法 (ProductRepository::{{count,list_filtered,recompute_pricing}} / \
         SourceRepository::get) API 表面完整，lib.rs pub mod api; 已暴露"
    );
}
