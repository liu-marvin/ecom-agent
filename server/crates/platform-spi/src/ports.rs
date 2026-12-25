//! 平台、情报源、费率及未来 SaaS ERP 横向扩展能力端口定义（ISP 细粒度接口隔离）。

use std::collections::BTreeMap;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::context::{ExecutionContext, PlatformId};
use crate::money::{Currency, Money};
use crate::snapshot::MarketSnapshot;

/// SPI 层统一错误类型。
#[derive(Debug, Error)]
pub enum SpiError {
    #[error("不支持的平台或站点：{0}")]
    UnsupportedPlatform(String),
    #[error("数据翻译或参数校验失败：{0}")]
    Validation(String),
    #[error("外部接口调用失败：{0}")]
    Upstream(String),
    #[error("能力尚未接入：{0}")]
    NotImplemented(String),
}

/// 单项固定成本明细。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FeeLineItem {
    pub code: String,
    pub label: String,
    pub amount: Money,
}

/// 费率引擎测算输入（全采用强类型金额与小数费率）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FeeEvalInput {
    pub platform: PlatformId,
    pub site: String,
    pub fulfillment_mode: String,
    pub selling_price: Money,
    pub purchase_cost: Money,
    pub exchange_rate_to_settlement: Decimal,
    pub target_margin: Decimal,
    /// 站点本币售价（如 RUB），供按本币分档计费的平台费用（如电子服务费）使用。
    #[serde(default)]
    pub selling_price_local: Option<Money>,
    /// 除采购成本外的固定费用明细（如国内运费、国际运费、包材、代理等）。
    #[serde(default)]
    pub extra_fixed_costs: Vec<FeeLineItem>,
    /// 随售价比例扣减的变动费率映射（如 commission / ad_fee / vat / withdrawal / payment_processing / return_reserve / fx_buffer）。
    #[serde(default)]
    pub variable_rates: BTreeMap<String, Decimal>,
}

/// 利润压力测试明细（5% 保底价、降价 8% 抗压净利率、物流压线涨档试算）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MarginStressTest {
    pub floor_price_5pct: Money,
    pub price_drop_8pct_margin: Decimal,
    pub near_shipping_tier_boundary: bool,
    #[serde(default)]
    pub next_shipping_tier_margin: Option<Decimal>,
}

/// 平台费率引擎标准输出。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FeeBreakdown {
    pub selling_price: Money,
    pub fixed_costs: Vec<FeeLineItem>,
    pub variable_rate_total: Decimal,
    pub breakeven_price: Money,
    pub expected_profit: Money,
    pub expected_margin: Decimal,
    pub qualifies_target: bool,
    pub warnings: Vec<String>,
    #[serde(default)]
    pub stress_test: Option<MarginStressTest>,
}

/// 端口 1：电商平台基础连接器（商品读取、类目同步、刊登提交）。
#[async_trait]
pub trait MarketplaceConnector: Send + Sync {
    fn platform(&self) -> PlatformId;

    async fn fetch_item_snapshot(
        &self,
        ctx: &ExecutionContext,
        site: &str,
        item_id: &str,
    ) -> Result<MarketSnapshot, SpiError>;
}

/// 端口 2：第三方市场情报翻译源（将外部脏数据转化为标准 MarketSnapshot）。
pub trait MarketIntelProvider: Send + Sync {
    fn provider_id(&self) -> &'static str;
    fn platform(&self) -> PlatformId;
}

/// 端口 3：平台税费与利润引擎（按平台+站点+履约模式计算成本与盈亏平衡）。
pub trait PlatformFeeEngine: Send + Sync {
    fn platform(&self) -> PlatformId;

    fn evaluate(&self, input: &FeeEvalInput) -> Result<FeeBreakdown, SpiError>;
}

/// ERP 横向扩展能力端口（ISP 隔离，分期接入而不污染选品核心）。
#[async_trait]
pub trait StoreAnalyticsPort: Send + Sync {
    fn platform(&self) -> PlatformId;

    async fn sync_store_metrics(
        &self,
        ctx: &ExecutionContext,
        shop_id: &str,
        since: DateTime<Utc>,
    ) -> Result<(), SpiError>;
}

/// ERP 订单管理端口。
#[async_trait]
pub trait OrderManagementPort: Send + Sync {
    fn platform(&self) -> PlatformId;

    async fn pull_orders(
        &self,
        ctx: &ExecutionContext,
        shop_id: &str,
        since: DateTime<Utc>,
    ) -> Result<usize, SpiError>;
}

/// ERP 物流轨迹追踪端口。
#[async_trait]
pub trait LogisticsTrackingPort: Send + Sync {
    async fn query_tracking(
        &self,
        ctx: &ExecutionContext,
        tracking_no: &str,
    ) -> Result<String, SpiError>;
}

/// ERP 售后纠纷与退货维护端口。
#[async_trait]
pub trait AfterSalesPort: Send + Sync {
    fn platform(&self) -> PlatformId;

    async fn sync_after_sales_cases(
        &self,
        ctx: &ExecutionContext,
        shop_id: &str,
        settlement_currency: Currency,
    ) -> Result<usize, SpiError>;
}

/// ERP 广告投放与竞价策略端口。
#[async_trait]
pub trait AdsStrategyPort: Send + Sync {
    fn platform(&self) -> PlatformId;

    async fn sync_campaign_spend(
        &self,
        ctx: &ExecutionContext,
        shop_id: &str,
    ) -> Result<Money, SpiError>;
}
