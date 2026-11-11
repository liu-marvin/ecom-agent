//! 真实采集连接器（门面）。
//!
//! 本文件仅做模块聚合：`ozon_item` 承载 Ozon 商品模型与解析，
//! `collect_1688` 承载 1688 货源采集。两者均通过 `pub use` 重新导出，
//! 因此既有 `crate::collectors::*` 引用无需改动。

mod ozon_item;
mod collect_1688;

pub use ozon_item::*;
pub use collect_1688::*;

#[cfg(test)]
mod tests_collectors;
#[cfg(test)]
mod tests_collectors_pdp_fields;
