//! Ozon 类目目录统一同步：两个数据源 → 同一张 `ozon_category_catalog`。
//!
//! # 目标
//!
//! 无论 Seller API 同步还是 Cookie（EgoLite 登录态）同步，都写入**同一张表**，
//! 存储结构完全一致，仅 `source` 字段区分数据源。编辑页的「手动选择类目」
//! 「匹配俄语类目」「AI 推荐类目」「属性库映射」全部读这一张表。
//!
//! # 旧实现的问题（issue 排查结论）
//!
//! 1. **两张表割裂**：`ozon_description_categories`（Seller API）与 `ozon_categories`（Cookie）
//!    结构不同、编辑页与设置页各读一张 → 手动选择类目加载不出、手动填 ID 报「类目未找到」。
//! 2. **覆盖 bug**：旧 `ozon_categories` 的 upsert 全字段覆盖，属性抓取阶段把
//!    `name_ru`/`path_ru`/`type_id` 传空串 → 实测 3158 行类目名被清掉 3138 行。
//!    本模块用 [`OzonCategoryCatalogRepository::upsert_tree_fields`] /
//!    [`OzonCategoryCatalogRepository::upsert_attribute_fields`] 分列写根治。
//! 3. **中间节点丢失**：旧 `parse_seller_tree` 只输出叶子，树形浏览无从展开。
//! 4. **多 type_id 丢失**：旧 `flatten_node` 末级只取 `children.first()`，
//!    实测 693 个 cid 挂多个 type_id 被丢弃。
//! 5. **后台自动同步**：启动即同步 + 24h 定时，无法控制且持续破坏数据。
//!    现已全部移除，统一由设置页手动触发。
//!
//! # 同步流程
//!
//! ```text
//! POST /api/ozon/catalog/sync { source }
//!   ① 拉类目树（源适配器）→ Vec<CatalogNode>（含中间节点）
//!   ② upsert 树字段（不碰 attributes_json）
//!   ③ 拉属性（源适配器）→ Vec<(cid, type_id, attrs_json, count)>
//!   ④ upsert 属性字段（不碰树字段）
//!   ⑤ 更新 ozon_catalog_sync_state（进度 / 错误）
//! ```

pub mod model;
pub mod seller_api;
pub mod seller_cookie;
pub mod service;

pub use model::{CatalogAttribute, CatalogNode, SOURCE_SELLER_API, SOURCE_SELLER_COOKIE};
pub use service::{CatalogSyncService, SyncOptions};
