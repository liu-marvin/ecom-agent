//! 采集箱/核价用例服务：商品查询、分页、汇率折算、实时核价、货源选择与维护、CSV 导出。
//! 原 `lib.rs` 的 `list_products`/`update_pricing`/`select_source`/`recompute`/`get_one_product`/
//! `get_sources`/`delete_source`/`clear_sources`/`delete_product`/`clear_products`/`export_products`/
//! `csv_escape`/`add_source`/`source_to_json`。
//!
//! M1（Full）：8 个同步方法改为 async，28 个 Tier B `db::` 调用迁移到 M4 Repository /
//! `persistence::blocking`（经 spawn_blocking 隔离阻塞 I/O，闭环评审 D2）。行为等价：
//! SQL 文本与参数与 M1 前逐字节一致（含 `count`/`list_filtered`/`recompute_pricing`/
//! `get` 的精确列集）。
//!
//! 设计依据：docs/refactor_m1_design.md §0.4 / §1.2 / §8。
use crate::adapter_port::factory;
use crate::application::enrichment_orchestrator::EnrichmentOrchestrator;
use crate::application::offer_stats::{self, PricingStat, ScopeFilter};
use crate::application::sourcing_service::SourcingService;
use crate::application::task_service::TaskService;
use crate::application::{f, json_or_string, round2};
use crate::collector_port::source_collector::SourceCollector;
use crate::config;
use crate::domain::Product;
use crate::electron_driver::ElectronDriver;
use crate::electron_source_collector::ElectronSourceCollector;
use crate::persistence::blocking;
use crate::persistence::repositories::{
    ProductRepository, RusqliteProductRepository, RusqliteSourceRepository, SourceRepository,
};
use crate::profit;
use crate::source_collector::SourceProduct;
use serde_json::{json, Value};
use std::collections::HashMap;

pub struct PricingService;

/// 把采集到的富描述派生为 Ozon 原生 `rich_content` 注入商品详情返回值。
///
/// `collected_products` 只有 `rich_description` 列，没有 `rich_content`；而编辑器
/// 「JSON 富内容」、AI 优化、导出都读 `rich_content`，于是出现「库里有完整富块、
/// 接口与界面恒为空」。这里在读取口径统一注入，复用草稿侧同一套派生规则，
/// 避免前后端各写一份解析。已有非空值（例如草稿回填）不覆盖。
pub(crate) fn inject_rich_content(v: &mut Value) {
    let Some(seed) =
        crate::application::listing_draft_service::rich_content::seed_from_collected(v)
    else {
        return;
    };
    let Some(obj) = v.as_object_mut() else {
        return;
    };
    if has_rich_content(obj.get("rich_content")) {
        return;
    }
    obj.insert("rich_content".to_string(), seed);
}

/// `rich_content` 是否已有有效值（空串 / 空数组 / 空对象都视为没有）。
fn has_rich_content(v: Option<&Value>) -> bool {
    match v {
        None | Some(Value::Null) => false,
        Some(Value::String(s)) => {
            let t = s.trim();
            !t.is_empty() && t != "[]" && t != "{}"
        }
        Some(Value::Array(a)) => !a.is_empty(),
        Some(Value::Object(o)) => !o.is_empty(),
        Some(_) => true,
    }
}

/// 实时核价的「我的定价」：售价取「核价方式」选定的市场基准价（人民币），
/// 与入库 / 货源重算共用 `profit::price_at_ceiling`，保证同一口径：
/// - 有基准价 → 售价即基准价，利润率按该售价正算（目标利润率只作准入线）；
/// - 无基准价（汇率或采集价缺失）→ 回退按目标利润率反推成本定价。
/// 返回 (my_price, profit_margin, valid, reason)。
fn resolve_my_price(basis_price_rmb: f64, input: &profit::PricingInput) -> (f64, f64, bool, Value) {
    let priced = profit::price_at_ceiling(basis_price_rmb, input);
    if basis_price_rmb > 0.0 {
        // 目标利润率是准入线：费率上调后实际毛利率可能跌破门槛，必须拦截并说明原因，
        // 不能像过去一样恒返回 valid=true 把不达标商品静默写库。
        let reason = if priced.qualifies {
            json!("")
        } else {
            json!(format!(
                "实际毛利率 {:.2}% 低于目标利润率 {:.2}%，不满足准入线",
                priced.margin * 100.0,
                input.target_margin * 100.0
            ))
        };
        return (priced.my_price, priced.margin, priced.qualifies, reason);
    }
    let cost = profit::compute_pricing(input);
    (
        priced.my_price,
        priced.margin,
        cost.get("valid").and_then(|v| v.as_bool()).unwrap_or(false),
        cost.get("reason").cloned().unwrap_or(json!("")),
    )
}

/// 一次实时核价的两个结果：`basis_price_rmb` 只决定「我的定价」；
/// 「竞品利润」是采集/素材增强时写下的快照，改核价方式一律沿用，不重算。
struct RepriceOutcome {
    my_price: f64,
    profit_margin: f64,
    competitor_profit: f64,
    valid: bool,
    reason: Value,
}

/// `stored_competitor_profit` 为库中已存的竞品利润：非 0 时原样沿用
/// （切换核价方式不得改变这个值）；仅当历史数据缺值（0）时补算一次。
fn reprice_outcome(
    basis_price_rmb: f64,
    competitor_ref_rmb: f64,
    stored_competitor_profit: f64,
    input: &profit::PricingInput,
) -> RepriceOutcome {
    let (my_price, profit_margin, valid, reason) = resolve_my_price(basis_price_rmb, input);
    let competitor_profit = if stored_competitor_profit != 0.0 {
        stored_competitor_profit
    } else {
        profit::competitor_profit_at(competitor_ref_rmb, input)
    };
    RepriceOutcome {
        my_price,
        profit_margin,
        competitor_profit,
        valid,
        reason,
    }
}

impl PricingService {
    pub async fn list(q: &HashMap<String, String>) -> Value {
        let mut conds: Vec<String> = Vec::new();
        let mut params: Vec<Value> = Vec::new();

        if let Some(t) = q.get("task_id").and_then(|s| s.parse::<i64>().ok()) {
            conds.push("task_id=?".to_string());
            params.push(json!(t));
        }
        if let Some(s) = q.get("status").filter(|s| !s.is_empty()) {
            conds.push("listing_status=?".to_string());
            params.push(json!(s));
        }
        if let Some(k) = q.get("keyword").filter(|s| !s.is_empty()) {
            conds.push("(title LIKE ? OR task_name LIKE ? OR CAST(id AS TEXT) LIKE ?)".to_string());
            let like = format!("%{}%", k);
            params.push(json!(like));
            params.push(json!(like));
            params.push(json!(like));
        }
        if let Some(d) = q.get("date_from").filter(|s| !s.is_empty()) {
            conds.push("collected_at >= ?".to_string());
            params.push(json!(d));
        }
        if let Some(d) = q.get("date_to").filter(|s| !s.is_empty()) {
            conds.push("collected_at <= ?".to_string());
            params.push(json!(format!("{} 23:59:59", d)));
        }

        let where_sql = if conds.is_empty() {
            String::new()
        } else {
            format!("WHERE {}", conds.join(" AND "))
        };

        // M1：经 ProductRepository::count（spawn_blocking）；与原 COUNT 查询逐字节一致。
        let total = RusqliteProductRepository::count(where_sql.clone(), params.clone())
            .await
            .unwrap_or(0);

        let allowed_fields = [
            "id",
            "title",
            "collection_price",
            "follow_lowest_price",
            "source_price",
            "my_price",
            "profit_margin",
            "ad_fee_rate",
            "collected_at",
            "follow_seller_count",
            "old_price",
            "rating",
            "review_count",
            "sku",
        ];
        let sort_field = q.get("sort_field").map(|s| s.as_str()).unwrap_or("id");
        let order_field = if allowed_fields.contains(&sort_field) {
            sort_field
        } else {
            "id"
        };
        let order_dir = if q.get("sort_order").map(|s| s.as_str()) == Some("asc") {
            "ASC"
        } else {
            "DESC"
        };

        let page = q
            .get("page")
            .and_then(|s| s.parse::<i64>().ok())
            .unwrap_or(1)
            .max(1);
        let page_size = q
            .get("page_size")
            .and_then(|s| s.parse::<i64>().ok())
            .unwrap_or(10)
            .max(1)
            .min(200);
        let offset = (page - 1) * page_size;

        let order_by = format!("{} {}", order_field, order_dir);
        // M1：经 ProductRepository::list_filtered（spawn_blocking）；
        // 与原 `SELECT * ... ORDER BY ... LIMIT ? OFFSET ?` 查询逐字节一致。
        let items = match RusqliteProductRepository::list_filtered(
            where_sql.clone(),
            params.clone(),
            order_by,
            page_size,
            offset,
        )
        .await
        {
            Ok(products) => products
                .into_iter()
                .map(|p| p.to_value())
                .collect::<Vec<Value>>(),
            Err(e) => {
                log::warn!("[pricing_service] 查询商品列表失败: {}", e);
                Vec::new()
            }
        };

        let rate = factory::build_exchange().current_rate();
        let items: Vec<Value> = items
            .into_iter()
            .map(|mut it| {
                let collection_price = it["collection_price"].as_f64().unwrap_or(0.0);
                let follow_lowest_price = it["follow_lowest_price"].as_f64().unwrap_or(0.0);
                let my_price = it["my_price"].as_f64().unwrap_or(0.0);
                let competitor_profit = it["competitor_profit"].as_f64().unwrap_or(0.0);
                it["collection_price_cny"] = json!(round2(collection_price * rate));
                it["follow_lowest_price_cny"] = json!(round2(follow_lowest_price * rate));
                it["my_price_cny"] = json!(round2(my_price));
                it["competitor_profit_cny"] = json!(round2(competitor_profit));
                // 报价分布可能有 200+ 条，列表页不需要；弹窗通过 /pricing 响应拿统计摘要。
                if let Some(obj) = it.as_object_mut() {
                    obj.remove("follow_offers_json");
                }
                it
            })
            .collect();

        json!({
            "total": total,
            "items": items,
            "page": page,
            "page_size": page_size,
            "exchange_rate": rate
        })
    }

    pub async fn delete_product(id: i64) {
        // M1：经 SourceRepository::delete_by_product + ProductRepository::delete（spawn_blocking）。
        let _ = RusqliteSourceRepository::delete_by_product(id).await;
        let _ = RusqliteProductRepository::delete(id).await;
    }

    pub async fn clear_products(task_id: Option<i64>) {
        if let Some(tid) = task_id {
            // M1：SELECT 经 persistence::blocking（逐字节一致），取该任务下全部商品 id。
            let products = blocking::query_vals(
                "SELECT id FROM collected_products WHERE task_id=?".to_string(),
                vec![json!(tid)],
            )
            .await
            .unwrap_or_default();
            for p in products {
                if let Some(pid) = p["id"].as_i64() {
                    let _ = RusqliteSourceRepository::delete_by_product(pid).await;
                }
            }
            // M1：经 ProductRepository::delete_by_task（spawn_blocking）。
            let _ = RusqliteProductRepository::delete_by_task(tid).await;
        } else {
            // 清空全部：无 task_id 时整表删除（M1：经 persistence::blocking，SQL 逐字节一致）。
            let _ = blocking::execute_vals("DELETE FROM product_sources".to_string(), vec![]).await;
            let _ =
                blocking::execute_vals("DELETE FROM collected_products".to_string(), vec![]).await;
        }
    }

    pub async fn export(q: &HashMap<String, String>) -> String {
        let data = Self::list(q).await;
        let items = data
            .get("items")
            .and_then(|v| v.as_array().cloned())
            .unwrap_or_default();
        let mut csv = String::from(
            "\u{FEFF}ID,商品标题,任务名称,上架状态,核价方式,采集价,采集价(CNY),跟卖人数,跟卖最低价,跟卖最低价(CNY),货源价,国际物流,类目佣金,广告费率,尾程,其他费用,竞品利润,我的定价,预期利润率,重量(kg),类目ID,类目名称,采集时间,Ozon链接\n",
        );
        for it in items {
            let row = vec![
                it["id"].to_string(),
                Self::csv_escape(it["title"].as_str().unwrap_or("")),
                Self::csv_escape(it["task_name"].as_str().unwrap_or("")),
                Self::csv_escape(it["listing_status"].as_str().unwrap_or("")),
                Self::csv_escape(it["price_basis"].as_str().unwrap_or("")),
                it["collection_price"].as_f64().unwrap_or(0.0).to_string(),
                it["collection_price_cny"]
                    .as_f64()
                    .unwrap_or(0.0)
                    .to_string(),
                it["follow_seller_count"].as_i64().unwrap_or(0).to_string(),
                it["follow_lowest_price"]
                    .as_f64()
                    .unwrap_or(0.0)
                    .to_string(),
                it["follow_lowest_price_cny"]
                    .as_f64()
                    .unwrap_or(0.0)
                    .to_string(),
                it["source_price"].as_f64().unwrap_or(0.0).to_string(),
                it["intl_logistics"].as_f64().unwrap_or(0.0).to_string(),
                it["category_commission_rate"]
                    .as_f64()
                    .unwrap_or(0.0)
                    .to_string(),
                it["ad_fee_rate"].as_f64().unwrap_or(0.0).to_string(),
                it["tail_logistics"].as_f64().unwrap_or(0.0).to_string(),
                it["other_fee"].as_f64().unwrap_or(0.0).to_string(),
                it["competitor_profit"].as_f64().unwrap_or(0.0).to_string(),
                it["my_price"].as_f64().unwrap_or(0.0).to_string(),
                it["profit_margin"].as_f64().unwrap_or(0.0).to_string(),
                it["weight_kg"].as_f64().unwrap_or(0.0).to_string(),
                it["ozon_category_id"].as_i64().unwrap_or(0).to_string(),
                Self::csv_escape(it["category_name"].as_str().unwrap_or("")),
                Self::csv_escape(it["collected_at"].as_str().unwrap_or("")),
                Self::csv_escape(it["ozon_url"].as_str().unwrap_or("")),
            ];
            csv.push_str(&row.join(","));
            csv.push('\n');
        }
        csv
    }

    fn csv_escape(s: &str) -> String {
        let needs_quote =
            s.contains(',') || s.contains('"') || s.contains('\n') || s.contains('\r');
        if needs_quote {
            format!("\"{}\"", s.replace('"', "\"\""))
        } else {
            s.to_string()
        }
    }

    pub async fn get_sources(pid: i64) -> Vec<Value> {
        // M1：经 SourceRepository::list_for_product（spawn_blocking）；SQL 与原查询逐字节一致。
        match RusqliteSourceRepository::list_for_product(pid).await {
            Ok(sources) => sources.into_iter().map(|s| s.to_value()).collect(),
            Err(e) => {
                log::warn!("[pricing_service] 读取货源列表失败: {}", e);
                Vec::new()
            }
        }
    }

    async fn recompute(
        product: &Value,
        task: &Value,
        source_price: f64,
        target_margin: f64,
    ) -> Value {
        let input = profit::PricingInput {
            source_price,
            domestic_logistics: f(task, "domestic_logistics"),
            intl_logistics: f(product, "intl_logistics"),
            agent_fee: f(task, "agent_fee"),
            other_fee: f(task, "other_fee"),
            category_commission_rate: f(product, "category_commission_rate"),
            ad_fee_rate: f(product, "ad_fee_rate"),
            target_margin,
            withdrawal_fee_rate: config::withdrawal_fee_rate(),
        };
        let p = profit::compute_pricing(&input);
        if p.get("valid").and_then(|v| v.as_bool()).unwrap_or(false) {
            // M1：经 ProductRepository::recompute_pricing（仅 UPDATE 3 列，与原 recompute 逐字节一致）。
            let pid = product["id"].as_i64().unwrap_or(0);
            let _ = RusqliteProductRepository::recompute_pricing(
                pid,
                source_price,
                p["my_price"].as_f64().unwrap_or(0.0),
                p["profit_margin"].as_f64().unwrap_or(0.0),
            )
            .await;
        }
        p
    }

    pub async fn select_source(pid: i64, source_id: i64) -> Value {
        let product = match Self::get_one(pid).await {
            Some(p) => p,
            None => return json!({ "ok": false, "error": "product not found" }),
        };
        // M1：经 SourceRepository::get（spawn_blocking）；SQL 与原查询逐字节一致。
        let source = match RusqliteSourceRepository::get(source_id).await {
            Ok(Some(s)) => s,
            Ok(None) => return json!({ "ok": false, "error": "source not found" }),
            Err(e) => return json!({ "ok": false, "error": format!("查询货源失败: {}", e) }),
        };
        // M1：经 SourceRepository::set_selected（两步写，与原 UPDATE 逐字节一致）。
        let _ = RusqliteSourceRepository::set_selected(pid, source_id).await;

        let task = TaskService::get(product["task_id"].as_i64().unwrap_or(0))
            .await
            .unwrap_or(json!({}));

        // 将数据库 Source 实体转换为 SourceProduct，复用完整的货源重算链路：
        // 按新货源的尺寸/重量/运费重新计算国际/尾程运费、佣金、利润，并写回 collected_products。
        let source_product = SourceProduct {
            platform: "1688".to_string(),
            product_name: source.product_name.clone(),
            spec: source.spec.clone(),
            image: source.image.clone(),
            description: source.description.clone(),
            images: source.images.clone(),
            monthly_sales: source.monthly_sales,
            price: source.price,
            stock: source.stock,
            moq: source.moq,
            link: source.link.clone(),
            freight_price: source.freight_price.unwrap_or(0.0),
            weight_kg: source.weight_kg.unwrap_or(0.0),
            length_cm: source.length_cm.unwrap_or(0.0),
            width_cm: source.width_cm.unwrap_or(0.0),
            height_cm: source.height_cm.unwrap_or(0.0),
            shipping_time: source.shipping_time.clone(),
            reference_images: source.reference_images.clone(),
            skus: source.skus.clone(),
        };

        match SourcingService::recompute_source_pricing(&product, &task, &source_product).await {
            Ok(_) => json!({ "ok": true, "source_price": source_product.price }),
            Err(e) => {
                // 完整重算失败时回退到仅更新价格三列，避免前端完全无响应
                log::warn!("[select_source] 完整货源重算失败，回退仅更新价格: {}", e);
                let p = Self::recompute(
                    &product,
                    &task,
                    source_product.price,
                    product
                        .get("profit_margin")
                        .and_then(|v| v.as_f64())
                        .unwrap_or(0.0),
                )
                .await;
                json!({
                    "ok": true,
                    "pricing": p,
                    "source_price": source_product.price,
                    "note": format!("部分更新: {}", e)
                })
            }
        }
    }

    /// 删除指定货源记录。
    pub async fn delete_source(pid: i64, source_id: i64) -> Value {
        // M1：经 SourceRepository::delete（spawn_blocking）；SQL 与原查询逐字节一致。
        let _ = RusqliteSourceRepository::delete(pid, source_id).await;
        json!({ "ok": true })
    }

    /// 清空某商品下的全部货源记录。
    pub async fn clear_sources(pid: i64) -> Value {
        // M1：经 SourceRepository::delete_by_product（spawn_blocking）；SQL 与原查询逐字节一致。
        let _ = RusqliteSourceRepository::delete_by_product(pid).await;
        json!({ "ok": true })
    }

    /// 添加货源：用户提供 1688 详情页链接，后台启动独立 Electron 会话自动抓取完整字段后写入货源表。
    pub async fn add_source(pid: i64, body: &Value) -> Value {
        // 1. 校验商品存在
        let product = match Self::get_one(pid).await {
            Some(p) => p,
            None => return json!({ "ok": false, "error": "商品不存在" }),
        };

        // 2. 校验并规整链接
        let link = body
            .get("link")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim();
        if link.is_empty() {
            return json!({ "ok": false, "error": "缺少 link 参数" });
        }
        if !link.contains("1688.com") {
            return json!({ "ok": false, "error": "仅支持 1688.com 链接" });
        }
        let normalized = crate::source_collector::normalize_1688_url(link);

        // 3. 检查是否已存在相同 link（M4 Tier A：经 SourceRepository::find_by_link 走 spawn_blocking 隔离阻塞 I/O，修复评审 D2）。
        match RusqliteSourceRepository::find_by_link(pid, &normalized).await {
            Ok(Some(existing)) => {
                return json!({
                    "ok": false,
                    "error": format!("该货源已存在 id={}", existing.id)
                });
            }
            Ok(None) => {}
            Err(e) => {
                return json!({
                    "ok": false,
                    "error": format!("查询货源失败: {}", e)
                });
            }
        }

        // 4. 从任务配置读取 1688 cookie
        let task = TaskService::get(product["task_id"].as_i64().unwrap_or(0))
            .await
            .unwrap_or(json!({}));
        let cfg = json_or_string(&task, "source_1688_config");
        let cookie = cfg
            .get("cookie")
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .to_string();
        if cookie.is_empty() {
            return json!({
                "ok": false,
                "error": "未配置 1688 登录态 cookie（tasks.source_1688_config.cookie 为空）"
            });
        }

        // 5. 启动 Electron 会话并抓取详情（Phase 2：CDP 路径已删除，统一走 Electron）
        println!("[1688添加货源] 商品={} 开始抓取 {}", pid, normalized);
        let app_path = match config::electron_app_path() {
            Some(p) => p,
            None => {
                return json!({
                    "ok": false,
                    "error": "未配置 Electron 应用路径（config.browser.electron_app_path 为空），无法启动 1688 货源采集"
                });
            }
        };
        let driver = match ElectronDriver::launch(&app_path, true).await {
            Ok(d) => d,
            Err(e) => {
                return json!({ "ok": false, "error": format!("启动 Electron 失败: {}", e) });
            }
        };
        let driver_arc = std::sync::Arc::new(driver);
        let mut collector = match ElectronSourceCollector::open(driver_arc, &cookie).await {
            Ok(c) => c,
            Err(e) => {
                return json!({ "ok": false, "error": format!("启动 1688 会话失败: {}", e) });
            }
        };

        let source = match collector.extract_by_url(&normalized).await {
            Ok(s) => s,
            Err(e) => {
                collector.close().await;
                return json!({ "ok": false, "error": format!("抓取货源详情失败: {}", e) });
            }
        };
        collector.close().await;

        println!(
            "[1688添加货源] 抓取完成: spec={}, price={}, freight={}, weight={}kg, moq={}",
            source.spec, source.price, source.freight_price, source.weight_kg, source.moq
        );

        // 6. 关键字段兜底校验：标题和价格必须至少有一个有效
        if source.spec.is_empty() && source.price <= 0.0 {
            return json!({
                "ok": false,
                "error": "详情页未解析到商品标题和价格，请确认链接可正常访问"
            });
        }

        // 6.5 相关性闸门：手工添加也走同一套规则，不相关直接拒绝写入。
        let candidate = vec![crate::source_collector::SourceFindResult::Found(source.clone())];
        let kept = crate::application::sourcing_service::relevance::filter_for_product_row(
            candidate, &product, &task, 1,
        )
        .await;
        if kept.is_empty() {
            return json!({
                "ok": false,
                "error": "该货源与 Ozon 商品不相关（品类/型号/价格量级不符），已按相关性规则拒绝添加"
            });
        }

        // 7. 写入 product_sources 表（M4 Tier A：经 SourceRepository::insert 走 spawn_blocking 隔离阻塞 I/O，修复评审 D2）。
        match SourcingService::insert_source_product(pid, &source, 0).await {
            Ok(id) => json!({
                "ok": true,
                "source": Self::source_to_json(&source, id)
            }),
            Err(e) => json!({ "ok": false, "error": format!("写入货源数据失败: {}", e) }),
        }
    }

    /// 将 SourceProduct 与数据库 id 转为前端可读的 JSON 对象。
    fn source_to_json(s: &SourceProduct, id: i64) -> Value {
        json!({
            "id": id,
            "platform": s.platform,
            "product_name": s.product_name,
            "spec": s.spec,
            "image": s.image,
            "monthly_sales": s.monthly_sales,
            "price": s.price,
            "stock": s.stock,
            "moq": s.moq,
            "link": s.link,
            "freight_price": s.freight_price,
            "weight_kg": s.weight_kg,
            "length_cm": s.length_cm,
            "width_cm": s.width_cm,
            "height_cm": s.height_cm,
            "shipping_time": s.shipping_time,
            "sku_prices": s.skus,
        })
    }

    /// 列表内实时核价：支持修改「定价方式(pricing_basis)」「配送分类(pricing_scope)」
    /// 「目标利润率(target_margin)」「货源成本(source_price)」，实时联动重新测算。
    ///
    /// 定价方式（2026-11-08 起）：
    /// - `lowest` / `p25` / `p50` / `mean`：跟卖报价分布的四个统计量，样本先按
    ///   `pricing_scope`（cross_border / local / all）过滤；P25 是默认口径。
    /// - `collection_price` / `follow_lowest`：保留的旧口径，便于对照。
    /// 缺报价分布时自动回退 `profit::market_ceiling_rub`（(采集价 + 跟卖最低价)/2），
    /// 并在响应的 `offer_stats.fallback` / `basis_reason` 中说明，绝不静默变成 0。
    pub async fn update(pid: i64, body: &Value) -> Value {
        let product = match Self::get_one(pid).await {
            Some(p) => p,
            None => return json!({ "ok": false, "error": "product not found" }),
        };

        let rate = factory::build_exchange().ensure_rate().await;

        let task = TaskService::get(product["task_id"].as_i64().unwrap_or(0))
            .await
            .unwrap_or(json!({}));

        // 请求体优先，否则沿用已存值
        let pricing_basis = body
            .get("pricing_basis")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string())
            .unwrap_or_else(|| {
                product["price_basis"]
                    .as_str()
                    .unwrap_or("collection_price")
                    .to_string()
            });
        // 配送分类：请求体优先，否则沿用已存值（旧库该列为空 → cross_border）。
        let pricing_scope = body
            .get("pricing_scope")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string())
            .unwrap_or_else(|| {
                product["pricing_scope"]
                    .as_str()
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or("cross_border")
                    .to_string()
            });
        let scope = ScopeFilter::parse(&pricing_scope);
        let margin = body
            .get("target_margin")
            .and_then(|v| v.as_f64())
            .or_else(|| product.get("profit_margin").and_then(|v| v.as_f64()))
            .unwrap_or(0.0);
        let sp = body
            .get("source_price")
            .and_then(|v| v.as_f64())
            .or_else(|| product["source_price"].as_f64())
            .unwrap_or(0.0);

        let collection_price = product["collection_price"].as_f64().unwrap_or(0.0);
        let follow_lowest = product["follow_lowest_price"].as_f64().unwrap_or(0.0);
        let ccr = product["category_commission_rate"].as_f64().unwrap_or(0.0);
        let adr = product["ad_fee_rate"].as_f64().unwrap_or(0.0);
        let intl = product["intl_logistics"].as_f64().unwrap_or(0.0);
        let tail = product["tail_logistics"].as_f64().unwrap_or(0.0);
        let other = if product["other_fee"].as_f64().unwrap_or(0.0) > 0.0 {
            product["other_fee"].as_f64().unwrap_or(0.0)
        } else {
            f(&task, "other_fee")
        };
        let domestic = f(&task, "domestic_logistics");
        let agent = f(&task, "agent_fee");

        // 基准售价：优先按「跟卖报价分布 × 统计口径 × 配送分类」计算，
        // 旧口径（按采集价 / 按跟卖最低价）保留供对照；无分布时回退旧平均天花板。
        let offers = offer_stats::parse_offers(product.get("follow_offers_json"));
        let stat = PricingStat::parse(&pricing_basis);
        // 与入库 / 货源重算共用同一解析，避免同一个 price_basis 在三条链路算出三个价。
        let (basis_price, offer_stats_result) = offer_stats::resolve_basis_for(
            &pricing_basis,
            &offers,
            collection_price,
            follow_lowest,
            scope,
        );
        let basis_source = if matches!(pricing_basis.as_str(), "collection_price" | "follow_lowest") {
            "legacy"
        } else if offer_stats_result.fallback {
            "legacy_ceiling"
        } else {
            "offer_distribution"
        };
        log::info!(
            "[核价] pid={} basis={} scope={} stat={} n={} lowest={} p25={} p50={} mean={} basis_price={}",
            pid,
            pricing_basis,
            scope.as_str(),
            stat.as_str(),
            offer_stats_result.sample,
            round2(offer_stats_result.lowest),
            round2(offer_stats_result.p25),
            round2(offer_stats_result.p50),
            round2(offer_stats_result.mean),
            round2(basis_price),
        );

        // 基准售价（卢布）换算为人民币，只用于推导「我的定价」。
        let basis_price_rmb = if rate > 0.0 && basis_price > 0.0 {
            basis_price * rate
        } else {
            0.0
        };
        // 竞品利润：沿用库中快照（改核价方式不得改变它）；仅历史缺值时才用参照售价补算。
        let stored_competitor_profit = product["competitor_profit"].as_f64().unwrap_or(0.0);
        let competitor_ref_rmb =
            profit::competitor_reference_rmb(collection_price, follow_lowest, rate);

        let input = profit::PricingInput {
            source_price: sp,
            domestic_logistics: domestic,
            intl_logistics: intl + tail,
            agent_fee: agent,
            other_fee: other,
            category_commission_rate: ccr,
            ad_fee_rate: adr,
            target_margin: margin,
            withdrawal_fee_rate: config::withdrawal_fee_rate(),
        };
        let outcome = reprice_outcome(
            basis_price_rmb,
            competitor_ref_rmb,
            stored_competitor_profit,
            &input,
        );
        let my_price = outcome.my_price;
        let my_margin = outcome.profit_margin;
        let valid = outcome.valid;
        let reason = outcome.reason;
        let competitor_profit = outcome.competitor_profit;
        let commission_amt = my_price * ccr;
        let ad_amt = my_price * adr;

        if valid {
            // M4（Tier A）：经 ProductRepository::update_pricing 走 spawn_blocking 隔离阻塞 I/O（修复评审 D2）。
            let patch = Product {
                price_basis: pricing_basis.clone(),
                pricing_scope: pricing_scope.clone(),
                source_price: sp,
                my_price,
                profit_margin: my_margin,
                competitor_profit,
                ..Default::default()
            };
            if let Err(e) = RusqliteProductRepository::update_pricing(pid, &patch).await {
                log::warn!("[核价] 回写 collected_products 失败: {}", e);
            }

            // 利润计算通过 → 触发素材增强（非阻塞；失败仅记日志，不阻断定价主路径）。
            let enrich_res = EnrichmentOrchestrator::ensure_job(pid).await;
            if enrich_res.get("ok").and_then(|v| v.as_bool()) != Some(true) {
                log::warn!(
                    "[enrichment] 触发素材增强未成功: {}",
                    enrich_res
                        .get("error")
                        .and_then(|v| v.as_str())
                        .unwrap_or("unknown")
                );
            }
        }

        json!({
            "ok": true,
            "valid": valid,
            "reason": reason,
            "pricing_basis": pricing_basis,
            "pricing_scope": pricing_scope,
            "pricing_stat": stat.as_str(),
            "basis_source": basis_source,
            "basis_reason": offer_stats_result.reason,
            "offer_stats": offer_stats_result.to_value(),
            "basis_price": round2(basis_price),
            "source_price": round2(sp),
            "domestic_logistics": round2(domestic),
            "intl_logistics": round2(intl),
            "tail_logistics": round2(tail),
            "agent_fee": round2(agent),
            "other_fee": round2(other),
            "commission_rate": ccr,
            "commission_amt": round2(commission_amt),
            "ad_rate": adr,
            "ad_amt": round2(ad_amt),
            "my_price": round2(my_price),
            "profit_margin": my_margin,
            "competitor_profit": round2(competitor_profit),
            "exchange_rate": rate,
            "collection_price_cny": round2(collection_price * rate),
            "follow_lowest_price_cny": round2(follow_lowest * rate),
            "my_price_cny": round2(my_price),
            "competitor_profit_cny": round2(competitor_profit),
            // 旧实现拿 my_price 与自己相等的基准价比较，恒为 true。
            // 竞争力应与「竞品实际售价」比：跟卖最低价优先，否则采集价。
            "compete_ok": if competitor_ref_rmb > 0.0 {
                my_price <= competitor_ref_rmb
            } else {
                true
            }
        })
    }

    /// 读取单个采集箱商品（供上架/核价/货源服务等复用）。
    pub async fn get_one(pid: i64) -> Option<Value> {
        // M1：经 ProductRepository::get（spawn_blocking）；SQL 与原查询逐字节一致。
        match RusqliteProductRepository::get(pid).await {
            Ok(Some(p)) => {
                let mut v = p.to_value();
                // 注入卢布售价： my_price 是人民币目标价，Ozon 上架需用卢布。
                // 有有效汇率时按 my_price / 汇率换算；否则回退到 Ozon 采集价（collection_price，卢布）。
                if let Some(obj) = v.as_object_mut() {
                    let my_price = obj.get("my_price").and_then(|x| x.as_f64()).unwrap_or(0.0);
                    let collection_price = obj
                        .get("collection_price")
                        .and_then(|x| x.as_f64())
                        .unwrap_or(0.0);
                    let price_rub = if my_price > 0.0 {
                        round2(crate::exchange::cny_to_rub(my_price))
                    } else {
                        collection_price
                    };
                    obj.insert("price_rub".to_string(), json!(price_rub));
                }
                // ★ 补齐采集特性：把 characteristics.raw 展开成扁平字段（country_of_origin/
                //   shelf_life_days/material/...），并生成 characteristics_all 只读列表，
                //   供 ProductEditor.buildInitialDraft 回填「属性参数」。此前这里缺失展开，
                //   导致「数据库有值、编辑页全空」。
                crate::application::characteristics_map::merge_into_product(&mut v);
                // 富描述 → 原生 rich_content：采集已落库但表里无此列，编辑器/AI/导出读不到。
                inject_rich_content(&mut v);
                Some(v)
            }
            _ => None,
        }
    }

    /// 用当前选中货源重算主表定价（my_price/利润率/竞品利润）。
    ///
    /// 典型时机：跟卖数据后到（素材增强补采 / 深度采集）——核价天花板是
    /// 「采集价与跟卖最低价的平均」（`profit::market_ceiling_rub`），首采时
    /// 跟卖恒 0、天花板退化为采集价单极，定价系统性偏高；跟卖到位后必须
    /// 按新天花板重算，否则「按平均价核价」的口径永远缺一半输入。
    ///
    /// 缺商品/任务/选中货源时返回 Ok（静默跳过）——重算是增益，调用方多为
    /// 采集链路的旁路步骤，不能因此阻断主流程。
    pub async fn recompute_with_selected_source(product_id: i64) -> Result<(), String> {
        let Some(product) = Self::get_one(product_id).await else {
            return Ok(());
        };
        let task = TaskService::get(product["task_id"].as_i64().unwrap_or(0))
            .await
            .unwrap_or(json!({}));
        let sources = RusqliteSourceRepository::list_for_product(product_id)
            .await
            .map_err(|e| format!("查询货源失败: {}", e))?;
        let Some(sel) = sources.into_iter().find(|s| s.selected == 1) else {
            log::info!(
                "[pricing] 商品 {} 无选中货源，跳过跟卖后重算",
                product_id
            );
            return Ok(());
        };
        let sp = SourceProduct {
            platform: if sel.platform.is_empty() {
                "1688".to_string()
            } else {
                sel.platform.clone()
            },
            product_name: sel.product_name.clone(),
            spec: sel.spec.clone(),
            image: sel.image.clone(),
            description: sel.description.clone(),
            images: sel.images.clone(),
            monthly_sales: sel.monthly_sales,
            price: sel.price,
            stock: sel.stock,
            moq: sel.moq,
            link: sel.link.clone(),
            freight_price: sel.freight_price.unwrap_or(0.0),
            weight_kg: sel.weight_kg.unwrap_or(0.0),
            length_cm: sel.length_cm.unwrap_or(0.0),
            width_cm: sel.width_cm.unwrap_or(0.0),
            height_cm: sel.height_cm.unwrap_or(0.0),
            shipping_time: sel.shipping_time.clone(),
            reference_images: sel.reference_images.clone(),
            skus: sel.skus.clone(),
        };
        SourcingService::recompute_source_pricing(&product, &task, &sp).await
    }
}

#[cfg(test)]
#[path = "tests_pricing_service.rs"]
mod tests_pricing_service;
