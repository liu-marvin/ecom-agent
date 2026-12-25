//! 跨范式标准市场快照（货架跟卖型、内容达人型、BuyBox 竞价型统一抽象）。

use std::collections::BTreeMap;

use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};

use crate::context::PlatformId;
use crate::money::Money;

/// 强类型扩展指标值，替代无约束动态 JSON 对象。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", content = "value", rename_all = "snake_case")]
pub enum MetricValue {
    Bool(bool),
    Int(i64),
    Decimal(Decimal),
    Text(String),
    StringList(Vec<String>),
    DecimalRange { min: Decimal, max: Decimal },
}

/// 需求侧标准信号。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DemandSignal {
    pub monthly_sales: i64,
    pub monthly_sales_revenue: Option<Money>,
    pub turnover_pct: Option<Decimal>,
    pub card_views: Option<i64>,
    pub search_views: Option<i64>,
    pub shelf_days: Option<i64>,
}

/// 价格分布与折扣信号。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PricingSignals {
    pub observed_deal_price: Option<Money>,
    pub cross_border_p25: Option<Money>,
    pub follow_lowest: Option<Money>,
    pub follow_p50: Option<Money>,
    pub discount_depth_pct: Option<Decimal>,
}

/// 跨范式竞争结构信号。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CompetitionSignal {
    /// 货架多卖家跟卖范式（如 Ozon / Wildberries）。
    FollowSell {
        seller_count: i64,
        cross_border_ratio: Option<Decimal>,
        cross_border_followable: bool,
    },
    /// 内容电商达人带货范式（如 TikTok Shop）。
    CreatorContent {
        active_creators: i64,
        video_count_30d: i64,
        top_creator_share: Option<Decimal>,
    },
    /// 黄金购物车竞价范式（如 Noon / Amazon）。
    BuyBox {
        competitor_count: i64,
        buybox_price: Option<Money>,
    },
    /// 单店直营/无公开同款竞争。
    Direct,
}

/// 履约与物流属性信号。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FulfillmentSignal {
    pub weight_g: Option<i64>,
    pub length_mm: Option<i64>,
    pub width_mm: Option<i64>,
    pub height_mm: Option<i64>,
    pub fulfillment_mode: String,
    pub delivery_scope: String,
}

/// 售后风险与经营效率信号。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RiskSignal {
    pub return_cancel_rate: Option<Decimal>,
    pub ad_spend_ratio: Option<Decimal>,
    pub promotion_days: Option<i64>,
    pub add_to_cart_rate: Option<Decimal>,
    pub conversion_rate: Option<Decimal>,
    pub rating: Option<Decimal>,
    pub review_count: Option<i64>,
}

/// 经防腐层翻译后的平台无关标准市场快照。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MarketSnapshot {
    pub platform: PlatformId,
    pub site: String,
    pub item_id: String,
    pub intel_provider: String,
    pub title: String,
    pub category_ref: String,
    pub listing_price: Money,
    pub demand: DemandSignal,
    pub pricing_signals: PricingSignals,
    pub competition: CompetitionSignal,
    pub fulfillment: FulfillmentSignal,
    pub risk: RiskSignal,
    pub metrics: BTreeMap<String, MetricValue>,
}
