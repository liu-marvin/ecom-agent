//! 共享契约与多平台服务提供者接口（SPI）：绝对零 I/O，严禁具体平台逻辑。

pub mod context;
pub mod money;
pub mod ports;
pub mod snapshot;

pub use context::{ExecutionContext, PlatformId};
pub use money::{Currency, Money, MoneyError};
pub use ports::{
    AdsStrategyPort, AfterSalesPort, FeeBreakdown, FeeEvalInput, FeeLineItem,
    LogisticsTrackingPort, MarginStressTest, MarketIntelProvider, MarketplaceConnector,
    OrderManagementPort, PlatformFeeEngine, SpiError, StoreAnalyticsPort,
};
pub use rust_decimal::Decimal;
pub use snapshot::{
    CompetitionSignal, DemandSignal, FulfillmentSignal, MarketSnapshot, MetricValue,
    PricingSignals, RiskSignal,
};
