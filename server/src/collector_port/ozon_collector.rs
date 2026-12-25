//! 组合端口：`OzonCollector`（Ozon 采集会话 = 采集 + 补全 + 浮层 三者同体）。
//!
//! Rust 不允许 `dyn A + B + C`：`dyn` 列表仅首个非 auto trait 合法，其余必须为
//! `Send` / `Sync` 等 auto trait（编译器 E0225）。而 Ozon 会话需同时暴露
//! `ProductCollector` / `PageEnricher` / `OverlayNotifier` 三套方法（M5 设计 §3.4），
//! 故用组合 trait 承载三者 vtable。
//!
//! 适配器 `ElectronCollector` / `ExtensionCollector` 已实现三个子端口，
//! 借下方 blanket impl 自动获得 `OzonCollector`，无需逐类手写。
use crate::collector_port::{OverlayNotifier, PageEnricher, ProductCollector};

/// Ozon 采集会话组合端口：同时是 `ProductCollector` + `PageEnricher` + `OverlayNotifier`。
///
/// 调用方持 `Box<dyn OzonCollector>` 即可同时调用采集 / 补全 / 浮层三类方法，无需分别持三个对象。
pub trait OzonCollector: ProductCollector + PageEnricher + OverlayNotifier {}

impl<T> OzonCollector for T where T: ProductCollector + PageEnricher + OverlayNotifier {}
