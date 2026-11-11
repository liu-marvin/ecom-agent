//! 采集端口与适配层（M5）：把过载的 `CollectorTrait` 拆分为 4 个单一职责端口（依赖倒置）。
//!
//! 端口 trait：
//! - [`ProductCollector`]：Ozon 商品采集（采集 / 滚动 / 拦截检测 / 关闭）。
//! - [`SourceCollector`]：1688 货源采集（图搜同款 / 详情抽取 / 关闭）。
//! - [`PageEnricher`]：页面数据补全（enrich_* 5 个方法）。
//! - [`OverlayNotifier`]：页面状态浮层通知（后端仅发事件，M7 由客户端实现替换）。
//!
//! 适配器（既有逻辑保留，仅新增 `impl 端口 for 既有Struct` 转发，行为零差）：
//! - `ElectronCollector`（唯一实现，Phase 2 起不再有 CDP 分支）。
//! - `ExtensionCollector`（M7 收敛占位，本次仅桩）。
//!
//! 工厂 [`factory`] 直接构建 Electron 适配器；application 服务只依赖端口 trait，
//! 不依赖具体适配器实现。
//!
//! 详见 `docs/refactor_m5_design.md`。
pub mod adapters;
pub mod factory;
pub mod overlay_notifier;
pub mod ozon_collector;
pub mod page_enricher;
pub mod product_collector;
pub mod source_collector;
pub mod types;

// 便捷重导出：application 层 `use crate::collector_port::{ProductCollector, ...}` 即可。
pub use factory::{build_overlay_notifier, build_product_collector, build_source_collector};
pub use overlay_notifier::{NullOverlayNotifier, OverlayNotifier};
pub use ozon_collector::OzonCollector;
pub use page_enricher::PageEnricher;
pub use product_collector::ProductCollector;
pub use source_collector::SourceCollector;
pub use types::{RawOzonItem, ScrollResult, SourceFindResult, SourceProduct};
