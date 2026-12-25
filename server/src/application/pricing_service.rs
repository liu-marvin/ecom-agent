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
use crate::application::{f, json_or_string, round2, round4};
use crate::browser_driver::BrowserDriverFactory;
use crate::collector_port::source_collector::SourceCollector;
use crate::config;
use crate::domain::Product;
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
impl PricingService {
    /// `list()` 允许的排序字段白名单（防 SQL 注入；单测直接校验此常量）。
    pub(crate) const LIST_SORT_FIELDS: &'static [&'static str] = &[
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
        // T2-1 新增排序白名单
        "deal_price_cny",
        "breakeven_price",
        "hypothetical_profit_cny",
        "monthly_sales",
        "return_cancel_rate",
        "blue_ocean_score",
    ];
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

        let sort_field = q.get("sort_field").map(|s| s.as_str()).unwrap_or("id");
        let order_field = if PricingService::LIST_SORT_FIELDS.contains(&sort_field) {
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
                let profit_margin = it["profit_margin"].as_f64().unwrap_or(0.0);
                let competitor_profit = it["competitor_profit"].as_f64().unwrap_or(0.0);
                it["collection_price_cny"] = json!(round2(collection_price * rate));
                it["follow_lowest_price_cny"] = json!(round2(follow_lowest_price * rate));
                it["my_price_cny"] = json!(round2(my_price));
                it["competitor_profit_cny"] = json!(round2(competitor_profit));
                // T2-1: 预期利润(@成交价) = my_price * profit_margin，仅当 my_price > 0 时计算，否则 null
                let expected_profit_cny = if my_price > 0.0 {
                    Some(round2(my_price * profit_margin))
                } else {
                    None
                };
                it["expected_profit_cny"] = json!(expected_profit_cny);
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

    /// CSV 导出辅助：将 Value 转为字符串，null/缺失/NaN 统一输出空串。
    pub(crate) fn csv_val(v: &Value) -> String {
        match v {
            Value::Null => String::new(),
            Value::Number(n) => {
                if let Some(f) = n.as_f64() {
                    if f.is_nan() || f.is_infinite() {
                        String::new()
                    } else {
                        n.to_string()
                    }
                } else {
                    String::new()
                }
            }
            Value::String(s) => Self::csv_escape(s),
            Value::Bool(b) => b.to_string(),
            _ => String::new(),
        }
    }

    /// 纯格式化导出 CSV，供 `export` 与单元测试共用同一份表头和列序逻辑。
    pub(crate) fn format_export_csv(items: &[Value]) -> String {
        // T2-1: 移除「尾程」「竞品利润」；新增真实成交价、成交价来源、盈亏平衡价、预期利润(@成交价)、假设利润(@挂牌基准)、假设利润率、退货取消率、蓝海评分、蓝海评级
        let mut csv = String::from(
            "\u{FEFF}ID,商品标题,任务名称,上架状态,核价方式,采集价,采集价(CNY),跟卖人数,跟卖最低价,跟卖最低价(CNY),货源价,国际物流,类目佣金,广告费率,其他费用,我的定价,预期利润率,真实成交价(CNY),成交价来源,盈亏平衡价(CNY),预期利润(@成交价),假设利润(@挂牌基准),假设利润率,退货取消率,蓝海评分,蓝海评级,重量(kg),类目ID,类目名称,采集时间,Ozon链接\n",
        );
        for it in items {
            let row = vec![
                Self::csv_val(&it["id"]),
                Self::csv_val(&it["title"]),
                Self::csv_val(&it["task_name"]),
                Self::csv_val(&it["listing_status"]),
                Self::csv_val(&it["price_basis"]),
                Self::csv_val(&it["collection_price"]),
                Self::csv_val(&it["collection_price_cny"]),
                Self::csv_val(&it["follow_seller_count"]),
                Self::csv_val(&it["follow_lowest_price"]),
                Self::csv_val(&it["follow_lowest_price_cny"]),
                Self::csv_val(&it["source_price"]),
                Self::csv_val(&it["intl_logistics"]),
                Self::csv_val(&it["category_commission_rate"]),
                Self::csv_val(&it["ad_fee_rate"]),
                Self::csv_val(&it["other_fee"]),
                Self::csv_val(&it["my_price"]),
                Self::csv_val(&it["profit_margin"]),
                Self::csv_val(&it["deal_price_cny"]),
                Self::csv_val(&it["deal_price_source"]),
                Self::csv_val(&it["breakeven_price"]),
                Self::csv_val(&it["expected_profit_cny"]),
                Self::csv_val(&it["hypothetical_profit_cny"]),
                Self::csv_val(&it["hypothetical_margin"]),
                Self::csv_val(&it["return_cancel_rate"]),
                Self::csv_val(&it["blue_ocean_score"]),
                Self::csv_val(&it["blue_ocean_grade"]),
                Self::csv_val(&it["weight_kg"]),
                Self::csv_val(&it["ozon_category_id"]),
                Self::csv_val(&it["category_name"]),
                Self::csv_val(&it["collected_at"]),
                Self::csv_val(&it["ozon_url"]),
            ];
            csv.push_str(&row.join(","));
            csv.push('\n');
        }
        csv
    }

    pub async fn export(q: &HashMap<String, String>) -> String {
        let data = Self::list(q).await;
        let items = data
            .get("items")
            .and_then(|v| v.as_array().cloned())
            .unwrap_or_default();
        Self::format_export_csv(&items)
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

    /// 降级局部重算纯计算逻辑：修复卢布误作人民币与 `task["rate"]` 缺失，并支持 `deal_price` 口径。
    pub(crate) fn compute_recompute_fallback(
        product: &Value,
        task: &Value,
        source_price: f64,
        target_margin: f64,
        rate: f64,
        withdrawal_fee_rate: f64,
        payment_processing_fee_rate: f64,
        vat_rate: f64,
    ) -> (profit::PricingDecision, Value) {
        let pricing_basis = product["price_basis"]
            .as_str()
            .unwrap_or("collection_price");
        let collection_price = product["collection_price"].as_f64().unwrap_or(0.0);
        let follow_lowest = product["follow_lowest_price"].as_f64().unwrap_or(0.0);
        let basis_price_rub = if pricing_basis == "deal_price" {
            let snap = crate::adapters::ozon_russia::OzonMaoziTranslator::from_product_row(product);
            let deal = selection_core::resolve_deal_price(&snap, &[]);
            deal.effective_price.map(|m| m.to_f64()).unwrap_or(0.0)
        } else {
            match pricing_basis {
                "collection_price" => collection_price,
                "follow_lowest" => follow_lowest,
                _ => (collection_price + follow_lowest) / 2.0,
            }
        }
        .max(0.0);

        let basis_price_rmb = if rate > 0.0 && basis_price_rub > 0.0 {
            basis_price_rub * rate
        } else {
            0.0
        };
        let ogl_electronic_fee_rub = if rate > 0.0 && basis_price_rub > 0.0 {
            profit::calc_ogl_electronic_service_fee_rub(basis_price_rub) * rate
        } else {
            0.0
        };

        let input = profit::PricingInput {
            source_price,
            domestic_logistics: f(task, "domestic_logistics"),
            intl_logistics: f(product, "intl_logistics"),
            agent_fee: f(task, "agent_fee"),
            other_fee: f(task, "other_fee"),
            return_reserve_rate: f(task, "return_reserve_rate"),
            fx_buffer_rate: f(task, "fx_buffer_rate"),
            packaging_fee: f(task, "packaging_fee"),
            ogl_electronic_service_fee_rub: ogl_electronic_fee_rub,
            category_commission_rate: f(product, "category_commission_rate"),
            ad_fee_rate: f(product, "ad_fee_rate"),
            target_margin,
            withdrawal_fee_rate,
            payment_processing_fee_rate,
            vat_rate,
        };
        let decision = profit::decide_pricing(basis_price_rmb, &input);
        let payload = json!({
            "my_price": decision.my_price,
            "profit_margin": decision.actual_margin,
            "valid": decision.qualifies,
            "decision": decision.decision.as_str(),
            "warnings": decision.warnings,
            "breakeven_price": decision.breakeven_price,
        });
        (decision, payload)
    }

    async fn recompute(
        product: &Value,
        task: &Value,
        source_price: f64,
        target_margin: f64,
    ) -> Value {
        // Bugfix 2：从汇率服务实时取汇率并把卢布基准折算为人民币，再传给 decide_pricing。
        let rate = factory::build_exchange().ensure_rate().await;
        let (decision, payload) = Self::compute_recompute_fallback(
            product,
            task,
            source_price,
            target_margin,
            rate,
            config::withdrawal_fee_rate(),
            config::payment_processing_fee_rate(),
            crate::application::task_vat_rate(task),
        );
        if decision.qualifies {
            // M1：经 ProductRepository::recompute_pricing（spawn_blocking）。
            let pid = product["id"].as_i64().unwrap_or(0);
            let _ = RusqliteProductRepository::recompute_pricing(
                pid,
                source_price,
                decision.my_price,
                decision.actual_margin,
                decision.decision.as_str(),
                &serde_json::to_string(&decision.warnings).unwrap_or_else(|_| "[]".to_string()),
                decision.breakeven_price,
            )
            .await;
        }
        payload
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

        // 4. 从任务配置读取 1688 cookie：复用统一口径（任务级优先，空则回退全局 config.ozon.a1688_cookie），
        // 与即时链路 worker_setup 一致，避免「全局已配但任务级未配」被误拒。
        let task = TaskService::get(product["task_id"].as_i64().unwrap_or(0))
            .await
            .unwrap_or(json!({}));
        let cfg = json_or_string(&task, "source_1688_config");
        let cfg_all = config::load();
        let global_ozon = cfg_all.get("ozon").cloned().unwrap_or(json!({}));
        let cookie = crate::application::sourcing_service::SourcingService::resolve_source_cookie(
            &cfg,
            &global_ozon,
        );
        // EgoLite 模式复用用户浏览器已登录态（含 1688），无需配置 cookie 即可抓取；
        // 桥接器 source_open 本就忽略 cookie 参数。Electron 模式仍要求预置 cookie。
        // 旧逻辑无条件要求 cookie，导致 EgoLite 下手动添加货源被误拒。
        let is_egolite = config::browser_driver_config().kind
            == crate::browser_driver::BrowserDriverKind::EgoLite;
        if !is_egolite && cookie.is_empty() {
            return json!({
                "ok": false,
                "error": "未配置 1688 登录态 cookie（tasks.source_1688_config.cookie 与全局 ozon.a1688_cookie 均为空）"
            });
        }
        if is_egolite && cookie.is_empty() {
            log::info!("[1688添加货源] EgoLite 复用浏览器登录态，无需配置 cookie");
        }

        // 5. 启动浏览器会话并抓取详情（统一驱动：Electron / EgoLite）
        println!("[1688添加货源] 商品={} 开始抓取 {}", pid, normalized);
        let driver_cfg = config::browser_driver_config();
        let driver = match BrowserDriverFactory::launch(driver_cfg.kind, &driver_cfg).await {
            Ok(d) => d,
            Err(e) => {
                return json!({
                    "ok": false,
                    "error": format!("启动 {} 驱动失败: {}", driver_cfg.kind.as_str(), e)
                });
            }
        };
        let mut collector = match ElectronSourceCollector::open(driver, &cookie).await {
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
        let candidate = vec![crate::source_collector::SourceFindResult::Found(
            source.clone(),
        )];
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

        // 基准售价：支持 deal_price（真实成交价 + 异常清洗 + 三级降级），
        // 以及既有「跟卖报价分布 × 统计口径 × 配送分类」和旧口径对照。
        let offers = offer_stats::parse_offers(product.get("follow_offers_json"));
        let stat = PricingStat::parse(&pricing_basis);
        let snap = crate::adapters::ozon_russia::OzonMaoziTranslator::from_product_row(&product);
        let deal_res = selection_core::resolve_deal_price(&snap, &[]);
        let deal_price_rub_raw = deal_res.effective_price.map(|m| m.to_f64()).unwrap_or(0.0);
        let deal_price_cny_raw = if rate > 0.0 && deal_price_rub_raw > 0.0 {
            deal_price_rub_raw * rate
        } else {
            0.0
        };
        let deal_price_source = deal_res.source.as_str().to_string();

        let (basis_price, basis_source, offer_stats_result) = if pricing_basis == "deal_price" {
            let mut st = offer_stats::stats(&offers, scope);
            st.reason = deal_res.note.clone();
            (deal_price_rub_raw, deal_price_source.clone(), st)
        } else {
            let (bp, st) = offer_stats::resolve_basis_for(
                &pricing_basis,
                &offers,
                collection_price,
                follow_lowest,
                scope,
            );
            let src = if matches!(pricing_basis.as_str(), "collection_price" | "follow_lowest") {
                "legacy".to_string()
            } else if st.fallback {
                "legacy_ceiling".to_string()
            } else {
                "offer_distribution".to_string()
            };
            (bp, src, st)
        };
        log::info!(
            "[核价] pid={} basis={} scope={} stat={} n={} lowest={} p25={} p50={} mean={} basis_price={} deal_rub={} deal_src={}",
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
            round2(deal_price_rub_raw),
            deal_price_source,
        );

        // 基准售价（卢布）换算为人民币，只用于推导「我的定价」。
        let basis_price_rmb = if rate > 0.0 && basis_price > 0.0 {
            basis_price * rate
        } else {
            0.0
        };
        // 计算 OGL 电子服务费（基于基准售价卢布）
        let ogl_electronic_fee_rub = if rate > 0.0 && basis_price > 0.0 {
            profit::calc_ogl_electronic_service_fee_rub(basis_price) * rate
        } else {
            0.0
        };
        // 竞品利润：沿用库中快照（改核价方式不得改变它）；仅历史缺值时才用参照售价补算。
        let stored_competitor_profit = product["competitor_profit"].as_f64().unwrap_or(0.0);
        let competitor_ref_rmb =
            profit::competitor_reference_rmb(collection_price, follow_lowest, rate);

        let return_reserve_rate = f(&task, "return_reserve_rate");
        let fx_buffer_rate = f(&task, "fx_buffer_rate");
        let packaging_fee = f(&task, "packaging_fee");
        let withdrawal_fee_rate = config::withdrawal_fee_rate();
        let payment_processing_fee_rate = config::payment_processing_fee_rate();
        let vat_rate = crate::application::task_vat_rate(&task);

        let input = profit::PricingInput {
            source_price: sp,
            domestic_logistics: domestic,
            intl_logistics: intl, // OGL 官方费率已含尾程，不再叠加 tail_logistics
            agent_fee: agent,
            other_fee: other,
            return_reserve_rate,
            fx_buffer_rate,
            packaging_fee,
            ogl_electronic_service_fee_rub: ogl_electronic_fee_rub,
            category_commission_rate: ccr,
            ad_fee_rate: adr,
            target_margin: margin,
            withdrawal_fee_rate,
            payment_processing_fee_rate,
            vat_rate,
        };
        let decision = profit::decide_pricing(basis_price_rmb, &input);
        let stress = compute_pricing_stress_and_warnings(
            &product,
            &task,
            &input,
            rate,
            basis_price,
            basis_price_rmb,
            &snap,
            &decision.warnings,
        );
        let my_price = decision.my_price;
        let my_margin = decision.actual_margin;
        let valid = decision.qualifies;
        let reason = if stress.warnings.is_empty() {
            json!("")
        } else {
            json!(stress.warnings.join("; "))
        };
        let competitor_profit = if stored_competitor_profit != 0.0 {
            stored_competitor_profit
        } else {
            profit::competitor_profit_at(competitor_ref_rmb, &input)
        };
        let commission_amt = my_price * ccr;
        let ad_amt = my_price * adr;

        // 双口径对照：@挂牌基准（collection_price）下的假设售价、利润与利润率
        let hyp_price_cny = if rate > 0.0 && collection_price > 0.0 {
            collection_price * rate
        } else {
            0.0
        };
        let hyp_ogl_fee = if rate > 0.0 && collection_price > 0.0 {
            profit::calc_ogl_electronic_service_fee_rub(collection_price) * rate
        } else {
            0.0
        };
        let hyp_input = profit::PricingInput {
            ogl_electronic_service_fee_rub: hyp_ogl_fee,
            ..input.clone()
        };
        let hyp_profit_cny = if hyp_price_cny > 0.0 {
            profit::profit_at_price(hyp_price_cny, &hyp_input)
                .get("profit")
                .and_then(|v| v.as_f64())
                .unwrap_or(0.0)
        } else {
            0.0
        };
        let hyp_margin = if hyp_price_cny > 0.0 {
            profit::actual_margin_at(hyp_price_cny, &hyp_input)
        } else {
            0.0
        };

        let deal_price_rub_opt = (deal_price_rub_raw > 0.0).then_some(round2(deal_price_rub_raw));
        let deal_price_cny_opt = (deal_price_cny_raw > 0.0).then_some(round2(deal_price_cny_raw));
        let hyp_price_opt = (hyp_price_cny > 0.0).then_some(round2(hyp_price_cny));
        let hyp_profit_opt = (hyp_price_cny > 0.0).then_some(round2(hyp_profit_cny));
        let hyp_margin_opt = (hyp_price_cny > 0.0).then_some(round4(hyp_margin));
        let deal_premium_pct = if deal_price_cny_raw > 0.0 && my_price > 0.0 {
            Some(round4((my_price - deal_price_cny_raw) / deal_price_cny_raw))
        } else {
            None
        };

        if valid {
            // M4（Tier A）：经 ProductRepository::update_pricing 走 spawn_blocking 隔离阻塞 I/O（修复评审 D2）。
            let patch = Product {
                price_basis: pricing_basis.clone(),
                pricing_scope: pricing_scope.clone(),
                source_price: sp,
                my_price,
                profit_margin: my_margin,
                competitor_profit,
                pricing_decision: decision.decision.as_str().to_string(),
                pricing_warnings: serde_json::to_string(&stress.warnings)
                    .unwrap_or_else(|_| "[]".to_string()),
                breakeven_price: decision.breakeven_price,
                deal_price_rub: deal_price_rub_opt,
                deal_price_cny: deal_price_cny_opt,
                deal_price_source: deal_price_source.clone(),
                hypothetical_price_cny: hyp_price_opt,
                hypothetical_profit_cny: hyp_profit_opt,
                hypothetical_margin: hyp_margin_opt,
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

        let mut resp = json!({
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
            // 新增：定价决策与双口径对照字段（已彻底移除 compete_ok 死字段）
            "decision": decision.decision.as_str(),
            "warnings": stress.warnings,
            "breakeven_price": round2(decision.breakeven_price),
            "ceiling_price": decision.ceiling_price.map(round2),
            "deal_price_rub": deal_price_rub_opt,
            "deal_price_cny": deal_price_cny_opt,
            "deal_price_source": deal_price_source,
            "expected_profit_cny": (my_price > 0.0).then_some(round2(my_price * my_margin)),
            "hypothetical_price_cny": hyp_price_opt,
            "hypothetical_profit_cny": hyp_profit_opt,
            "hypothetical_margin": hyp_margin_opt,
            "deal_premium_pct": deal_premium_pct,
        });
        if let Some(obj) = resp.as_object_mut() {
            obj.insert(
                "floor_price_5pct_cny".to_string(),
                json!(stress.floor_price_5pct_cny),
            );
            obj.insert(
                "price_drop_8pct_margin".to_string(),
                json!(stress.price_drop_8pct_margin),
            );
            obj.insert(
                "near_shipping_tier_boundary".to_string(),
                json!(stress.near_shipping_tier_boundary),
            );
            obj.insert(
                "next_shipping_tier_margin".to_string(),
                json!(stress.next_shipping_tier_margin),
            );
            obj.insert(
                "next_shipping_tier_name".to_string(),
                json!(stress.next_shipping_tier_name),
            );
        }
        resp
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
                // 注入任务级利润费率，供 ProductEditor 变体列实时计算单 SKU 利润/毛利率，
                // 与后端 compute_pricing/profit_at_price 同口径（三链一致）。
                let task = TaskService::get(v["task_id"].as_i64().unwrap_or(0))
                    .await
                    .unwrap_or(json!({}));
                if let Some(obj) = v.as_object_mut() {
                    obj.insert(
                        "return_reserve_rate".into(),
                        json!(f(&task, "return_reserve_rate")),
                    );
                    obj.insert("fx_buffer_rate".into(), json!(f(&task, "fx_buffer_rate")));
                    obj.insert("packaging_fee".into(), json!(f(&task, "packaging_fee")));
                    obj.insert(
                        "min_profit_margin".into(),
                        json!(f(&task, "min_profit_margin")),
                    );
                    obj.insert(
                        "withdrawal_fee_rate".into(),
                        json!(crate::config::withdrawal_fee_rate()),
                    );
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
            log::info!("[pricing] 商品 {} 无选中货源，跳过跟卖后重算", product_id);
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

pub(crate) struct PricingStressOutput {
    pub(crate) floor_price_5pct_cny: Option<f64>,
    pub(crate) price_drop_8pct_margin: Option<f64>,
    pub(crate) near_shipping_tier_boundary: bool,
    pub(crate) next_shipping_tier_margin: Option<f64>,
    pub(crate) next_shipping_tier_name: Option<String>,
    pub(crate) warnings: Vec<String>,
}

/// 计算 5% 保底价、降价 8% 抗压、物流压线涨档及数据体检警告合并（纯函数）。
#[allow(clippy::too_many_arguments)]
pub(crate) fn compute_pricing_stress_and_warnings(
    product: &Value,
    task: &Value,
    input: &profit::PricingInput,
    rate: f64,
    basis_rub: f64,
    basis_rmb: f64,
    snap: &platform_spi::MarketSnapshot,
    base_warnings: &[String],
) -> PricingStressOutput {
    let floor = profit::floor_price_at_margin(input, 0.05);
    let floor_price_5pct_cny = (floor.is_finite() && floor > 0.0).then(|| round2(floor));
    let price_drop_8pct_margin = if rate > 0.0 && basis_rmb > 0.0 {
        let drop_ogl = profit::calc_ogl_electronic_service_fee_rub(basis_rub * 0.92) * rate;
        let drop_input = profit::PricingInput {
            ogl_electronic_service_fee_rub: drop_ogl,
            ..input.clone()
        };
        let m = profit::actual_margin_at(basis_rmb * 0.92, &drop_input);
        m.is_finite().then(|| round4(m))
    } else {
        None
    };

    let (near_shipping_tier_boundary, next_shipping_tier_margin, next_shipping_tier_name) =
        resolve_next_tier_stress(product, task, input, basis_rub, basis_rmb);

    let mut warnings = base_warnings.to_vec();
    for w in crate::adapters::ozon_russia::OzonMaoziTranslator::data_hygiene_warnings(snap) {
        if !warnings.contains(&w) {
            warnings.push(w);
        }
    }
    PricingStressOutput {
        floor_price_5pct_cny,
        price_drop_8pct_margin,
        near_shipping_tier_boundary,
        next_shipping_tier_margin,
        next_shipping_tier_name,
        warnings,
    }
}

fn resolve_next_tier_stress(
    product: &Value,
    task: &Value,
    input: &profit::PricingInput,
    basis_rub: f64,
    basis_rmb: f64,
) -> (bool, Option<f64>, Option<String>) {
    let weight_kg = product["weight_kg"].as_f64().unwrap_or(0.0);
    if weight_kg <= 0.0 || basis_rmb <= 0.0 {
        return (false, None, None);
    }
    let provider = task["logistics_provider"]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .map(str::to_string)
        .unwrap_or_else(config::default_logistics_provider);
    let method = task["shipping_method"]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .map(str::to_string)
        .unwrap_or_else(config::default_shipping_method);
    let l = product["length_cm"].as_f64().unwrap_or(0.0);
    let w = product["width_cm"].as_f64().unwrap_or(0.0);
    let h = product["height_cm"].as_f64().unwrap_or(0.0);
    let Some(stress) = crate::logistics_auto::next_tier_shipping_stress(
        &provider, &method, weight_kg, l, w, h, basis_rub,
    ) else {
        return (false, None, None);
    };
    if stress.next_freight <= input.intl_logistics + 1e-6 {
        return (false, None, None);
    }
    let tier_input = profit::PricingInput {
        intl_logistics: stress.next_freight,
        ..input.clone()
    };
    let m = profit::actual_margin_at(basis_rmb, &tier_input);
    (
        true,
        m.is_finite().then(|| round4(m)),
        Some(stress.next_tier),
    )
}
