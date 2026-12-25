//! 最小领域层（M4 数据访问层的实体）。
//!
//! 仅放 M4/M5/M6 真正需要的落库实体：`Task`/`Product`/`Source`/`Shop`。
//! 每个实体提供 `from_value`/`to_value` 行映射，并保留 `raw: Value` 作为未建模列的兜底，
//! 保证 50+ 列宽表（collected_products）在 M4 阶段 round-trip 不丢字段。
//!
//! 设计依据：docs/refactor_m4_design.md §3.1 / §7.5。
pub mod category_mapping;
pub mod listing_detail;
pub mod listing_draft;
pub mod product;
pub mod relevance;
pub mod shop;
pub mod sku;
pub mod source;
pub mod task;

// M4：重新导出实体，使 `crate::domain::Product` 等顶层路径可用。
// 修复 T0 漏写的 re-export（与 docs/refactor_m4_design.md §3.1 的引用路径一致），
// 落地后的 Repository 与 application 服务均按 `crate::domain::X` 导入。
pub use category_mapping::CategoryMapping;
pub use listing_detail::ListingDetail;
pub use listing_draft::ListingDraft;
pub use product::Product;
pub use relevance::{
    AiSignalFlags, RejectReason, RelevanceConfig, RelevanceContext, RelevanceOutcome,
    RelevanceVerdict,
};
pub use shop::Shop;
pub use sku::Sku;
pub use source::Source;
pub use task::Task;
