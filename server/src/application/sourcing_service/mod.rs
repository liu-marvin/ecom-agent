//! 货源选品用例服务：1688 货源搜索、利润筛选、尺寸/运费计算、商品与货源入库、
//! 延迟补全编排。
//!
//! 子模块划分（仅移动/提取，行为不变）：
//! - `find`：图搜找同款 + 利润筛选主循环
//! - `evaluate`：单源利润评估纯计算
//! - `pricing_recompute`：补全后重算定价
//! - `collector`：补全编排（Electron 驱动 / 遍历商品 / 图搜 / 回写）
//! - `process`：单商品图搜结果回写
//! - `persistence`：主商品 / 货源入库
//! - `product_raw`：商品行 raw 列组装
//! - `relevance*`：货源与 Ozon 商品的相关性闸门（三处入库链路共用）
//!
//! 定价数学（`compute_insert_pricing` / `compute_intl_logistics` / `evaluate_profit` 等）
//! 留在同级 `profit_calc.rs`（第二个 `impl SourcingService` 块），本目录不重复承载。

pub struct SourcingService;

pub(crate) mod unit_quote;
pub(crate) mod variant_quote;
pub(crate) mod variant_recall;
pub(crate) mod quote_audit;
pub mod attempts;
pub mod collector;
pub mod evaluate;
pub mod find;
pub mod find_v2;
pub mod persistence;
pub mod pricing_recompute;
pub mod process;
pub mod product_raw;
pub mod relevance;
pub mod relevance_ai;
pub mod relevance_rules;
pub mod relevance_text;

// 测试通道：恢复原单文件模块命名空间，供 tests 的 use super::* 取用。
#[cfg(test)]
#[allow(unused_imports)]
pub(crate) use crate::source_collector::SourceFindResult;
#[cfg(test)]
#[allow(unused_imports)]
pub(crate) use serde_json::json;

#[cfg(test)]
#[path = "tests_sourcing_service.rs"]
mod tests_sourcing_service;

#[cfg(test)]
#[path = "tests_relevance.rs"]
mod tests_relevance;

#[cfg(test)]
#[path = "tests_attempts.rs"]
mod tests_attempts;

#[cfg(test)]
#[path = "tests_commission_zero.rs"]
mod tests_commission_zero;
