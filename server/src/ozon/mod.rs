//! Ozon Seller API 上架模块。
//!
//! 提供两种上架方式，对应不同的业务场景和 API 接口：
//!
//! ## 一键上架（`quick_list::ozon_quick_list`）
//! - 接口：`POST /v1/product/import-by-sku`
//! - 场景：复制已有 Ozon 商品卡片（按 SKU），设置价格/名称/货号
//! - 前置条件：商品必须有有效的 Ozon SKU（`sku > 0`）
//! - 货号格式：`APT{id}`（不含 "local" 字样）
//! - 上架后自动补充条形码属性（`attribute_id=4179`），提高内容评分
//!
//! ## 编辑上架（`edit_list::ozon_edit_list`）—— 未来功能，暂未接入前端
//! - 接口：`POST /v3/product/import`
//! - 场景：从零创建或完整编辑商品卡片（含属性、图片、尺寸等）
//! - 需要完整的商品数据（类目、属性、图片、重量尺寸等）
//!
//! ## 费率与链接
//! - `fees::commission_rate` / `fees::ad_fee_rate`：按类目查官方费率
//! - `fees::extract_category_id_from_url`：从 Ozon 前台链接反解类目 ID
//!
//! 未配置密钥时如实返回错误，绝不伪造成功响应。

mod common;
mod edit_list;
mod fees;
mod quick_list;

pub use edit_list::ozon_edit_list;
pub use fees::*;
pub use quick_list::ozon_quick_list;


