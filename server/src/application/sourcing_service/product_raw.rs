//! 商品行 raw 列组装：按 `PRODUCT_COLUMNS` 顺序拼装 collected_products 一行，含毛子 ERP 面板列与溯源列。

use crate::application::now_str;
use crate::application::profit_calc::InsertPricing;
use crate::collectors;
use crate::source_collector::SourceProduct;

use serde_json::{json, Map, Value};

use super::SourcingService;

impl SourcingService {
    /// 组装 collected_products 一行的完整 raw 列值。
    ///
    /// `dims` = [生效重量, 长, 宽, 高]；`fees` = [国际运费, 尾程运费, 类目佣金率, 广告费率]。
    pub(crate) fn build_product_raw(
        task: &Value,
        it: &collectors::RawOzonItem,
        source: Option<&SourceProduct>,
        pricing: &InsertPricing,
        dims: [f64; 4],
        fees: [f64; 4],
    ) -> Value {
        let [eff_weight, eff_l, eff_w, eff_h] = dims;
        let [intl, tail, ccr, adr] = fees;
        let p = pricing;

        // plugin_* 溯源列：仅插件路径写入真实值，否则 NULL（与 0 严格区分）
        let pw = Self::plugin_field(it.plugin_weight_kg);
        let pl = Self::plugin_field(it.plugin_length_cm);
        let pwth = Self::plugin_field(it.plugin_width_cm);
        let ph = Self::plugin_field(it.plugin_height_cm);

        // 毛子 ERP 面板数据：有则解析写入，无则保留默认值/空 JSON。
        let maozi = MaoziColumns::from_panel(it.maozi.as_ref());
        // 品牌：优先毛子 ERP 面板，其次 PDP 深采，兜底「无品牌」。
        // 供品牌白名单/黑名单门禁与采集箱展示使用。
        let brand = it
            .maozi
            .as_ref()
            .map(|m| m.brand.trim())
            .filter(|s| !s.is_empty())
            .or_else(|| {
                it.pdp
                    .as_ref()
                    .map(|p| p.brand.trim())
                    .filter(|s| !s.is_empty())
            })
            .unwrap_or("无品牌");
        let brand_link = it.pdp.as_ref().map(|p| p.brand_link.as_str()).unwrap_or("");
        let brand_id = it.pdp.as_ref().map(|p| p.brand_id).unwrap_or(0);
        // 发货模式：优先取毛子 ERP 面板数据，其次取 Ozon 原始采集值
        let shipping_mode = if !maozi.shipping_mode.is_empty() {
            maozi.shipping_mode.clone()
        } else {
            it.shipping_mode.clone()
        };

        let vals: Vec<Value> = vec![
            json!(task["id"].as_i64().unwrap_or(0)),
            json!(task["name"].as_str().unwrap_or("")),
            json!(&it.image),
            json!(&it.title),
            // description：Ozon 商品自己的详细描述由 PDP 深采（extract_ozon_pdp_fields.js）
            // 或素材增强回写，主采集阶段留空。此前误写成 1688 货源描述，导致编辑页显示
            // 的是货源文案而非 Ozon 商品描述——此处纠正为留空。
            json!(""),
            json!("pending"),
            json!(p.price_basis.as_str()),
            json!(it.price),
            json!(it.follow_sellers),
            json!(crate::application::offer_stats::lowest_quote(&it.follow_offers, it.follow_lowest).unwrap_or_default()),
            json!(p.source_price),
            json!(intl),
            json!(ccr),
            json!(adr),
            json!(tail),
            json!(p.other),
            json!(p.competitor_profit),
            json!(p.my_price),
            json!(p.margin),
            // 三级兜底（G1）：缺失值一律写 NULL，绝不写 0。
            null_if_zero(eff_weight),
            json!(it.description_category_id),
            json!(&it.category_name),
            null_if_zero(eff_l),
            null_if_zero(eff_w),
            null_if_zero(eff_h),
            json!(now_str()),
            json!(&it.url),
            json!(it.sku),
            json!(&it.seo_url),
            json!(it.old_price),
            json!(it.rating),
            json!(it.review_count),
            json!(serde_json::to_string(&it.images).unwrap_or_else(|_| "[]".to_string())),
            json!(source
                .map(|s| serde_json::to_string(&s.images).unwrap_or_else(|_| "[]".to_string()))
                .unwrap_or_else(|| "[]".to_string())),
            json!(if it.has_list_carousel { 1i64 } else { 0i64 }),
            // source_status：complete（货源全字段齐全）/ partial（部分）/ pending（无来源）
            json!(&p.source_status),
            // source_freight_price：有来源写真实运费（含 0/包邮），无来源才 NULL
            Self::source_freight_db_value(source, p.source_freight_price),
            pw,
            pl,
            pwth,
            ph,
            // 毛子 ERP 面板运营数据（G2 ERP 面板）。
            json!(maozi.raw_json),
            json!(maozi.rfbs),
            json!(maozi.fbp),
            json!(maozi.monthly_sales),
            json!(maozi.monthly_sales_rub),
            json!(maozi.monthly_sales_rmb),
            json!(maozi.monthly_turnover_pct),
            json!(maozi.ad_spend_ratio),
            json!(maozi.promotion_days),
            json!(maozi.promotion_discount_pct),
            json!(maozi.promotion_conversion_pct),
            json!(maozi.paid_promotion_days),
            json!(maozi.card_views),
            json!(maozi.search_views),
            json!(maozi.card_add_to_cart_rate),
            json!(maozi.search_add_to_cart_rate),
            json!(maozi.display_conversion_rate),
            json!(maozi.product_click_rate),
            json!(maozi.return_pickup_fee),
            json!(maozi.shelf_time),
            json!(&shipping_mode),
            // 发货区域（中国跨境准入）：供采集箱徽章与草稿跟卖校验使用。
            json!(&it.delivery_scope),
            json!(&it.origin_country),
            // 品牌：毛子面板 / PDP 深采真实品牌，兜底「无品牌」。
            // ⚠️ 必须与 PRODUCT_COLUMNS 中 brand 的位置严格对齐：曾因把这三个值放在
            // listing_status 之后、而列名却在末尾，导致 zip 后整段列错位 3 位
            // （SKU 落进 rating、URL 落进 review_count、月销 JSON 落进 monthly_sales）。
            json!(brand),
            json!(brand_link),
            json!(brand_id),
            // 保留本次核对的属性，避免异步素材补全前丢失颜色和容量。
            json!(it.pdp.as_ref().map(|pdp| {
                let raw: Map<String,Value> = pdp.characteristics.iter().filter_map(|row|
                    Some((row["name"].as_str()?.to_owned(), row["value"].clone()))).collect();
                json!({"raw":raw}).to_string()
            }).unwrap_or_else(|| "{}".to_owned())),
            // 列表页 webSellerList 抓到的逐卖家报价分布：入库即带上，
            // 这样判定、入库定价、重算、核价弹窗读的是同一份 P25 数据。
            json!(serde_json::to_string(&it.follow_offers).unwrap_or_else(|_| "[]".to_string())),
            // Bugfix 1 补全：定价决策审计字段 + 退货取消率 + 选品 v2 真实成交价双口径列
            json!(p.pricing_decision.as_str()),
            json!(if p.pricing_warnings.is_empty() {
                "[]"
            } else {
                p.pricing_warnings.as_str()
            }),
            json!(if p.breakeven_price.is_finite() {
                p.breakeven_price
            } else {
                0.0
            }),
            json!(maozi.return_cancel_rate),
            json!(if p.platform.is_empty() {
                "ozon"
            } else {
                p.platform.as_str()
            }),
            json!(p.deal_price_rub),
            json!(p.deal_price_cny),
            json!(p.deal_price_source.as_str()),
            json!(p.hypothetical_price_cny),
            json!(p.hypothetical_profit_cny),
            json!(p.hypothetical_margin),
        ];
        // zip 会在数量不等时静默截断，历史上加列漏改 vals 会丢掉末尾字段。
        debug_assert_eq!(
            vals.len(),
            PRODUCT_COLUMNS.len(),
            "PRODUCT_COLUMNS 与 vals 必须一一对应"
        );
        let raw: Map<String, Value> = PRODUCT_COLUMNS
            .iter()
            .map(|c| (*c).to_string())
            .zip(vals)
            .collect();
        Value::Object(raw)
    }

    /// 插件溯源列：仅插件路径写真实值，否则 NULL（与 0 严格区分）。
    pub(crate) fn plugin_field(v: f64) -> Value {
        if v > 0.0 {
            json!(v)
        } else {
            Value::Null
        }
    }
}

/// `collected_products` 的写入列顺序；必须与 `build_product_raw` 的 vals 严格一一对应。
const PRODUCT_COLUMNS: &[&str] = &[
    "task_id",
    "task_name",
    "image",
    "title",
    "description",
    "listing_status",
    "price_basis",
    "collection_price",
    "follow_seller_count",
    "follow_lowest_price",
    "source_price",
    "intl_logistics",
    "category_commission_rate",
    "ad_fee_rate",
    "tail_logistics",
    "other_fee",
    "competitor_profit",
    "my_price",
    "profit_margin",
    "weight_kg",
    "ozon_category_id",
    "category_name",
    "length_cm",
    "width_cm",
    "height_cm",
    "collected_at",
    "ozon_url",
    "sku",
    "seo_url",
    "old_price",
    "rating",
    "review_count",
    "images",
    "reference_image_urls",
    "has_list_carousel",
    "source_status",
    "source_freight_price",
    "plugin_weight_kg",
    "plugin_length_cm",
    "plugin_width_cm",
    "plugin_height_cm",
    "maozi_panel_json",
    "rfbs_commission_rates",
    "fbp_commission_rates",
    "monthly_sales",
    "monthly_sales_rub",
    "monthly_sales_rmb",
    "monthly_turnover_pct",
    "ad_spend_ratio",
    "promotion_days",
    "promotion_discount_pct",
    "promotion_conversion_pct",
    "paid_promotion_days",
    "card_views",
    "search_views",
    "card_add_to_cart_rate",
    "search_add_to_cart_rate",
    "display_conversion_rate",
    "product_click_rate",
    "return_pickup_fee",
    "shelf_time",
    "shipping_mode",
    "delivery_scope",
    "origin_country",
    // 品牌：所有采集商品统一写死为"无品牌"
    "brand",
    "brand_link",
    "brand_id",
    "characteristics",
    "follow_offers_json",
    "pricing_decision",
    "pricing_warnings",
    "breakeven_price",
    "return_cancel_rate",
    "platform",
    "deal_price_rub",
    "deal_price_cny",
    "deal_price_source",
    "hypothetical_price_cny",
    "hypothetical_profit_cny",
    "hypothetical_margin",
];

/// 缺失值写 NULL 而非 0（全局「缺失即 NULL」约定）。
fn null_if_zero(v: f64) -> Value {
    if v > 0.0 {
        json!(v)
    } else {
        Value::Null
    }
}

/// 毛子 ERP 面板的运营数据列；无面板时取默认值/空 JSON。
struct MaoziColumns {
    raw_json: String,
    rfbs: String,
    fbp: String,
    monthly_sales: i64,
    monthly_sales_rub: f64,
    monthly_sales_rmb: f64,
    monthly_turnover_pct: f64,
    ad_spend_ratio: f64,
    promotion_days: i64,
    promotion_discount_pct: f64,
    promotion_conversion_pct: f64,
    paid_promotion_days: i64,
    card_views: i64,
    search_views: i64,
    card_add_to_cart_rate: f64,
    search_add_to_cart_rate: f64,
    display_conversion_rate: f64,
    product_click_rate: f64,
    return_pickup_fee: f64,
    shelf_time: String,
    shipping_mode: String,
    return_cancel_rate: Option<f64>,
}

impl MaoziColumns {
    fn from_panel(panel: Option<&collectors::MaoziPanelData>) -> Self {
        let panel_json = |v: Option<&Vec<f64>>| {
            v.map(|r| serde_json::to_string(r).unwrap_or_else(|_| "[]".to_string()))
                .unwrap_or_else(|| "[]".to_string())
        };
        Self {
            raw_json: panel.map(|m| m.raw_json.clone()).unwrap_or_default(),
            rfbs: panel_json(panel.map(|m| &m.rfbs_commission_rates)),
            fbp: panel_json(panel.map(|m| &m.fbp_commission_rates)),
            monthly_sales: panel.map(|m| m.monthly_sales).unwrap_or(0),
            monthly_sales_rub: panel.map(|m| m.monthly_sales_rub).unwrap_or(0.0),
            monthly_sales_rmb: panel.map(|m| m.monthly_sales_rmb).unwrap_or(0.0),
            monthly_turnover_pct: panel.map(|m| m.monthly_turnover_pct).unwrap_or(0.0),
            ad_spend_ratio: panel.map(|m| m.ad_spend_ratio).unwrap_or(0.0),
            promotion_days: panel.map(|m| m.promotion_days).unwrap_or(0),
            promotion_discount_pct: panel.map(|m| m.promotion_discount_pct).unwrap_or(0.0),
            promotion_conversion_pct: panel.map(|m| m.promotion_conversion_pct).unwrap_or(0.0),
            paid_promotion_days: panel.map(|m| m.paid_promotion_days).unwrap_or(0),
            card_views: panel.map(|m| m.card_views).unwrap_or(0),
            search_views: panel.map(|m| m.search_views).unwrap_or(0),
            card_add_to_cart_rate: panel.map(|m| m.card_add_to_cart_rate).unwrap_or(0.0),
            search_add_to_cart_rate: panel.map(|m| m.search_add_to_cart_rate).unwrap_or(0.0),
            display_conversion_rate: panel.map(|m| m.display_conversion_rate).unwrap_or(0.0),
            product_click_rate: panel.map(|m| m.product_click_rate).unwrap_or(0.0),
            return_pickup_fee: panel.map(|m| m.return_pickup_fee).unwrap_or(0.0),
            shelf_time: panel.map(|m| m.shelf_time.clone()).unwrap_or_default(),
            shipping_mode: panel.map(|m| m.shipping_mode.clone()).unwrap_or_default(),
            return_cancel_rate: panel
                .filter(|m| m.return_cancel_rate.is_finite() && m.return_cancel_rate > 0.0)
                .map(|m| m.return_cancel_rate),
        }
    }
}
