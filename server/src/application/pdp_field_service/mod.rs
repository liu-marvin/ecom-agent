//! PDP 详情页「按需深度采集」服务。
//!
//! 背景：首采只扫列表页卡片，价格体系（黑标/绿标/钱包价）、卖家、库存、发货模式、
//! 跟卖、销售统计、面包屑、变体、主题标签、富文本描述、视频封面这些字段只能在
//! 商品详情页拿到，长期以来是缺失状态。本服务针对用户选中的商品逐个打开详情页，
//! 用探针 `extract_ozon_pdp_fields.js` 取数并回写 `collected_products`。
//!
//! 设计取舍：
//! - **单进程多商品**：Electron 进程启动成本高（含连通性重试），因此只 launch 一次，
//!   后续商品复用同一进程并重新导航，而不是每个 SKU 都重启 Electron。
//! - **节流**：Ozon 对密集请求会返回 403（实测报告已验证），商品之间必须留间隔。
//! - **等待策略**：探针本身即是「数据是否就位」的信号（未 hydrate 时返回 empty），
//!   因此直接轮询探针结果，比轮询 `document.readyState` 更精准。
//! - **失败隔离**：单个商品失败（缺 URL / 风控页 / 探针异常）不影响整批，记入 failed 列表。
//!
//! 实现拆分：`deep_collect` 编排 + 类型 + 落库 SQL/参数/护栏留在本门面层；
//! 单商品导航/探针/解析/落库调度见 `collect` 子模块。

use anyhow::{anyhow, Result};
use serde_json::{json, Value};

use crate::application::now_str;
use crate::browser_driver::BrowserDriverFactory;
use crate::collectors::PdpFields;
use crate::config;
use crate::persistence::blocking;
use crate::persistence::repositories::ozon_category_repository::OzonCategoryRepository;

mod collect;
mod variant_offers;

/// 单个商品探针重试次数（页面 hydrate 慢 / 偶发抖动）。
const PROBE_MAX_ATTEMPTS: u32 = 10;
/// 每次探针重试间隔（毫秒）。
const PROBE_RETRY_INTERVAL_MS: u64 = 1500;
/// 商品之间的节流间隔（毫秒），规避 Ozon 限流。
const THROTTLE_BETWEEN_PRODUCTS_MS: u64 = 1200;

/// 单个采集目标。
#[derive(Debug, Clone)]
struct Target {
    product_id: i64,
    sku: i64,
    url: String,
}

/// 单个商品的采集结果。
#[derive(Debug)]
struct Outcome {
    product_id: i64,
    ok: bool,
    detail: String,
}

impl Outcome {
    fn ok(product_id: i64, detail: impl Into<String>) -> Self {
        Self {
            product_id,
            ok: true,
            detail: detail.into(),
        }
    }
    fn err(product_id: i64, detail: impl Into<String>) -> Self {
        Self {
            product_id,
            ok: false,
            detail: detail.into(),
        }
    }
}

/// 对指定商品执行详情页深度采集。
///
/// `product_ids` 为空时返回空统计（调用方应先做校验）。
/// 匿名打开商品页（不注入 session_cookie）：Ozon PDP 的 data-state 是公开数据，
/// 注入过期 cookie 反而触发 antibot 验证墙。
/// 返回 `{ total, succeeded, failed: [{ product_id, reason }] }`。
pub async fn deep_collect(product_ids: Vec<i64>) -> Result<Value> {
    if product_ids.is_empty() {
        return Ok(json!({ "total": 0, "succeeded": 0, "failed": [] }));
    }

    let targets = collect::load_targets(&product_ids).await?;
    if targets.is_empty() {
        return Err(anyhow!("未找到任何可采集的商品（已全部缺少 ozon_url？）"));
    }

    let driver_cfg = config::browser_driver_config();
    let driver = BrowserDriverFactory::launch(driver_cfg.kind, &driver_cfg).await?;
    // 首次启动（含二进制自愈/签名修复）可能较慢，沿用既有的 ping 重试模式。
    let mut health_ok = false;
    for attempt in 1..=10 {
        match tokio::time::timeout(std::time::Duration::from_secs(3), driver.ping()).await {
            Ok(Ok(_)) => {
                health_ok = true;
                break;
            }
            Ok(Err(e)) => log::debug!("[PDP] 健康检查第 {} 次失败: {}", attempt, e),
            Err(_) => log::debug!("[PDP] 健康检查第 {} 次超时", attempt),
        }
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    }
    if !health_ok {
        let _ = driver.kill().await;
        return Err(anyhow!("Electron 健康检查连续失败，终止本次深度采集"));
    }

    let mut outcomes: Vec<Outcome> = Vec::with_capacity(targets.len());
    let total = targets.len();

    for (idx, t) in targets.iter().enumerate() {
        // 商品之间节流，避免短时间密集导航触发 Ozon 限流。
        if idx > 0 {
            tokio::time::sleep(std::time::Duration::from_millis(
                THROTTLE_BETWEEN_PRODUCTS_MS,
            ))
            .await;
        }
        let outcome = collect::collect_one(driver.as_ref(), t).await;
        match &outcome {
            Outcome {
                ok: true, detail, ..
            } => {
                log::info!(
                    "[PDP] 商品 {}(SKU {}) 深度采集成功: {}",
                    t.product_id,
                    t.sku,
                    detail
                );
                // 跟卖到位后按本轮最低有效报价重算定价：
                // 首采时跟卖恒 0，my_price 是采集价单极推导的虚高值。
                if let Err(e) = crate::application::pricing_service::PricingService::recompute_with_selected_source(
                    t.product_id,
                )
                .await
                {
                    log::warn!(
                        "[PDP] 商品 {} 跟卖后重算定价失败（已忽略）: {}",
                        t.product_id,
                        e
                    );
                }
                // 需求2：深度采集成功后，自动执行"俄语类目匹配" & "采用属性"
                if let Err(e) = auto_match_category_and_fill_attributes(t.product_id).await {
                    log::warn!(
                        "[PDP] 商品 {} 自动俄语类目匹配/属性采用失败（已忽略）: {}",
                        t.product_id,
                        e
                    );
                }
            }
            Outcome {
                ok: false, detail, ..
            } => {
                log::warn!(
                    "[PDP] 商品 {}(SKU {}) 深度采集失败: {}",
                    t.product_id,
                    t.sku,
                    detail
                );
            }
        }
        outcomes.push(outcome);
    }

    let _ = driver.kill().await;

    let succeeded = outcomes.iter().filter(|o| o.ok).count();
    let failed: Vec<Value> = outcomes
        .iter()
        .filter(|o| !o.ok)
        .map(|o| json!({ "product_id": o.product_id, "reason": o.detail }))
        .collect();

    Ok(json!({
        "total": total,
        "succeeded": succeeded,
        "failed": failed,
    }))
}

/// 深度采集成功后，自动执行"俄语类目匹配" & "采用属性"
async fn auto_match_category_and_fill_attributes(product_id: i64) -> Result<()> {
    // 1. 从数据库读取商品信息（类目名、面包屑等）
    let product_info = get_product_info_for_matching(product_id).await?;

    let category_name = product_info
        .get("category_name")
        .and_then(|v| v.as_str())
        .unwrap_or("");

    // 面包屑存储为 JSON 数组，需解析为文本路径（如 "Category1 / Category2 / Category3"）
    let breadcrumbs_json = product_info
        .get("breadcrumbs")
        .and_then(|v| v.as_str())
        .unwrap_or("[]");
    let breadcrumbs_path = parse_breadcrumbs_to_path(breadcrumbs_json);

    // 优先使用面包屑路径的末级作为 leaf_name，回退到 category_name
    let leaf_name = breadcrumbs_path
        .split('/')
        .last()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .unwrap_or(category_name);

    if leaf_name.trim().is_empty() {
        log::info!(
            "[PDP] 商品 {} 无俄语类目名/面包屑，跳过自动类目匹配",
            product_id
        );
        return Ok(());
    }

    // 2. 执行俄语类目匹配（使用面包屑全路径作为 full_path）
    let match_result = match_russian_category(leaf_name, &breadcrumbs_path, &product_info).await?;

    let cid = match_result
        .get("cid")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let type_id = match_result
        .get("type_id")
        .and_then(|v| v.as_i64())
        .unwrap_or(0);

    if cid.is_empty() || type_id <= 0 {
        log::info!(
            "[PDP] 商品 {} 俄语类目匹配未得出有效 cid/type_id，跳过属性采用",
            product_id
        );
        return Ok(());
    }

    // 3. 回写匹配结果到 collected_products
    write_category_match_result(product_id, cid, type_id).await?;

    // 4. 执行属性采用（AI 填充属性）
    fill_attributes_for_product(product_id, cid, type_id, &product_info).await?;

    log::info!(
        "[PDP] 商品 {} 自动俄语类目匹配(cid={}) & 属性采用完成",
        product_id,
        cid
    );
    Ok(())
}

/// 从数据库读取商品信息用于类目匹配
async fn get_product_info_for_matching(product_id: i64) -> Result<Value> {
    let sql = "SELECT category_name, breadcrumbs, title, description, characteristics, ozon_category_id, type_id FROM collected_products WHERE id=?";
    let rows = blocking::query_vals(sql.to_string(), vec![json!(product_id)]).await?;
    let product_info = rows.into_iter().next().unwrap_or_else(|| json!({}));
    Ok(product_info)
}

/// 执行俄语类目匹配
async fn match_russian_category(
    leaf_name: &str,
    full_path: &str,
    product_info: &Value,
) -> Result<Value> {
    use crate::adapter_port::ai_port::AiPort;
    use crate::ai::AiModule;
    use crate::app_config_get;
    use crate::application::category_name_mapping_service::{
        CategoryNameMappingService, CategoryQuery,
    };
    use std::sync::Arc;

    let cfg = app_config_get("llm").await;
    let ai: Arc<dyn AiPort> = AiModule::port_from_legacy(&cfg);
    let repo = OzonCategoryRepository::from_global();

    let q = CategoryQuery {
        site_id: "ozon".to_string(),
        leaf_name: leaf_name.to_string(),
        full_path: full_path.to_string(),
        product_info: product_info.clone(),
    };

    let service = CategoryNameMappingService::new(ai, repo);
    let result = service.match_and_cache(&q).await?;
    Ok(result)
}

/// 将面包屑 JSON 数组解析为文本路径（如 "Category1 / Category2 / Category3"）
fn parse_breadcrumbs_to_path(breadcrumbs_json: &str) -> String {
    let arr: Vec<Value> = serde_json::from_str(breadcrumbs_json).unwrap_or_default();
    arr.iter()
        .filter_map(|v| v.get("name").and_then(|n| n.as_str()))
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" / ")
}

/// 回写类目匹配结果到 collected_products
async fn write_category_match_result(product_id: i64, cid: &str, type_id: i64) -> Result<()> {
    let sql =
        "UPDATE collected_products SET ozon_category_id=?, type_id=?, updated_at=? WHERE id=?";
    let now = crate::application::now_str();
    let params = vec![
        json!(cid.parse::<i64>().unwrap_or(0)),
        json!(type_id),
        json!(now),
        json!(product_id),
    ];
    blocking::execute_vals_result(sql.to_string(), params).await?;
    Ok(())
}

/// 为商品执行属性采用（AI 填充属性）
async fn fill_attributes_for_product(
    product_id: i64,
    cid: &str,
    type_id: i64,
    product_info: &Value,
) -> Result<()> {
    use crate::adapter_port::ai_port::AiPort;
    use crate::ai::AiModule;
    use crate::app_config_get;
    use crate::application::attribute_fill_service::AttributeFillService;
    use crate::application::listing_optimize_service::db_util::resolve_shop_config;
    use std::sync::Arc;

    let cfg = app_config_get("llm").await;
    let ai: Arc<dyn AiPort> = AiModule::port_from_legacy(&cfg);
    let service = AttributeFillService::new(ai);

    // 构造商品信息用于属性填充
    let mut fill_product_info = product_info.clone();
    fill_product_info["description_category_id"] = json!(cid.parse::<i64>().unwrap_or(0));
    fill_product_info["type_id"] = json!(type_id);

    // 获取店铺配置（使用默认 shop_id=0 获取第一个可用店铺）
    let shop_config = resolve_shop_config(0).await;

    // 调用属性填充服务
    let result = service
        .fill_attributes(&fill_product_info, &shop_config)
        .await;

    if let Some(ok) = result.get("ok").and_then(|v| v.as_bool()) {
        if ok {
            // 将生成的 attributes 回写到 collected_products
            let attributes = result.get("attributes").cloned().unwrap_or(json!([]));
            let complex_attributes = result
                .get("complex_attributes")
                .cloned()
                .unwrap_or(json!([]));
            let keywords = result.get("keywords").cloned().unwrap_or(json!([]));
            let rich_content = result.get("rich_content").cloned().unwrap_or(json!([]));

            let sql = "UPDATE collected_products SET attributes=?, complex_attributes=?, keywords=?, rich_content=?, updated_at=? WHERE id=?";
            let now = crate::application::now_str();
            let params = vec![
                json!(serde_json::to_string(&attributes).unwrap_or_else(|_| "[]".to_string())),
                json!(
                    serde_json::to_string(&complex_attributes).unwrap_or_else(|_| "[]".to_string())
                ),
                json!(serde_json::to_string(&keywords).unwrap_or_else(|_| "[]".to_string())),
                json!(serde_json::to_string(&rich_content).unwrap_or_else(|_| "[]".to_string())),
                json!(now),
                json!(product_id),
            ];
            blocking::execute_vals_result(sql.to_string(), params).await?;
            log::info!(
                "[PDP] 商品 {} 属性采用完成，写入 {} 个属性",
                product_id,
                attributes.as_array().map(|a| a.len()).unwrap_or(0)
            );
        } else {
            log::warn!(
                "[PDP] 商品 {} 属性填充失败: {}",
                product_id,
                result
                    .get("error")
                    .and_then(|v| v.as_str())
                    .unwrap_or("未知错误")
            );
        }
    }

    Ok(())
}

/// PDP 深采结果回写 SQL。
///
/// 占位符必须与 [`pdp_update_params`] 逐项对应 —— 曾经出现过「结构体加了字段，
/// SQL 忘了同步」导致原价/发货模式静默丢失，故两者用常量 + 长度校验绑死。
///
/// ⚠️ 跟卖字段存在「双轨」历史遗留，两套列都要写（2026-11-08 修复）：
/// - `follow_count` / `follow_min_price`：PDP 深采早期写入的列；
/// - `follow_seller_count` / `follow_lowest_price`：采集箱列表与核价（"按跟卖价"）实际读的列。
/// 旧版只写前者，于是详情页明明拿到「278 个卖家 / 534 ₽」，采集箱仍显示 0 人 / ₽0.00。
const PDP_UPDATE_SQL: &str = "UPDATE collected_products SET \
         black_price=?, green_price=?, wallet_price=?, price_currency=?, green_price_inferred=?, \
         is_available=?, seller_name=?, seller_link=?, seller_id=?, \
                  brand=COALESCE(NULLIF(?,''),brand), brand_link=COALESCE(NULLIF(?,''),brand_link), brand_id=COALESCE(NULLIF(?,0),brand_id), \
         available_stock=?, \
         follow_seller_count=CASE WHEN ?>0 THEN ? ELSE 0 END, \
         follow_lowest_price=CASE WHEN ?>0 THEN ? ELSE 0 END, \
         follow_offers_json='[]', price_basis='follow_lowest', my_price=0, profit_margin=0, \
         competitor_profit=0, pricing_decision='pending_follow', breakeven_price=0, \
         deal_price_rub=NULL, deal_price_cny=NULL, deal_price_source='', hypothetical_profit_cny=NULL, hypothetical_margin=NULL,  \
         follow_count=?, follow_min_price=?, pdp_sold_count=?, pdp_sold_sum=?, pdp_gmv_sum=?, \
         pdp_avg_price=?, pdp_views=?, pdp_session_count=?, pdp_conv_to_cart=?, pdp_conv_to_order=?, \
         pdp_discount=?, first_list_date=?, lunch_date=?, breadcrumbs=?, ozon_variants=?, \
         variant_dimensions=?, declared_variant_total=?, hashtags=?, \
         rich_description=CASE WHEN ?<>'' THEN ? ELSE rich_description END, rich_text=?, \
         video_urls=?, video_covers=?, \
         description=CASE WHEN ?<>'' AND trim(?)<>trim(coalesce(title,'')) THEN ? ELSE description END, \
         characteristics=CASE WHEN ?<>'[]' THEN ? ELSE characteristics END, \
         old_price=COALESCE(?, old_price), \
         shipping_mode=CASE WHEN COALESCE(shipping_mode,'')='' THEN ? ELSE shipping_mode END, \
         characteristics_all=CASE WHEN ?<>'[]' THEN ? ELSE characteristics_all END, \
         updated_at=? WHERE id=?";

/// 统计 SQL 中的 `?` 占位符个数（本文件 SQL 不含字面量 `?`，直接计数即准确）。
fn count_placeholders(sql: &str) -> usize {
    sql.matches('?').count()
}

/// 构造回写参数：与 [`PDP_UPDATE_SQL`] 的占位符顺序严格一致。
fn pdp_update_params(product_id: i64, f: &PdpFields) -> Vec<Value> {
    let n = |v: Option<f64>| -> Value { v.map(|x| json!(x)).unwrap_or(Value::Null) };
    let j = |v: &Vec<Value>| -> Value {
        json!(serde_json::to_string(v).unwrap_or_else(|_| "[]".to_string()))
    };
    let jstr = |v: &Vec<String>| -> Value {
        json!(serde_json::to_string(v).unwrap_or_else(|_| "[]".to_string()))
    };
    // 描述兜底过滤：探针命中分享按钮的 `text` / widget 配置对象时会产出伪描述，
    // 落库前清空（标题雷同的情形由 SQL 里的 trim 比对再挡一次）。
    let description = if crate::application::is_noise_description(&f.description, "") {
        String::new()
    } else {
        f.description.clone()
    };

    vec![
        n(f.black_price),
        n(f.green_price),
        n(f.wallet_price),
        json!(f.black_currency),
        json!(if f.green_price_inferred { 1 } else { 0 }),
        json!(f.is_available),
        json!(f.seller_name),
        json!(f.seller_link),
        json!(f.seller_id),
        // 保留详情页真实品牌，不能把品牌货当作白牌。
        json!(f.brand),
        json!(f.brand_link),
        json!(f.brand_id),
        json!(f.available_stock),
        // 跟卖：双轨同步（见 PDP_UPDATE_SQL 注释）。缺报价时清除旧核价，避免沿用历史利润。
        json!(f.follow_count),
        json!(f.follow_count),
        n(f.follow_min_price),
        n(f.follow_min_price),
        json!(f.follow_count),
        n(f.follow_min_price),
        n(f.sold_count),
        n(f.sold_sum),
        n(f.gmv_sum),
        n(f.avg_price),
        n(f.views),
        n(f.session_count),
        n(f.conv_to_cart),
        n(f.conv_to_order),
        n(f.discount),
        json!(f.first_list_date),
        json!(f.lunch_date),
        j(&f.breadcrumbs),
        j(&f.variants),
        j(&f.variant_dimensions),
        json!(f.declared_variant_total),
        jstr(&f.hashtags),
        // 富内容非空才覆盖：探针取不到 `blocksJson` 时这里会是空串，
        // 无条件写会把 pdp_struct 已落库的原生富块冲掉（历史事故：图文混排商品描述被清空）。
        json!(f.rich_blocks_json),
        json!(f.rich_blocks_json),
        json!(f.rich_text),
        jstr(&f.video_urls),
        jstr(&f.video_covers),
        json!(description),
        json!(description),
        json!(description),
        json!(serde_json::to_string(&f.characteristics).unwrap_or_else(|_| "[]".to_string())),
        json!(serde_json::to_string(&f.characteristics).unwrap_or_else(|_| "[]".to_string())),
        n(f.original_price),
        json!(f.shipping_mode),
        // characteristics_all：完整特征表落库，供编辑器「采集特性」tab 展示（含未映射字段）。
        json!(serde_json::to_string(&f.characteristics).unwrap_or_else(|_| "[]".to_string())),
        json!(serde_json::to_string(&f.characteristics).unwrap_or_else(|_| "[]".to_string())),
        json!(now_str()),
        json!(product_id),
    ]
}

/// 把 PDP 深采结果写回 collected_products。
///
/// 语义：`Option<T>` 为 None 时写 NULL（= 未采到）；哨兵值 -1 原样保留，
/// 用于区分「未采到」与「真实 0」。
async fn save_pdp_fields(product_id: i64, f: &PdpFields) -> Result<()> {
    let params = pdp_update_params(product_id, f);
    let expected = count_placeholders(PDP_UPDATE_SQL);
    if params.len() != expected {
        return Err(anyhow!(
            "PDP 回写参数与 SQL 占位符不匹配（{} vs {}），拒绝执行",
            params.len(),
            expected
        ));
    }

    blocking::execute_vals_result(PDP_UPDATE_SQL.to_string(), params).await?;
    Ok(())
}

#[cfg(test)]
#[path = "tests_pdp_field_service.rs"]
mod tests_pdp_field_service;
