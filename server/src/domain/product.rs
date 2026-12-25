//! 商品领域实体：`collected_products` 表行映射（50+ 列宽表）。
//!
//! `raw: Value` 兜底策略（docs/refactor_m4_design.md §3.1 / §7.5）：
//! - `from_value(v)` 解析已建模字段，并把整行作为 `raw` 保存；
//! - `to_value()` 直接返回 `raw`，保证 50+ 列 round-trip 不丢字段。
//!   插入场景由 `SourcingService::insert_product` 构造完整 `raw`（含全部列）。
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Product {
    pub id: i64,
    pub task_id: i64,
    pub task_name: String,
    pub image: String,
    pub description: String,
    pub title: String,
    pub listing_status: String,
    pub price_basis: String,
    /// 核价所用的配送分类：cross_border / local / all（见 offer_stats::ScopeFilter）。
    pub pricing_scope: String,
    pub collection_price: f64,
    pub follow_seller_count: i64,
    pub follow_lowest_price: f64,
    pub source_price: f64,
    pub intl_logistics: f64,
    pub category_commission_rate: f64,
    pub ad_fee_rate: f64,
    pub tail_logistics: f64,
    pub other_fee: f64,
    pub competitor_profit: f64,
    pub my_price: f64,
    pub profit_margin: f64,
    /// 定价决策类型：market_ceiling / market_ceiling_below_target / no_ceiling_needs_review / below_breakeven
    pub pricing_decision: String,
    /// 定价预警信息（JSON 数组）
    pub pricing_warnings: String,
    /// 盈亏平衡价
    pub breakeven_price: f64,
    /// 真实成交价（卢布 / 人民币）与来源、假设基准对照
    pub deal_price_rub: Option<f64>,
    pub deal_price_cny: Option<f64>,
    pub deal_price_source: String,
    pub hypothetical_price_cny: Option<f64>,
    pub hypothetical_profit_cny: Option<f64>,
    pub hypothetical_margin: Option<f64>,
    pub weight_kg: Option<f64>,
    /// 1688 货源实测尺寸（cm）。M4 由 `apply_source` 回写；缺失为 NULL，避免把 0 当作真实取值。
    pub length_cm: Option<f64>,
    pub width_cm: Option<f64>,
    pub height_cm: Option<f64>,
    pub ozon_category_id: i64,
    pub category_name: String,
    pub collected_at: Option<String>,
    pub ozon_url: String,
    pub sku: i64,
    pub seo_url: String,
    pub old_price: f64,
    pub rating: f64,
    pub review_count: i64,
    pub images: Vec<String>,
    pub has_list_carousel: bool,
    pub source_status: String,
    pub source_freight_price: Option<f64>,
    pub reference_image_urls: Vec<String>,
    /// 未建模列的兜底（plugin_*/maozi_*/monthly_*/ad_*/promotion_*/card_*/search_*/return_pickup_fee/shelf_time/shipping_mode 等）。
    pub raw: Value,
}

impl Product {
    pub fn from_value(v: &Value) -> Self {
        let obj = v.as_object();
        let get_str = |k: &str| -> String {
            obj.and_then(|m| m.get(k))
                .and_then(|x| x.as_str())
                .unwrap_or("")
                .to_string()
        };
        let get_i64 = |k: &str| -> i64 {
            obj.and_then(|m| m.get(k))
                .and_then(|x| x.as_i64())
                .unwrap_or(0)
        };
        let get_f64 = |k: &str| -> f64 {
            obj.and_then(|m| m.get(k))
                .and_then(|x| x.as_f64())
                .unwrap_or(0.0)
        };
        let get_opt_f64 =
            |k: &str| -> Option<f64> { obj.and_then(|m| m.get(k)).and_then(|x| x.as_f64()) };
        let get_opt_str = |k: &str| -> Option<String> {
            obj.and_then(|m| m.get(k))
                .and_then(|x| x.as_str())
                .map(|s| s.to_string())
        };
        Product {
            id: get_i64("id"),
            task_id: get_i64("task_id"),
            task_name: get_str("task_name"),
            image: get_str("image"),
            description: get_str("description"),
            title: get_str("title"),
            listing_status: get_str("listing_status"),
            price_basis: get_str("price_basis"),
            pricing_scope: get_str("pricing_scope"),
            collection_price: get_f64("collection_price"),
            follow_seller_count: get_i64("follow_seller_count"),
            follow_lowest_price: get_f64("follow_lowest_price"),
            source_price: get_f64("source_price"),
            intl_logistics: get_f64("intl_logistics"),
            category_commission_rate: get_f64("category_commission_rate"),
            ad_fee_rate: get_f64("ad_fee_rate"),
            tail_logistics: get_f64("tail_logistics"),
            other_fee: get_f64("other_fee"),
            competitor_profit: get_f64("competitor_profit"),
            my_price: get_f64("my_price"),
            profit_margin: get_f64("profit_margin"),
            pricing_decision: get_str("pricing_decision"),
            pricing_warnings: get_str("pricing_warnings"),
            breakeven_price: get_f64("breakeven_price"),
            deal_price_rub: get_opt_f64("deal_price_rub"),
            deal_price_cny: get_opt_f64("deal_price_cny"),
            deal_price_source: get_str("deal_price_source"),
            hypothetical_price_cny: get_opt_f64("hypothetical_price_cny"),
            hypothetical_profit_cny: get_opt_f64("hypothetical_profit_cny"),
            hypothetical_margin: get_opt_f64("hypothetical_margin"),
            weight_kg: get_opt_f64("weight_kg"),
            length_cm: get_opt_f64("length_cm"),
            width_cm: get_opt_f64("width_cm"),
            height_cm: get_opt_f64("height_cm"),
            ozon_category_id: get_i64("ozon_category_id"),
            category_name: get_str("category_name"),
            collected_at: get_opt_str("collected_at"),
            ozon_url: get_str("ozon_url"),
            sku: get_i64("sku"),
            seo_url: get_str("seo_url"),
            old_price: get_f64("old_price"),
            rating: get_f64("rating"),
            review_count: get_i64("review_count"),
            images: obj
                .and_then(|m| m.get("images"))
                .and_then(|x| x.as_str())
                .and_then(|s| serde_json::from_str::<Vec<String>>(s).ok())
                .unwrap_or_default(),
            has_list_carousel: obj
                .and_then(|m| m.get("has_list_carousel"))
                .and_then(|x| x.as_i64().map(|v| v != 0).or_else(|| x.as_bool()))
                .unwrap_or(false),
            source_status: get_str("source_status"),
            source_freight_price: get_opt_f64("source_freight_price"),
            reference_image_urls: obj
                .and_then(|m| m.get("reference_image_urls"))
                .and_then(|x| x.as_str())
                .and_then(|s| serde_json::from_str::<Vec<String>>(s).ok())
                .unwrap_or_default(),
            raw: v.clone(),
        }
    }

    /// 返回完整行：`raw` 即原始 `SELECT *` 行（含全部列），M4 阶段直接复用，不丢字段。
    pub fn to_value(&self) -> Value {
        self.raw.clone()
    }
}
