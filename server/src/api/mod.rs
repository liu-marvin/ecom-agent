//! API 网关模块（M1：路由注册 + handler 接线收口）。
//!
//! 将原本散落在 `main.rs` 的 Axum 路由注册、handler 函数与 `security_headers`
//! 中间件统一收口至此，使 `main.rs` 仅承担「启动 + 装配」职责。
//!
//! 行为等价铁律：路由 path、handler 签名、响应 JSON 形态与 M1 前完全一致；
//! handler 仍经 `core::`（lib.rs shim）调用业务逻辑，REST 契约不变。
//!
//! 设计依据：docs/refactor_m1_design.md §1.1 / §3.1。
pub mod attribute_map_handlers;
pub mod handlers;
pub mod handlers_enrichment;
pub mod handlers_ext;
pub mod listing_optimize_handlers;
pub mod middleware;
pub mod ozon_carriage_handlers;
pub mod ozon_catalog_handlers;
pub mod ozon_feedback_handlers;
pub mod selection_policy_handlers;
pub mod selection_rejection_handlers;

use axum::middleware::from_fn;
use axum::routing::{delete, get, post};
use axum::Router;
use std::path::Path as FsPath;
use tower_http::services::ServeDir;

/// 收口全部 Axum 路由注册（原 `main.rs` 444–474 的 `Router::new()` 链）。
///
/// 行为等价：路由 path、handler 绑定、ServeDir fallback、security_headers 中间件
/// 与改造前逐字节一致。调用方（`main.rs`）仅需传入空 `Router::new()` 即可。
pub fn register_routes(router: Router) -> Router {
    let router = routes_core(router);
    let router = routes_products(router);
    let router = routes_ai(router);
    let router = routes_drafts(router);
    let router = routes_enrichment(router);
    let router = routes_platform(router);

    router
        .fallback_service(ServeDir::new(static_dir()).append_index_html_on_directories(true))
        .layer(from_fn(middleware::inject_execution_context))
        .layer(from_fn(middleware::security_headers))
}

/// 网关基础端点：健康检查、系统配置、任务生命周期、模型与汇率等公共能力。
///
/// 按业务域分组只是为可读性；axum 的 `matchit` 前缀树对注册顺序不敏感，
/// 且各分组内的 path 互不重复（重复注册会 panic，故集合本身即是校验）。
fn routes_core(router: Router) -> Router {
    router
        .route("/api/health", get(handlers::health))
        .route(
            "/api/browser-driver/health",
            get(handlers::browser_driver_health),
        )
        .route(
            "/api/browser-driver/ego/resume",
            post(handlers::browser_driver_ego_resume),
        )
        .route("/api/open-external", post(handlers::open_external))
        .route(
            "/api/config",
            get(handlers::get_config).post(handlers::set_config),
        )
        .route(
            "/api/tasks",
            get(handlers::tasks_list).post(handlers::task_create),
        )
        .route(
            "/api/tasks/:id",
            get(handlers::task_get).delete(handlers::task_delete),
        )
        .route("/api/tasks/:id/run", post(handlers::task_run))
        .route("/api/tasks/:id/stop", post(handlers::task_stop))
        .route("/api/tasks/:id/copy", post(handlers::task_copy))
        .route("/api/tasks/:id/source", post(handlers::task_source))
        .route("/api/llm/optimize", post(handlers::llm_opt))
        .route(
            "/api/app-config/migrate",
            post(handlers::app_config_migrate_handler),
        )
        .route(
            "/api/app-config/:key",
            get(handlers::app_config_get_handler).post(handlers::app_config_set_handler),
        )
        .route(
            "/api/exchange-rate",
            get(handlers::exchange_rate).post(handlers::exchange_refresh),
        )
        .route("/api/pricing/suggest", post(handlers::suggest_pricing))
        .route("/api/proxy-image", get(handlers::proxy_image))
}

/// 采集箱主体：商品、货源、店铺、深度采集与素材完整性。
fn routes_products(router: Router) -> Router {
    router
        .route(
            "/api/products",
            get(handlers::products_list).delete(handlers::products_clear),
        )
        .route("/api/products/export", get(handlers::products_export))
        .route(
            "/api/products/:id",
            get(handlers::product_get).delete(handlers::product_delete),
        )
        .route(
            "/api/products/:id/sources",
            get(handlers::sources)
                .post(handlers::add_source)
                .delete(handlers::clear_sources),
        )
        .route(
            "/api/products/:id/sources/:sid",
            delete(handlers::delete_source),
        )
        .route(
            "/api/products/:id/select-source",
            post(handlers::select_source),
        )
        .route("/api/products/:id/preflight", get(handlers::product_preflight))
        .route("/api/products/:id/pricing", post(handlers::pricing))
        .route(
            "/api/products/:id/review-summary",
            get(handlers_enrichment::review_summary),
        )
        // 按需深度采集：打开商品详情页补齐列表页拿不到的商业字段。
        .route(
            "/api/products/deep-collect",
            post(handlers_enrichment::deep_collect),
        )
        .route("/api/products/:id/list", post(handlers::product_list))
        .route("/api/products/batch-list", post(handlers::batch_list))
        .route(
            "/api/shops",
            get(handlers::shops_list).post(handlers::shop_create),
        )
        .route("/api/shops/:id", delete(handlers::shop_delete))
        .route(
            "/api/shops/:id/stock-config",
            post(handlers::shop_update_stock_config),
        )
        .route(
            "/api/collection/:id/completeness",
            get(handlers::collection_completeness),
        )
        .route(
            "/api/collection/:id/enrich",
            post(handlers::collection_enrich),
        )
}

/// AI 能力端点：文本/图片/视觉/卖点图、类目映射、属性与参数填充。
fn routes_ai(router: Router) -> Router {
    router
        .route("/api/ai/text/optimize", post(handlers::ai_optimize_text))
        .route("/api/ai/image/edit", post(handlers::ai_edit_image))
        // P4 新增：批量改图（图像闸门容量 2，部分成功）。
        .route(
            "/api/ai/image/edit/batch",
            post(handlers::ai_edit_image_batch),
        )
        // P4 新增：卖点图三段链（受 selling_point_image_enabled flag 保护）。
        .route(
            "/api/ai/selling-point-image",
            post(handlers::ai_selling_point_image),
        )
        .route(
            "/api/ai/selling-point-image/:trace_id",
            get(handlers::ai_selling_point_image_get),
        )
        // P4 新增：视觉理解（受 vision_enabled flag 保护）。
        .route("/api/ai/vision/analyze", post(handlers::ai_analyze_image))
        .route(
            "/api/category-mappings/recommend",
            post(handlers::category_mapping_recommend),
        )
        .route(
            "/api/category-mappings/recommend-contextual",
            post(handlers::category_mapping_recommend_contextual),
        )
        .route(
            "/api/category-mappings",
            get(handlers::category_mapping_list).post(handlers::category_mapping_save),
        )
        .route(
            "/api/ai/attributes/fill",
            post(handlers_ext::ai_fill_attributes),
        )
        .route("/api/ai/params/fill", post(handlers_ext::ai_fill_params))
        // 卖家后台属性库映射（Seller API 被封替代路径）
        .route(
            "/api/category-mappings/match-ru",
            post(attribute_map_handlers::match_category_ru),
        )
        .route(
            "/api/category-mappings/match-ru/confirm",
            post(attribute_map_handlers::confirm_category_ru),
        )
        .route(
            "/api/ai/attributes/map-library",
            post(attribute_map_handlers::map_attributes_from_library),
        )
        // AI 一键填充（型号/主题标签/要点）。
        .route("/api/ai/meta/fill", post(handlers::ai_fill_meta))
}

/// 上架草稿：生成、批量提交、单条编辑与重试。
fn routes_drafts(router: Router) -> Router {
    router
        .route(
            "/api/listing-drafts/generate",
            post(handlers::listing_drafts_generate),
        )
        .route(
            "/api/listing-drafts/batch-submit",
            post(handlers::listing_drafts_batch_submit),
        )
        .route(
            "/api/listing-drafts/batch-delete",
            post(handlers::listing_drafts_batch_delete),
        )
        .route("/api/listing-drafts", get(handlers::listing_drafts_list))
        .route(
            "/api/listing-drafts/export-xlsx",
            get(handlers::drafts_export_xlsx),
        )
        .route(
            "/api/listing-drafts/export-detail-xlsx",
            get(handlers::drafts_export_detail_xlsx),
        )
        .route(
            "/api/listing-drafts/type-options",
            get(handlers::draft_type_options),
        )
        .route(
            "/api/listing-drafts/:id",
            get(handlers::listing_draft_get)
                .put(handlers::listing_draft_update)
                .delete(handlers::listing_draft_delete),
        )
        .route(
            "/api/listing-drafts/:id/submit",
            post(handlers::listing_draft_submit),
        )
        .route(
            "/api/listing-drafts/:id/retry",
            post(handlers::listing_draft_retry),
        )
}

/// 素材增强任务：列表、评论明细、重试与停止。
fn routes_enrichment(router: Router) -> Router {
    router
        .route("/api/enrichment-jobs", get(handlers_enrichment::list_jobs))
        .route(
            "/api/enrichment-jobs/:id/reviews",
            get(handlers_enrichment::list_reviews),
        )
        .route(
            "/api/enrichment-jobs/:id/retry",
            post(handlers_enrichment::retry_job),
        )
        .route(
            "/api/enrichment-jobs/:id/stop",
            post(handlers_enrichment::stop_job),
        )
}

/// 平台能力：物流费率、类目树、一键 AI 优化，以及浏览器扩展桥接。
fn routes_platform(router: Router) -> Router {
    router
        .route(
            "/api/logistics/providers",
            get(handlers::logistics_providers),
        )
        .route(
            "/api/logistics",
            get(handlers::logistics_get).put(handlers::logistics_put),
        )
        .route("/api/logistics/calculate", post(handlers::logistics_price))
        // 物流配置页：把随包最新物流数据合并进当前配置（保留已填费率）。
        .route("/api/logistics/sync", post(handlers::logistics_sync))
        .route(
            "/api/logistics/calculate-tail",
            post(handlers::logistics_tail_price),
        )
        .route("/api/ozon/commission-rate", post(handlers::commission_rate))
        // —— Ozon 类目目录统一端点（两源共用 `ozon_category_catalog`）——
        // 树形懒加载 + 全局搜索：编辑页「手动选择类目」。
        .route(
            "/api/ozon/catalog/tree",
            get(ozon_catalog_handlers::catalog_tree),
        )
        .route(
            "/api/ozon/catalog/search",
            get(ozon_catalog_handlers::catalog_search),
        )
        // 按复合键 (cid, type_id) 查类目详情；修复旧 /api/ozon/categories/:id
        // 查空表 + type_id 非主键导致「类目未找到」的问题。
        .route(
            "/api/ozon/catalog/lookup",
            get(ozon_catalog_handlers::catalog_lookup),
        )
        // 类目属性库（编辑页「属性库映射」）。
        .route(
            "/api/ozon/catalog/attributes",
            get(ozon_catalog_handlers::catalog_attributes),
        )
        // 设置页：手动触发同步（唯一入口，后台自动同步已移除）。
        .route(
            "/api/ozon/catalog/sync",
            post(ozon_catalog_handlers::catalog_sync),
        )
        .route(
            "/api/ozon/catalog/sync/status",
            get(ozon_catalog_handlers::catalog_sync_status),
        )
        // P3：一键 AI 优化（unify 端点）。
        .route(
            "/api/ai/listing/optimize",
            post(listing_optimize_handlers::listing_optimize),
        )
        .route(
            "/api/ai/listing/optimize/:run_id",
            get(listing_optimize_handlers::listing_optimize_get),
        )
        .route(
            "/api/ai/listing/optimize/:run_id/rerun",
            post(listing_optimize_handlers::listing_optimize_rerun),
        )
        .route(
            "/api/ai/listing/:draft_id/complete-and-publish",
            post(listing_optimize_handlers::listing_optimize_complete_and_publish),
        )
        .route(
            "/api/ai/listing/batch/complete-and-publish",
            post(listing_optimize_handlers::listing_optimize_batch_complete_and_publish),
        )
        // —— M7 扩展收敛（决策 #2 / #3）：一次性会话签发 + 扩展采集结果接收 ——
        .route("/api/session/issue", get(handlers_ext::issue_session))
        .route(
            "/api/browser-sync/products",
            post(handlers_ext::receive_extension_products),
        )
        // —— 上架后反馈回写 + FBS/rFBS 仓库配置（2026-11-08）——
        .route(
            "/api/ozon/feedback/sync",
            post(ozon_feedback_handlers::sync_feedback),
        )
        .route(
            "/api/ozon/feedback",
            get(ozon_feedback_handlers::list_feedback),
        )
        .route(
            "/api/ozon/feedback/runs",
            get(ozon_feedback_handlers::list_runs),
        )
        .route(
            "/api/ozon/feedback/runs/:run_id",
            get(ozon_feedback_handlers::get_run),
        )
        .route(
            "/api/ozon/permissions",
            get(ozon_feedback_handlers::check_permissions),
        )
        .route(
            "/api/ozon/warehouses",
            get(ozon_feedback_handlers::list_warehouses),
        )
        .route(
            "/api/ozon/warehouses/:warehouse_id/stocks",
            post(ozon_feedback_handlers::apply_stocks),
        )
        // —— OGL carriage 发运单（人工触发，2026-11-08）——
        .route(
            "/api/ozon/carriage/deliveries",
            get(ozon_carriage_handlers::list_deliveries),
        )
        .route(
            "/api/ozon/carriages",
            get(ozon_carriage_handlers::list_local).post(ozon_carriage_handlers::create_carriage),
        )
        .route(
            "/api/ozon/carriages/:id",
            get(ozon_carriage_handlers::get_carriage),
        )
        .route(
            "/api/ozon/carriages/:id/approve",
            post(ozon_carriage_handlers::approve_carriage),
        )
        .route(
            "/api/ozon/carriages/:id/cancel",
            post(ozon_carriage_handlers::cancel_carriage),
        )
        .route(
            "/api/ozon/carriages/:id/pass",
            post(ozon_carriage_handlers::create_pass),
        )
        .route(
            "/api/ozon/carriages/:id/labels",
            get(ozon_carriage_handlers::container_labels),
        )
        // O3：PDD 通道人工显式复位（人工完成滑块验证后调用），不得由自动重建触发。
        .route(
            "/api/pdd/channel/reset",
            post(handlers_ext::pdd_channel_reset),
        )
        // —— T3-1：选品策略包 CRUD 与导入导出（多租户上下文穿透）——
        .route(
            "/api/selection/policies",
            get(selection_policy_handlers::list_selection_policies)
                .post(selection_policy_handlers::create_selection_policy),
        )
        .route(
            "/api/selection/policies/import",
            post(selection_policy_handlers::import_selection_policy),
        )
        .route(
            "/api/selection/policies/:id",
            get(selection_policy_handlers::get_selection_policy)
                .put(selection_policy_handlers::update_selection_policy)
                .delete(selection_policy_handlers::delete_selection_policy),
        )
        .route(
            "/api/selection/policies/:id/export",
            get(selection_policy_handlers::export_selection_policy),
        )
        // —— T4-2：拦截池漏斗统计、拦截列表、人工捞回与蓝海详情 ——
        .route(
            "/api/tasks/:id/funnel",
            get(selection_rejection_handlers::get_task_funnel),
        )
        .route(
            "/api/tasks/:id/rejections",
            get(selection_rejection_handlers::list_task_rejections),
        )
        .route(
            "/api/rejections/:id/override",
            post(selection_rejection_handlers::override_rejection),
        )
        .route(
            "/api/products/:id/blue-ocean",
            get(selection_rejection_handlers::get_product_blue_ocean),
        )
}

/// 解析前端 dist 目录（原 `main.rs` 的 `static_dir`）。
///
/// 因二进制 crate（`main.rs`）无法被 lib crate 反向引用，故随网关层一起迁至 `api`
/// 模块；解析逻辑与改造前完全一致（FRONTEND_DIST 环境变量 > exe 同级 > 开发路径）。
fn static_dir() -> String {
    if let Ok(env_dist) = std::env::var("FRONTEND_DIST") {
        if FsPath::new(&env_dist).exists() {
            return env_dist;
        }
    }

    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|x| x.to_path_buf()))
        .unwrap_or_default();
    let packed_dist = exe_dir.join("frontend").join("dist");
    if packed_dist.exists() {
        return packed_dist.to_string_lossy().to_string();
    }

    if FsPath::new("../frontend/dist").exists() {
        "../frontend/dist".into()
    } else if FsPath::new("frontend/dist").exists() {
        "frontend/dist".into()
    } else if FsPath::new("../frontend").exists() {
        "../frontend".into()
    } else {
        "frontend".into()
    }
}
