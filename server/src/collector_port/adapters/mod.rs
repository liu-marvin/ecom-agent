//! 适配器子模块：类型别名 + 工厂入口薄层。
//!
//! 端口 impl 集中在既有适配器模块（`collectors.rs` / `source_collector.rs` /
//! `electron_*.rs`）内实现，本目录仅做类型别名 + 转发入口，避免大规模移动大文件
//! 造成回归风险（§1 适配器落地策略）。
pub mod electron_collector;
pub mod extension_collector;
