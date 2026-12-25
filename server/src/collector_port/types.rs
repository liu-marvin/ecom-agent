//! 原始采集 DTO 重导出（interim，§8.2）。
//!
//! 端口 trait 签名需引用这些原始类型。为不移动大文件（`collectors.rs` 约 2617 行、
//! `source_collector.rs` 约 4838 行），先用 `pub use` 重导出（端口模块 interim 依赖
//! 适配器 pub 类型，仅数据层面）。后续清理可把原始 DTO 移入 `domain::raw`（见 §8.2）。
//!
//! application 层只 `use crate::collector_port::types::*`，**不直接** `use crate::collectors`。
pub use crate::collectors::{RawOzonItem, ScrollResult};
pub use crate::source_collector::{SourceFindResult, SourceProduct};
