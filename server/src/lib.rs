//! 核心业务逻辑编排层（真实实现，无 mock）。
//!
//! 纯代码搬运重构（方案 A）：原上帝模块（lib.rs，约 3506 行）已按用例拆分为
//! `server/src/application/` 下的多个服务模块（TaskService /
//! CollectionOrchestrator / SourcingService / PricingService / ListingService /
//! ShopService / LogisticsService / ConfigService / AiService / ExchangeService /
//! CommissionService）。
//!
//! 本文件仅保留：
//! 1. 领域/适配层模块声明（config/ai/logistics/exchange/ozon/profit/rule_engine/
//!    tariff/source_collector/collectors/electron_* 等）；
//! 2. `pub mod application;` 声明；
//! 3. 对 application 各服务模块入口的薄 shim，用于保持 `main.rs`（`use ai_tool_core
//!    as core; core::xxx`）的调用点与 REST 契约完全不变；
//! 4. 跨模块共用的测试基础设施（`tests_support`）；各模块单测已外置到同目录
//!    `tests_*.rs`，本文件不再内联测试代码。
//!
//! 所有原始 `pub` 函数签名（async/sync、参数类型、返回类型）保持逐字节一致。
pub mod adapter_port;
pub mod adapters;
pub mod ai;
pub mod browser_driver;
pub mod collector_port;
pub mod collectors;
pub mod config;
pub mod db;
pub mod egress;
pub mod electron_collector;
pub mod electron_driver;
pub mod electron_source_collector;
pub mod exchange;
pub mod logistics;
pub mod logistics_auto;
pub mod ozon;
pub mod pdd_source_collector;
pub mod profit;
pub mod rule_engine;
pub mod source_collector;
pub mod tariff;

#[cfg(test)]
pub(crate) mod tests_support;

pub mod api;
pub mod application;
pub mod domain;
pub mod enrichment_probes;
pub mod persistence;

use serde_json::Value;
use std::collections::HashMap;

/// 全链路阶段耗时埋点统一出口：固定 `[耗时]` 前缀与毫秒单位，便于 grep 分段定位。
/// `sku` 无上下文时传 `"-"`（采集器层 trait 签名不含 sku，用阶段名前缀关联）。
pub(crate) fn log_latency(
    sku: impl std::fmt::Display,
    stage: &str,
    started: std::time::Instant,
    extra: &str,
) {
    let suffix = if extra.is_empty() {
        String::new()
    } else {
        format!(" {}", extra)
    };
    log::info!(
        "[耗时] sku={} 阶段={} 耗时={}ms{}",
        sku,
        stage,
        started.elapsed().as_millis(),
        suffix
    );
}

// ---------------- 外部链接 ----------------

/// `POST /api/open-external` 的业务入口：用系统默认浏览器打开 http(s) 链接。
pub fn open_external_url(url: &str) -> Result<(), String> {
    application::external_browser::open_in_browser(url)
}

// ---------------- 任务 ----------------

pub async fn create_task(p: &Value) -> Value {
    application::task_service::TaskService::create(p).await
}

pub async fn list_tasks() -> Vec<Value> {
    application::task_service::TaskService::list().await
}

pub async fn get_task(id: i64) -> Option<Value> {
    application::task_service::TaskService::get(id).await
}

pub async fn copy_task(id: i64) -> Value {
    application::task_service::TaskService::copy(id).await
}

pub async fn delete_task(id: i64) {
    application::task_service::TaskService::delete(id).await
}

pub async fn stop_task(id: i64) -> Value {
    application::task_service::TaskService::stop(id).await
}

/// `enable_ai = Some(v)` 为用户显式启动（写入任务行）；`None` 为服务重启续采，从任务行恢复。
pub async fn run_task(id: i64, enable_ai: Option<bool>) -> Value {
    application::collection_orchestrator::CollectionOrchestrator::run(id, enable_ai).await
}

// ---------------- 货源采集 ----------------

pub async fn run_source_collection(
    task_id: i64,
    product_ids: Option<Vec<i64>>,
    platform: &str,
) -> Value {
    application::sourcing_service::SourcingService::run_collection(task_id, product_ids, platform)
        .await
}

// ---------------- 商品 / 定价 ----------------

pub async fn list_products(q: &HashMap<String, String>) -> Value {
    application::pricing_service::PricingService::list(q).await
}

pub async fn get_product(id: i64) -> Option<Value> {
    application::pricing_service::PricingService::get_one(id).await
}

pub async fn delete_product(id: i64) {
    application::pricing_service::PricingService::delete_product(id).await
}

pub async fn clear_products(task_id: Option<i64>) {
    application::pricing_service::PricingService::clear_products(task_id).await
}

pub async fn export_products(q: &HashMap<String, String>) -> String {
    application::pricing_service::PricingService::export(q).await
}

pub async fn get_sources(pid: i64) -> Vec<Value> {
    application::pricing_service::PricingService::get_sources(pid).await
}

pub async fn select_source(pid: i64, source_id: i64) -> Value {
    application::pricing_service::PricingService::select_source(pid, source_id).await
}

pub async fn delete_source(pid: i64, source_id: i64) -> Value {
    application::pricing_service::PricingService::delete_source(pid, source_id).await
}

pub async fn clear_sources(pid: i64) -> Value {
    application::pricing_service::PricingService::clear_sources(pid).await
}

pub async fn add_source(pid: i64, body: &Value) -> Value {
    application::pricing_service::PricingService::add_source(pid, body).await
}

pub async fn update_pricing(pid: i64, body: &Value) -> Value {
    application::pricing_service::PricingService::update(pid, body).await
}

// ---------------- Ozon 上架 ----------------

pub async fn list_product(pid: i64, shop_id: i64, overrides: &Value) -> Value {
    application::listing_service::ListingService::list_product(pid, shop_id, overrides).await
}

pub async fn batch_list(ids: Vec<i64>, shop_id: i64) -> Value {
    application::listing_service::ListingService::batch_list(ids, shop_id).await
}

// ---------------- 店铺 ----------------

pub async fn list_shops() -> Vec<Value> {
    application::shop_service::ShopService::list().await
}

pub async fn create_shop(name: &str, client_id: &str, api_key: &str) -> Value {
    application::shop_service::ShopService::create(name, client_id, api_key).await
}

pub async fn update_shop_stock_config(id: i64, warehouse_id: i64, initial_stock: i64) -> Value {
    application::shop_service::ShopService::update_stock_config(id, warehouse_id, initial_stock)
        .await
}

pub async fn delete_shop(id: i64) -> Result<usize, String> {
    application::shop_service::ShopService::delete(id).await
}

// ---------------- 物流 ----------------

pub fn logistics_providers() -> Value {
    application::logistics_service::LogisticsService::providers()
}

pub fn get_logistics_config() -> Value {
    application::logistics_service::LogisticsService::get_config()
}

pub fn save_logistics_config(cfg: &Value) -> Value {
    application::logistics_service::LogisticsService::save_config(cfg)
}

/// 把随包最新物流数据合并进当前可写配置（保留用户已填费率）。
pub fn sync_logistics_data() -> Value {
    logistics::sync_data()
}

pub fn logistics_price(
    provider: &str,
    method: &str,
    weight: f64,
    length: f64,
    width: f64,
    height: f64,
) -> Value {
    application::logistics_service::LogisticsService::price(
        provider, method, weight, length, width, height,
    )
}

pub fn logistics_tail_price(
    weight: f64,
    length: f64,
    width: f64,
    height: f64,
    region: &str,
) -> Value {
    application::logistics_service::LogisticsService::tail_price(
        weight, length, width, height, region,
    )
}

// ---------------- 佣金 / 类目 ----------------

pub async fn ozon_commission_rate(category_id: i64) -> Value {
    application::commission_service::CommissionService::ozon_commission_rate(category_id).await
}

pub fn extract_category_id_from_url(url: &str) -> Option<i64> {
    application::commission_service::CommissionService::extract_category_id_from_url(url)
}

// ---------------- LLM（旧路由，P1 起转发到统一 AI 链路） ----------------

/// `POST /api/llm/optimize` 的业务入口（前端 `api.js: llmOptimize` 调用点）。
///
/// P1（抽象收敛）变更：原先走已删除的 `LlmService → LlmPort → llm::llm_optimize`
/// 独立链路（自带一套 `Client::new()` + 一套 HTTP 解析）。现改为内部转发到
/// [`application::ai_service::AiService::optimize_text`]，与 `/api/ai/text/optimize`
/// 共用同一条 provider 链路。
///
/// **对外契约保持不变**（前端零改动）：
/// - 成功：`{ "source": "llm", "title": "...", "desc": "..." }`
/// - 失败：`{ "source": "error", "error": "..." }`
/// - 未配置 Key：沿用原逐字文案，不发起网络请求。
pub async fn llm_optimize_api(title: &str, target_lang: &str) -> Value {
    if !ai::is_llm_enabled_live().await {
        return serde_json::json!({
            "source": "error",
            "error": ai::LLM_DISABLED_MESSAGE
        });
    }
    let cfg = app_config_get("llm").await;

    // 与改造前 `llm::llm_optimize` 一致：无 Key 时如实报错，不触网、不伪造降级。
    let api_key = cfg.get("api_key").and_then(|v| v.as_str()).unwrap_or("");
    if api_key.trim().is_empty() {
        return serde_json::json!({
            "source": "error",
            "error": "未配置 LLM API Key，无法调用真实模型。请在「LLM 配置」中填入 DeepSeek / 通义等服务的 Key。"
        });
    }

    // 与改造前一致的语言映射与 JSON 输出约定。
    let lang = match target_lang {
        "ru" => "Russian",
        "en" => "English",
        other => other,
    };
    // P2：旧路由专用 system 统一收敛到内置 prompt（含运行期变量 `{lang}`）。
    let system = crate::ai::prompt::registry()
        .render_system(
            crate::ai::prompt::ID_TITLE_OPTIMIZE_LEGACY,
            &std::collections::HashMap::from([("lang", lang)]),
        )
        .expect("内置 prompt ozon.title.optimize.legacy.v1 缺失（启动自检应已拦截）");
    let context = serde_json::json!({
        "original": title,
        "target_lang": lang,
    });

    let ai = ai::AiModule::port_from_legacy(&cfg);
    let img_cfg = app_config_get("image_host").await;
    let host = adapter_port::factory::build_image_host(&img_cfg);
    let res = application::ai_service::AiService::new(ai, host, cfg)
        .optimize_text_with_system(0, "title", &context, Some(system))
        .await;

    if res.get("ok").and_then(|v| v.as_bool()) != Some(true) {
        let err = res
            .get("error")
            .and_then(|v| v.as_str())
            .unwrap_or("AI 调用失败")
            .to_string();
        return serde_json::json!({ "source": "error", "error": err });
    }

    // 模型按约定返回 JSON；解析失败时退回「整段文本即标题」，与改造前兜底一致。
    let content = res.get("result").and_then(|v| v.as_str()).unwrap_or("");
    let parsed = serde_json::from_str::<Value>(content)
        .unwrap_or_else(|_| serde_json::json!({ "title": title, "desc": content }));
    serde_json::json!({
        "source": "llm",
        "title": parsed.get("title").and_then(|v| v.as_str()).unwrap_or(title),
        "desc": parsed.get("desc").and_then(|v| v.as_str()).unwrap_or("")
    })
}

// ---------------- 配置 ----------------

pub fn config_get() -> Value {
    application::config_service::ConfigService::get()
}

pub fn config_set(p: &Value) -> Value {
    application::config_service::ConfigService::set(p)
}

/// 读取 data/config.json 文件内容（一次性迁移种子用）。
/// 文件缺失/解析失败返回 Null（供 /api/app-config/migrate 端点取文件而非 DB 化的 load 结果）。
pub fn config_read_file() -> Value {
    crate::config::read_file().unwrap_or(Value::Null)
}

// ---------------- 应用配置（数据库表） ----------------

pub async fn app_config_get(key: &str) -> Value {
    application::app_config_service::AppConfigService::get(key).await
}

pub async fn app_config_set(key: &str, value: &Value, is_encrypted: bool) -> Value {
    application::app_config_service::AppConfigService::set(key, value, is_encrypted).await
}

pub async fn app_config_migrate(config: &Value) -> Value {
    application::app_config_service::AppConfigService::migrate_from_file(config).await
}

// ---------------- 采集补全与完整度评分 ----------------

pub async fn collection_completeness(id: i64) -> Value {
    application::collection_enricher::CollectionEnricher::completeness(id).await
}

pub async fn collection_enrich(id: i64) -> Value {
    application::collection_enricher::CollectionEnricher::enrich(id).await
}

// ---------------- 素材增强（Enrichment） ----------------

/// 轮询某商品最新素材增强任务摘要（状态/阶段/进度/计数 + bucket 聚合）。
pub async fn enrichment_get_by_product(product_id: i64) -> Value {
    crate::persistence::repositories::enrichment_repository::EnrichmentRepository::summary_by_product(product_id).await
}

/// 重新采集（completed/failed/stopped 时均可触发）。
pub async fn enrichment_retry(id: i64) -> Value {
    application::enrichment_orchestrator::EnrichmentOrchestrator::retry(id).await
}

/// 停止进行中的采集。
pub async fn enrichment_stop(id: i64) -> Value {
    application::enrichment_orchestrator::EnrichmentOrchestrator::stop(id).await
}

/// 分页读取某素材增强任务下的评论详情。
pub async fn enrichment_reviews(job_id: i64, page: i64, page_size: i64) -> Value {
    crate::persistence::repositories::enrichment_repository::EnrichmentRepository::list_reviews(
        job_id, page, page_size,
    )
    .await
}

/// 评论 AI 总结洞察（好评/差评/差评率/优缺点）。
pub async fn review_summary(product_id: i64) -> Value {
    let service = application::review_summary_service::ReviewSummaryService::from_config().await;
    service.summarize(product_id).await
}

// ---------------- AI 翻译/改图 ----------------

pub async fn ai_optimize_text(product_id: i64, field: &str, context: &Value) -> Value {
    let cfg = app_config_get("llm").await;
    // P1：统一从 AiModule 取共享单例 client（原 `factory::build_ai` 每次新建连接池）。
    let ai = ai::AiModule::port_from_legacy(&cfg);
    let img_cfg = app_config_get("image_host").await;
    let host = adapter_port::factory::build_image_host(&img_cfg);
    application::ai_service::AiService::new(ai, host, cfg)
        .optimize_text(product_id, field, context)
        .await
}

pub async fn ai_edit_image(product_id: i64, body: &Value) -> Value {
    let cfg = app_config_get("image_provider").await;
    let ai = ai::AiModule::port_from_legacy(&cfg);
    let img_cfg = app_config_get("image_host").await;
    let host = adapter_port::factory::build_image_host(&img_cfg);
    application::ai_service::AiService::new(ai, host, cfg)
        .edit_image(product_id, body)
        .await
}

/// P4 批量改图：`body = { items: [ {product_id, mode, prompt, image_urls, ...}, ... ] }`。
///
/// 复用与单张入口完全相同的装配路径（同一 provider / 同一图床 / 同一日志表），
/// 差别仅在于经 `capability::run_batch` 在图像闸门下并发执行且允许部分成功。
pub async fn ai_edit_image_batch(body: &Value) -> Value {
    let items: Vec<Value> = body
        .get("items")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();

    let cfg = app_config_get("image_provider").await;
    let ai = ai::AiModule::port_from_legacy(&cfg);
    let img_cfg = app_config_get("image_host").await;
    let host = adapter_port::factory::build_image_host(&img_cfg);
    std::sync::Arc::new(application::ai_service::AiService::new(ai, host, cfg))
        .edit_image_batch(items)
        .await
}

// ---------------- P4：卖点图三段链 ----------------

/// 卖点图三段链入口（Vision → Reason → Image）。
///
/// 受 `ai.flags.selling_point_image_enabled` 保护：未启用时**在打到模型之前**
/// 返回 [`ai::AiError::Disabled`]（HTTP 403 / code `DISABLED`）。
///
/// - `body.stage == "image"` 且带 `trace_id` → 只重跑第 ③ 段（读第 ② 段已落库产物）；
/// - 否则跑完整三段链，每段成功即落库，失败也落库后返回错误。
pub async fn ai_selling_point_image(body: &Value) -> Result<Value, ai::AiError> {
    let service =
        application::selling_point_image_service::SellingPointImageService::from_config().await;

    let stage = body.get("stage").and_then(|v| v.as_str()).unwrap_or("");
    let trace_id = body.get("trace_id").and_then(|v| v.as_str()).unwrap_or("");
    if stage == "image" && !trace_id.is_empty() {
        let count = body
            .get("count")
            .and_then(|v| v.as_u64())
            .map(|n| n as usize);
        let size = body
            .get("size")
            .and_then(|v| v.as_str())
            .map(|s| s.trim())
            .filter(|s| !s.is_empty());
        return service
            .rerun_image_stage(trace_id, count, size)
            .await
            .map(|draft| draft.to_value());
    }

    let req = application::selling_point_image_service::SellingPointRequest::from_value(body);
    service.run(req).await.map(|draft| draft.to_value())
}

/// 按 `trace_id` 读取一份卖点图草稿（用于重跑前查看各段状态）。
pub async fn ai_selling_point_image_get(trace_id: &str) -> Result<Value, ai::AiError> {
    let service =
        application::selling_point_image_service::SellingPointImageService::from_config().await;
    match service.get_draft(trace_id).await? {
        Some(draft) => Ok(draft.to_value()),
        None => Err(ai::AiError::Config(format!(
            "卖点图草稿不存在：trace_id={}",
            trace_id
        ))),
    }
}

/// 视觉理解独立入口（`analyze_image` use-case）。
///
/// 受 `ai.flags.vision_enabled` 保护，与卖点图 flag 相互独立：
/// 运营可能只想开「读图出结构化卖点」而不开整条生图链。
pub async fn ai_analyze_image(body: &Value) -> Result<Value, ai::AiError> {
    let service =
        application::selling_point_image_service::SellingPointImageService::from_config().await;
    let req = application::selling_point_image_service::SellingPointRequest::from_value(body);
    let vision = service.analyze_image(&req).await?;
    Ok(serde_json::json!({ "ok": true, "vision": vision }))
}

// ---------------- 类目映射 ----------------

pub async fn category_mapping_recommend(source_category: &str) -> Value {
    let cfg = app_config_get("llm").await;
    let ai = ai::AiModule::port_from_legacy(&cfg);
    application::category_mapping_service::CategoryMappingService::new(ai)
        .recommend(source_category)
        .await
}

/// 上下文叶子级类目推荐（`recommend_contextual` use-case）。
///
/// 与 `category_mapping_recommend` 不同：这里传入商品完整上下文
/// （标题/描述/图片/品牌）+ 视觉理解结果，由 AI 在「已同步类目树」的
/// 候选集中挑选叶子类目，返回带 `type_id` 的配对。
///
/// 响应：`{ ok, candidates: [...], source: "contextual" }` 或
/// `{ ok: false, error }`。
pub async fn category_mapping_recommend_contextual(
    product_info: &Value,
    vision_json: &Value,
) -> Value {
    let cfg = app_config_get("llm").await;
    let ai = ai::AiModule::port_from_legacy(&cfg);
    match application::category_mapping_service::CategoryMappingService::new(ai)
        .recommend_contextual(product_info, vision_json)
        .await
    {
        Ok(v) => {
            let c = v
                .get("candidates")
                .cloned()
                .unwrap_or(serde_json::json!([]));
            serde_json::json!({ "ok": true, "candidates": c, "source": "contextual" })
        }
        Err(e) => serde_json::json!({ "ok": false, "error": e.to_string() }),
    }
}

pub async fn category_mapping_save(mapping: &Value) -> Value {
    application::category_mapping_service::CategoryMappingService::save(mapping).await
}

pub async fn category_mapping_list() -> Value {
    application::category_mapping_service::CategoryMappingService::list().await
}

// ---------------- AI 属性智能填充 ----------------

pub async fn ai_fill_attributes_api(body: &Value) -> Value {
    application::attribute_fill_service::AttributeFillService::fill(body).await
}

// ---------------- 卖家后台属性库映射（Seller API 被封替代路径） ----------------

/// `POST /api/category-mappings/match-ru`：采集俄语类目名/面包屑 → cid/type_id。
/// body: `{ site_id?, leaf_name, full_path, product_info?, shop_id? }`
pub async fn match_category_ru(body: &Value) -> Value {
    use serde_json::json;
    let leaf = body.get("leaf_name").and_then(|v| v.as_str()).unwrap_or("");
    let full = body.get("full_path").and_then(|v| v.as_str()).unwrap_or("");
    let site_id = body.get("site_id").and_then(|v| v.as_str()).unwrap_or("");
    let product_info = body
        .get("product_info")
        .cloned()
        .unwrap_or_else(|| json!({}));
    if leaf.trim().is_empty() {
        return json!({"ok": false, "error": "leaf_name 不能为空"});
    }
    let cfg = app_config_get("llm").await;
    let ai = ai::AiModule::port_from_legacy(&cfg);
    let repo = crate::persistence::repositories::ozon_category_repository::OzonCategoryRepository::from_global();
    let q = application::category_name_mapping_service::CategoryQuery {
        site_id: site_id.to_string(),
        leaf_name: leaf.to_string(),
        full_path: full.to_string(),
        product_info,
    };
    match application::category_name_mapping_service::CategoryNameMappingService::new(ai, repo)
        .match_and_cache(&q)
        .await
    {
        Ok(v) => v,
        Err(e) => json!({"ok": false, "error": e.to_string()}),
    }
}

/// `POST /api/category-mappings/match-ru/confirm`：人工确认类目映射。
pub async fn confirm_category_ru(body: &Value) -> Value {
    use serde_json::json;
    let leaf = body.get("leaf_name").and_then(|v| v.as_str()).unwrap_or("");
    let full = body.get("full_path").and_then(|v| v.as_str()).unwrap_or("");
    let cid = body.get("cid").and_then(|v| v.as_str()).unwrap_or("");
    let type_id = body.get("type_id").and_then(|v| v.as_i64()).unwrap_or(0);
    let repo = crate::persistence::repositories::ozon_category_repository::OzonCategoryRepository::from_global();
    let q = application::category_name_mapping_service::CategoryQuery {
        site_id: body
            .get("site_id")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string(),
        leaf_name: leaf.to_string(),
        full_path: full.to_string(),
        product_info: json!({}),
    };
    match application::category_name_mapping_service::CategoryNameMappingService::with_repo(repo)
        .confirm(&q, cid, type_id)
    {
        Ok(v) => v,
        Err(e) => json!({"ok": false, "error": e.to_string()}),
    }
}

/// `POST /api/ai/attributes/map-library`：采集特征 → 属性库映射（AI 预填 + 人工确认）。
/// body: `{ product: {...}, category: {...} }` 或 `{ draft_id, product_id, cid }`。
pub async fn map_attributes_from_library(body: &Value) -> Value {
    use serde_json::json;
    let product = body.get("product").cloned().unwrap_or_else(|| json!({}));
    let category = body.get("category").cloned().unwrap_or_else(|| json!({}));
    let use_ai = body.get("use_ai").and_then(|v| v.as_bool()).unwrap_or(true);
    let ai_owned;
    let ai_ref: Option<&dyn crate::adapter_port::ai_port::AiPort> = if use_ai {
        let cfg = app_config_get("llm").await;
        ai_owned = ai::AiModule::port_from_legacy(&cfg);
        Some(ai_owned.as_ref())
    } else {
        None
    };
    match application::attribute_mapping_service::build_mapped_attributes(
        &product, &category, ai_ref,
    )
    .await
    {
        Ok((attrs, stat)) => json!({
            "ok": true,
            "attributes": attrs.iter().map(|a| a.to_value()).collect::<Vec<_>>(),
            "stat": {
                "rule": stat.rule, "exact": stat.exact, "fuzzy": stat.fuzzy,
                "ai": stat.ai, "unfilled_required": stat.unfilled_required,
            },
        }),
        Err(e) => json!({"ok": false, "error": e.to_string()}),
    }
}

/// AI 填充「属性参数」面板的补充字段（目标受众、保质期、重量、材料等）。
///
/// body: `{ product_info: {...}, product_id?: number, shop_id?: number }`
/// 返回 `{ ok, params: { 字段名: 值, ... }, filled_count }`。
pub async fn ai_fill_params_api(body: &Value) -> Value {
    application::attribute_fill_service::AttributeFillService::fill_params_entry(body).await
}

// ---------------- AI 一键填充（型号/主题标签/要点） ----------------

/// `POST /api/ai/meta/fill` 的业务入口。
///
/// body: `{ product_info: {...}, product_id?: number }`
/// 返回 `{ ok, result: { model_name?, theme_tags, bullets: [{type,text}] } }`
/// 或 `{ ok: false, error }`。
pub async fn ai_fill_meta(product_id: i64, product_info: &Value) -> Value {
    let cfg = app_config_get("llm").await;
    let ai = ai::AiModule::port_from_legacy(&cfg);
    application::meta_fill_service::MetaFillService::new(ai, cfg)
        .fill(product_id, product_info)
        .await
}

// ---------------- 上架草稿 ----------------

pub async fn listing_drafts_generate(product_ids: Vec<i64>, shop_id: i64) -> Value {
    application::listing_draft_service::ListingDraftService::generate(product_ids, shop_id).await
}

pub async fn listing_draft_get(id: i64) -> Value {
    application::listing_draft_service::ListingDraftService::get(id).await
}

pub async fn listing_drafts_list(filters: &Value) -> Value {
    application::listing_draft_service::ListingDraftService::list(filters).await
}

pub async fn listing_draft_update(id: i64, body: &Value) -> Value {
    application::listing_draft_service::ListingDraftService::update(id, body).await
}

pub async fn listing_draft_submit(id: i64) -> Value {
    application::listing_draft_service::ListingDraftService::submit(id).await
}

pub async fn listing_drafts_batch_submit(ids: Vec<i64>) -> Value {
    application::listing_draft_service::ListingDraftService::batch_submit(ids).await
}

pub async fn listing_draft_retry(id: i64) -> Value {
    application::listing_draft_service::ListingDraftService::retry(id).await
}

/// `DELETE /api/listing-drafts/:id` 与 `POST /api/listing-drafts/batch-delete` 共用的业务入口。
pub async fn listing_drafts_delete(ids: Vec<i64>) -> Value {
    application::listing_draft_service::ListingDraftService::delete(&ids).await
}

/// `GET /api/listing-drafts/export-xlsx?ids=1,2,3` 的业务入口：导出草稿为 Ozon 批量上传 xlsx。
pub async fn export_drafts_xlsx(
    ids: &[i64],
    type_override: Option<&str>,
    template: &[u8],
) -> Result<Vec<u8>, String> {
    application::draft_xlsx_export::export_drafts_xlsx(ids, type_override, template).await
}

/// `GET /api/listing-drafts/export-detail-xlsx?ids=1,2,3` 的业务入口：导出逐 SKU 采集明细。
pub async fn export_draft_detail_xlsx(ids: &[i64]) -> Result<Vec<u8>, String> {
    application::draft_detail_xlsx::export_draft_detail_xlsx(ids).await
}

/// 草稿箱导出时「类型*」列的合法下拉值（运行时从当前 Ozon 模板 validation 表解析）。
pub fn draft_type_options(template: &[u8]) -> Vec<String> {
    application::draft_xlsx_export::type_options(template).to_vec()
}

/// 校验用户选择的「类型*」值是否在当前模板字典内。
pub fn resolve_draft_type_value(template: &[u8], v: &str) -> Option<String> {
    application::draft_xlsx_export::resolve_type_value(template, v)
}

/// 类目同步使用的 Seller 凭证：系统设置（`config` 的 `ozon` 段）优先，
/// 回退到 `shops` 表里**最新添加**的有凭证店铺。
///
/// 旧实现固定 `ORDER BY id ASC LIMIT 1`：用户新增店铺（id 更大）后，排在
/// 最前的旧店即使 Api-Key 已停用也会被一直选中，新 key 永远用不上。
pub(crate) fn category_sync_shop_config() -> Option<Value> {
    let cfg = crate::config::load();
    let ozon = cfg.get("ozon");
    let pick = |k: &str| {
        ozon.and_then(|o| o.get(k))
            .and_then(|v| v.as_str())
            .map(str::trim)
            .unwrap_or("")
            .to_string()
    };
    let (client_id, api_key) = (pick("client_id"), pick("api_key"));
    if !client_id.is_empty() && !api_key.is_empty() {
        return Some(serde_json::json!({
            "client_id": client_id,
            "api_key": api_key,
        }));
    }
    crate::db::get_one_vals(
        "SELECT * FROM shops WHERE client_id != '' AND api_key != '' ORDER BY id DESC LIMIT 1",
        vec![],
    )
}

/// 解析 Ozon API 基地址（与后台同步共用）。
fn ozon_api_base() -> String {
    crate::config::load()
        .get("ozon")
        .and_then(|v| v.get("api_base"))
        .and_then(|v| v.as_str())
        .unwrap_or("https://api-seller.ozon.ru")
        .to_string()
}

/// 启动 Ozon 上架后反馈的后台定时同步（幂等 CAS，不阻塞启动）。
///
/// 凭证在任务内部按店铺读取；账户 Seller API 被停用时只记一条 warn，
/// 每 6h 再试，开通后无需重启即可自动恢复。手动刷新走
/// `POST /api/ozon/feedback/sync`。
pub fn spawn_feedback_sync() {
    crate::application::ozon_feedback_service::OzonFeedbackService::spawn_background();
}

// ---------------- P3：一键 AI 优化（unify 端点） ----------------

/// `POST /api/ai/listing/optimize` 的业务入口。
///
/// 创建 run 并后台编排，快速返回 `{ok, run_id, trace_id}`（202 语义）。
/// 返回 `Value`（ok=false 时含 error）。
pub async fn ai_listing_optimize(body: &Value) -> Value {
    let service =
        application::listing_optimize_service::ListingOptimizeService::from_config().await;
    let req = application::listing_optimize_service::ListingOptimizeRequest::from_value(body);
    match service.run_optimization(&req).await {
        Ok(v) => v,
        Err(e) => serde_json::json!({ "ok": false, "error": e.message() }),
    }
}

/// `GET /api/ai/listing/optimize/:run_id` 的业务入口。
pub async fn ai_listing_optimize_get(run_id: &str) -> Value {
    let service =
        application::listing_optimize_service::ListingOptimizeService::from_config().await;
    match service.get_run(run_id).await {
        Ok(v) => v,
        Err(e) => serde_json::json!({ "ok": false, "error": e.message() }),
    }
}

/// `POST /api/ai/listing/optimize/:run_id/rerun?stage=xxx` 的业务入口。
pub async fn ai_listing_optimize_rerun(run_id: &str, stage: &str) -> Value {
    let service =
        application::listing_optimize_service::ListingOptimizeService::from_config().await;
    match service.rerun_stage(run_id, stage).await {
        Ok(v) => v,
        Err(e) => serde_json::json!({ "ok": false, "error": e.message() }),
    }
}

/// `POST /api/ai/listing/:draft_id/complete-and-publish` 的业务入口（D3）。
///
/// 一键补全（⑤⑥）+ 发布：本地校验通过则 `build_ozon_items` + `import_products_v3`，
/// 返回 `task_id` + `publish_readiness`；校验未通过则返回 `{ok:false, blocked:true, publish_readiness}`。
pub async fn ai_listing_optimize_complete_and_publish(draft_id: i64, shop_id: i64) -> Value {
    let service =
        application::listing_optimize_service::ListingOptimizeService::from_config().await;
    match service.complete_and_publish(draft_id, shop_id).await {
        Ok(v) => v,
        Err(e) => serde_json::json!({ "ok": false, "error": e.message() }),
    }
}

/// `POST /api/ai/listing/batch/complete-and-publish` 的业务入口。
///
/// 批量一键补全（⑤⑥）+ 发布：对每个草稿本地校验，仅通过者走单次 `import_products_v3`，
/// 返回聚合 `{ ok, success, fail, task_ids, passed, blocked_count, blocked[], results[] }`。
pub async fn ai_listing_optimize_batch_complete_and_publish(ids: Vec<i64>, shop_id: i64) -> Value {
    let service =
        application::listing_optimize_service::ListingOptimizeService::from_config().await;
    match service.batch_complete_and_publish(ids, shop_id).await {
        Ok(v) => v,
        Err(e) => serde_json::json!({ "ok": false, "error": e.message() }),
    }
}

// ---------------- 未迁移单测（领域/适配模块与 create_task 契约） ----------------
//
// 以下测试直接验证 crate 级领域/适配模块（config / logistics / rule_engine /
// collectors）与 create_task 契约，不属于某个被迁出的服务，故保留在 lib.rs。
#[cfg(test)]
#[path = "tests_lib.rs"]
mod tests_lib;
