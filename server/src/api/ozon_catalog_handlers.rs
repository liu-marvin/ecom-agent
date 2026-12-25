//! Ozon 类目目录统一 API handler。
//!
//! 全部读路径都走 `ozon_category_catalog` 一张表：
//!
//! | 端点 | 用途 | 替代的旧端点 |
//! |---|---|---|
//! | `GET /api/ozon/catalog/tree` | 树形懒加载（手动选择类目） | `GET /api/ozon/category-tree` |
//! | `GET /api/ozon/catalog/search` | 全局模糊搜索 | 同上（search 模式） |
//! | `GET /api/ozon/catalog/lookup` | 按 cid / type_id 查类目详情 | `GET /api/ozon/categories/:id` |
//! | `GET /api/ozon/catalog/attributes` | 按 cid+type_id 读属性库 | `GET /api/ozon/attributes/categories/:cid` |
//! | `POST /api/ozon/catalog/sync` | 手动触发同步（两源） | `POST /api/ozon/category-tree/sync` + `/attributes/sync` |
//! | `GET /api/ozon/catalog/sync/status` | 同步进度与统计 | `GET /api/ozon/attributes/sync/status` |
//!
//! # 旧端点的问题
//!
//! - `/api/ozon/categories/:id` 按 `id` 主键查 `ozon_description_categories`（生产库 0 行），
//!   且 type_id 不是主键 → 手动填 ID 必然报「类目未找到」。
//! - `/api/ozon/category-tree` 读同一张空表 → 手动选择类目加载不出。

use axum::extract::Query;
use axum::response::Json;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::application::ozon_catalog::{CatalogSyncService, SyncOptions};
use crate::persistence::repositories::ozon_category_catalog_repository::OzonCategoryCatalogRepository;

fn repo() -> OzonCategoryCatalogRepository {
    OzonCategoryCatalogRepository::from_global()
}

/// 树形浏览 / 搜索的查询参数。
#[derive(Debug, Deserialize)]
pub struct CatalogBrowseQuery {
    /// 显示语言：`zh` 优先中文名，`ru` 优先俄文名，默认 `zh`。
    #[serde(default = "default_language")]
    pub language: String,
    /// 父节点 id，0 表示顶层。
    #[serde(default)]
    pub parent_id: i64,
    /// 搜索关键词，非空时进入搜索模式。
    #[serde(default)]
    pub search: String,
    /// 结果上限。
    #[serde(default = "default_limit")]
    pub limit: u32,
}

fn default_language() -> String {
    "zh".to_string()
}

fn default_limit() -> u32 {
    50
}

/// 规范化语言参数（只认 `ru`，其余一律 `zh`）。
fn norm_lang(s: &str) -> String {
    if s == "ru" {
        "ru".to_string()
    } else {
        "zh".to_string()
    }
}

/// `GET /api/ozon/catalog/tree`
///
/// 树形懒加载：按 `parent_id` 返回直接子节点。带 `search` 时走全局搜索。
pub async fn catalog_tree(Query(q): Query<CatalogBrowseQuery>) -> Json<Value> {
    let lang = norm_lang(&q.language);
    let search = q.search.trim().to_string();
    let parent_id = q.parent_id;
    let limit = q.limit;

    let result = tokio::task::spawn_blocking(move || {
        let repo = repo();

        if !search.is_empty() {
            let rows = match repo.search(&search, limit) {
                Ok(r) => r,
                Err(e) => return json!({ "ok": false, "error": format!("搜索失败: {e}") }),
            };
            let nodes: Vec<Value> = rows
                .iter()
                .map(|r| {
                    r.to_api_value(
                        &lang,
                        repo.count_children(r.description_category_id).unwrap_or(0),
                    )
                })
                .collect();
            return json!({
                "ok": true, "mode": "search", "language": lang,
                "query": search, "total": nodes.len(), "nodes": nodes,
            });
        }

        let rows = match repo.get_children(parent_id) {
            Ok(r) => r,
            Err(e) => return json!({ "ok": false, "error": format!("浏览失败: {e}") }),
        };
        let nodes: Vec<Value> = rows
            .iter()
            .map(|r| {
                r.to_api_value(
                    &lang,
                    repo.count_children(r.description_category_id).unwrap_or(0),
                )
            })
            .collect();
        json!({
            "ok": true, "mode": "tree", "language": lang,
            "parent_id": parent_id, "total": nodes.len(), "nodes": nodes,
        })
    })
    .await;

    match result {
        Ok(v) => Json(v),
        Err(e) => {
            log::warn!("[catalog_tree] spawn_blocking failed: {e}");
            Json(json!({ "ok": false, "error": "internal error" }))
        }
    }
}

/// `GET /api/ozon/catalog/search`
///
/// 全局模糊搜索（匹配俄文名/中文名/俄文路径/中文路径），叶子优先。
pub async fn catalog_search(Query(q): Query<CatalogBrowseQuery>) -> Json<Value> {
    catalog_tree(Query(q)).await
}

/// lookup 查询参数。
#[derive(Debug, Deserialize)]
pub struct CatalogLookupQuery {
    /// `description_category_id`。
    #[serde(default)]
    pub cid: i64,
    /// `type_id`；为 0 时返回该 cid 下全部 type_id 行。
    #[serde(default)]
    pub type_id: i64,
    /// 显示语言。
    #[serde(default = "default_language")]
    pub language: String,
}

/// `GET /api/ozon/catalog/lookup`
///
/// 按复合键 `(cid, type_id)` 查类目详情。`type_id=0` 时返回该 cid 下全部 type_id 行
/// （一个 cid 可挂多个 type_id）。
///
/// 修复旧 `/api/ozon/categories/:id` 的两个问题：
/// 1. 旧端点按 `id` 主键查空表 `ozon_description_categories` → 必然 not found
/// 2. type_id 不是主键 → 用 type_id 查永远查不到
pub async fn catalog_lookup(Query(q): Query<CatalogLookupQuery>) -> Json<Value> {
    let cid = q.cid;
    let type_id = q.type_id;
    let lang = norm_lang(&q.language);

    let result = tokio::task::spawn_blocking(move || {
        let repo = repo();

        // 只给 type_id：反查（type_id 在新表不是主键，可能对应多个 cid）。
        if cid <= 0 && type_id > 0 {
            let rows = match repo.find_by_type_id(type_id) {
                Ok(r) => r,
                Err(e) => return json!({ "ok": false, "error": format!("查询失败: {e}") }),
            };
            if rows.is_empty() {
                return json!({ "ok": false, "error": "not found" });
            }
            let nodes: Vec<Value> = rows
                .iter()
                .map(|r| {
                    r.to_api_value(
                        &lang,
                        repo.count_children(r.description_category_id).unwrap_or(0),
                    )
                })
                .collect();
            return json!({ "ok": true, "categories": nodes, "total": nodes.len() });
        }

        if cid <= 0 {
            return json!({ "ok": false, "error": "cid 或 type_id 至少提供一个" });
        }

        if type_id > 0 {
            return match repo.find(cid, type_id) {
                Ok(Some(row)) => {
                    let children = repo.count_children(cid).unwrap_or(0);
                    json!({ "ok": true, "category": row.to_api_value(&lang, children) })
                }
                Ok(None) => json!({ "ok": false, "error": "not found" }),
                Err(e) => json!({ "ok": false, "error": format!("查询失败: {e}") }),
            };
        }

        // type_id=0：返回该 cid 下全部行。
        let rows = match repo.find_by_cid(cid) {
            Ok(r) => r,
            Err(e) => return json!({ "ok": false, "error": format!("查询失败: {e}") }),
        };
        if rows.is_empty() {
            return json!({ "ok": false, "error": "not found" });
        }
        let type_ids: Vec<i64> = rows.iter().map(|r| r.type_id).filter(|t| *t > 0).collect();
        let nodes: Vec<Value> = rows
            .iter()
            .map(|r| r.to_api_value(&lang, repo.count_children(cid).unwrap_or(0)))
            .collect();
        json!({
            "ok": true, "categories": nodes, "total": nodes.len(),
            "type_ids": type_ids,
        })
    })
    .await;

    match result {
        Ok(v) => Json(v),
        Err(e) => {
            log::warn!("[catalog_lookup] spawn_blocking failed: {e}");
            Json(json!({ "ok": false, "error": "internal error" }))
        }
    }
}

/// 属性查询参数。
#[derive(Debug, Deserialize)]
pub struct CatalogAttrsQuery {
    #[serde(default)]
    pub cid: i64,
    #[serde(default)]
    pub type_id: i64,
}

/// `GET /api/ozon/catalog/attributes`
///
/// 读类目属性库（`attributes_json`），供编辑页「属性库映射」使用。
pub async fn catalog_attributes(Query(q): Query<CatalogAttrsQuery>) -> Json<Value> {
    let cid = q.cid;
    let type_id = q.type_id;

    let result = tokio::task::spawn_blocking(move || {
        let repo = repo();
        let row = if type_id > 0 {
            repo.find(cid, type_id)
        } else {
            // 无 type_id：取该 cid 下第一个有属性的行。
            repo.find_by_cid(cid)
                .map(|rows| rows.into_iter().find(|r| r.attribute_count > 0))
        };
        match row {
            Ok(Some(r)) => {
                let attrs: Value = serde_json::from_str(&r.attributes_json).unwrap_or(json!([]));
                json!({
                    "ok": true,
                    "description_category_id": r.description_category_id,
                    "type_id": r.type_id,
                    "name_ru": r.name_ru,
                    "name_zh": r.name_zh,
                    "path_ru": r.path_ru,
                    "attribute_count": r.attribute_count,
                    "attributes": attrs,
                    "attributes_json": r.attributes_json,
                    "source": r.source,
                })
            }
            Ok(None) => json!({ "ok": false, "error": "该类目无属性数据，请先同步" }),
            Err(e) => json!({ "ok": false, "error": format!("查询失败: {e}") }),
        }
    })
    .await;

    match result {
        Ok(v) => Json(v),
        Err(e) => {
            log::warn!("[catalog_attributes] spawn_blocking failed: {e}");
            Json(json!({ "ok": false, "error": "internal error" }))
        }
    }
}

/// 同步请求体。
#[derive(Debug, Deserialize)]
pub struct CatalogSyncBody {
    /// 数据源：`seller_api` | `seller_cookie`。默认 `seller_api`。
    #[serde(default = "default_source")]
    pub source: String,
    /// 是否抓属性（false = 只同步类目树，用于快速修复类目名）。
    #[serde(default = "default_true")]
    pub with_attributes: bool,
    /// **先清空本地目录再全量重抓**（从 0 开始，不复用任何已有数据）。
    /// 默认 false（增量 upsert）。
    #[serde(default)]
    pub reset: bool,
    /// 属性抓取起始下标（断点续传）。默认 0 = 从头开始。
    #[serde(default)]
    pub start: Option<usize>,
    /// 属性抓取数量上限（0/None = 全部）。默认全量。
    #[serde(default)]
    pub count: Option<usize>,
}

fn default_source() -> String {
    crate::application::ozon_catalog::SOURCE_SELLER_API.to_string()
}

fn default_true() -> bool {
    true
}

/// `POST /api/ozon/catalog/sync`
///
/// 手动触发一次同步。这是**唯一**的同步入口（后台自动同步已全部移除）。
///
/// 默认从 0 开始全量抓取（`start=0, count=0`）。
/// `reset=true` 时先清空本地目录再重抓，用于数据不同步时彻底重建。
pub async fn catalog_sync(Json(body): Json<CatalogSyncBody>) -> Json<Value> {
    let mut opts = SyncOptions::from_runtime(&body.source);
    opts.with_attributes = body.with_attributes;
    opts.reset = body.reset;
    // 显式传参才覆盖运行时配置；不传即用默认的全量（start=0, count=0）。
    if let Some(s) = body.start {
        opts.start = s;
    }
    if let Some(c) = body.count {
        opts.count = c;
    }
    if let Err(e) = opts.validate() {
        return Json(json!({ "ok": false, "error": e }));
    }
    let service = CatalogSyncService::from_global();
    Json(service.sync(&opts).await)
}

/// `GET /api/ozon/catalog/sync/status`
///
/// 同步进度 + 目录统计（设置页轮询）。
pub async fn catalog_sync_status() -> Json<Value> {
    let result = tokio::task::spawn_blocking(|| CatalogSyncService::from_global().status()).await;
    match result {
        Ok(v) => Json(v),
        Err(e) => {
            log::warn!("[catalog_sync_status] spawn_blocking failed: {e}");
            Json(json!({ "ok": false, "error": "internal error" }))
        }
    }
}
