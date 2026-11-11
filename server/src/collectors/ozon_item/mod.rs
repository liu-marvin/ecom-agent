//! Ozon 商品模型与页面解析（门面）。
//!
//! 按职责分文件，全部通过 `pub use` 重新导出，`crate::collectors::*` 引用不受影响：
//!
//! | 文件 | 职责 |
//! |---|---|
//! | `item` | `RawOzonItem` 商品结构、`SourceStatus` 三级兜底标记 |
//! | `units` | 尺寸/重量文本解析、风控拦截页判定（与 1688 采集共用）|
//! | `plugin` | 插件 sku3 属性 API → 尺寸/重量 |
//! | `maozi` | 毛子 ERP 面板数据解析与回写 |
//! | `text` | 面板中文/俄文文案的数值解析（模块内私有）|
//! | `pdp` | 详情页字段解析、回写、`ListingDetail` 映射 |
//! | `variants` | 多变体 → `Vec<Sku>` |

mod item;
mod maozi;
mod pdp;
mod plugin;
mod text;
mod units;
mod variants;

pub use item::*;
pub use maozi::*;
pub use pdp::*;
pub use plugin::*;
pub use units::*;
pub use variants::*;


