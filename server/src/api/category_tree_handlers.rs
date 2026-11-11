//! Ozon 类目树 reverse lookup API handler。
//!
//! 设计依据：AI 模块一键优化设计 §1.3 / §3.5。
//!
//! `GET /api/ozon/categories/:id` → `{ok: true, category: {...}}` 或 `{ok: false, error: "not found"}`

use axum::extract::{Path, Query};
use axum::response::Json;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::persistence::repositories::ozon_description_category_repository::{
    OzonDescriptionCategoryRepository, OzonDescriptionCategoryRow,
};

/// `GET /api/ozon/categories/:id`
///
/// 调 `OzonDescriptionCategoryRepository::reverse_lookup(id)`，返回类目详情含路径。
pub async fn category_tree_lookup(Path(id): Path<i64>) -> Json<Value> {
    let repo = crate::persistence::repositories::ozon_description_category_repository::OzonDescriptionCategoryRepository::from_global();
    match tokio::task::spawn_blocking(move || repo.reverse_lookup(id)).await {
        Ok(Ok(category)) => Json(json!({ "ok": true, "category": category })),
        Ok(Err(_)) => Json(json!({ "ok": false, "error": "not found" })),
        Err(e) => {
            log::warn!("[category_tree_lookup] spawn_blocking failed: {}", e);
            Json(json!({ "ok": false, "error": "internal error" }))
        }
    }
}

/// 类目树浏览查询参数。
///
/// - `language`：显示语言，`zh` 优先用中文名，`ru` 用英文（俄文）名，默认 `zh`；
/// - `parent_id`：树模式下的父节点 ID，0 表示顶层，默认 0（懒加载，不一次返回整棵树）；
/// - `search`：全局模糊搜索关键词，非空时进入搜索模式（返回扁平列表）；
/// - `limit`：搜索结果上限，默认 50。
#[derive(Debug, Deserialize)]
pub struct CategoryTreeBrowseQuery {
    #[serde(default = "default_language")]
    pub language: String,
    #[serde(default)]
    pub parent_id: i64,
    #[serde(default)]
    pub search: String,
    #[serde(default = "default_limit")]
    pub limit: u32,
}

fn default_language() -> String {
    "zh".to_string()
}

fn default_limit() -> u32 {
    50
}

/// 根据 `path_zh` 估算节点层级深度（路径按 `/` 分段的段数）。
///
/// 数据表未存储 `depth` 列，这里用完整路径段数近似，作为前端展示参考。
fn compute_depth(path_zh: &str) -> i32 {
    let trimmed = path_zh.trim();
    if trimmed.is_empty() {
        return 0;
    }
    trimmed.split('/').filter(|s| !s.trim().is_empty()).count() as i32
}

/// 将一行类目树节点序列化为前端所需的 JSON 结构。
///
/// 每个节点返回：`description_category_id` / `category_name`(ru) / `category_name_zh` /
/// `type_id` / `type_name_zh` / `depth` / `has_children` / `children_count` /
/// `path_zh` / `path_ru` / `display_name`(按 language 已选好的显示名)。
fn serialize_node(
    repo: &OzonDescriptionCategoryRepository,
    row: &OzonDescriptionCategoryRow,
    language: &str,
) -> Value {
    let children_count = repo.count_children(row.id).unwrap_or(0);
    let has_children = children_count > 0;
    // 数据表无独立 type_name 列；type_id>0 时以节点中文名作为类型名兜底。
    let type_name_zh = if row.type_id > 0 {
        row.name_zh.clone()
    } else {
        String::new()
    };
    let display_name = if language == "zh" {
        if row.name_zh.is_empty() {
            row.name_ru.clone()
        } else {
            row.name_zh.clone()
        }
    } else if row.name_ru.is_empty() {
        row.name_zh.clone()
    } else {
        row.name_ru.clone()
    };
    let depth = compute_depth(&row.path_zh);
    json!({
        "description_category_id": row.id,
        "category_name": row.name_ru,
        "category_name_zh": row.name_zh,
        "type_id": row.type_id,
        "type_name_zh": type_name_zh,
        "depth": depth,
        "has_children": has_children,
        "children_count": children_count,
        "path_zh": row.path_zh,
        "path_ru": row.path_ru,
        "display_name": display_name,
    })
}

/// `GET /api/ozon/category-tree`
///
/// 类目树浏览（手动选择降级入口）：
/// - 带 `search` → 全局模糊搜索，返回扁平列表（每项带 `path_zh` 上下文）；
/// - 不带 `search` 时按 `parent_id` 返回直接子节点（懒加载，顶层 parent_id=0）。
///
/// 统一错误格式：`{ ok: false, error: "..." }`。
pub async fn category_tree_browse(Query(params): Query<CategoryTreeBrowseQuery>) -> Json<Value> {
    let language = if params.language == "ru" {
        "ru".to_string()
    } else {
        "zh".to_string()
    };
    let search = params.search.trim().to_string();
    let parent_id = params.parent_id;
    let limit = params.limit;

    let result = tokio::task::spawn_blocking(move || {
        let repo = OzonDescriptionCategoryRepository::from_global();

        // 搜索模式：全局模糊搜索，返回扁平列表。
        if !search.is_empty() {
            let rows = match repo.search_tree(&search, limit) {
                Ok(r) => r,
                Err(e) => {
                    return json!({ "ok": false, "error": format!("search failed: {}", e) });
                }
            };
            let nodes: Vec<Value> = rows
                .iter()
                .map(|r| serialize_node(&repo, r, &language))
                .collect();
            return json!({
                "ok": true,
                "mode": "search",
                "language": language,
                "query": search,
                "total": nodes.len(),
                "nodes": nodes,
            });
        }

        // 树模式：按 parent_id 返回直接子节点（懒加载，不一次返回整棵树）。
        let rows = match if parent_id == 0 {
            repo.get_toplevel_nodes()
        } else {
            repo.get_children(parent_id)
        } {
            Ok(r) => r,
            Err(e) => {
                return json!({ "ok": false, "error": format!("browse failed: {}", e) });
            }
        };
        let nodes: Vec<Value> = rows
            .iter()
            .map(|r| serialize_node(&repo, r, &language))
            .collect();
        json!({
            "ok": true,
            "mode": "tree",
            "language": language,
            "parent_id": parent_id,
            "total": nodes.len(),
            "nodes": nodes,
        })
    })
    .await;

    match result {
        Ok(v) => Json(v),
        Err(e) => {
            log::warn!("[category_tree_browse] spawn_blocking failed: {}", e);
            Json(json!({ "ok": false, "error": "internal error" }))
        }
    }
}

/// `POST /api/ozon/category-tree/sync`
///
/// 系统设置页「立即同步分类」：按当前**已保存**的 Seller 凭证全量拉取类目树
/// （DEFAULT 俄文 + ZH_HANS 中文）并 upsert 到 `ozon_description_categories`。
/// 返回 `{ok, synced}` 或 `{ok:false, error}`（error 已含 Ozon code 7/16 诊断）。
pub async fn category_tree_sync() -> Json<Value> {
    Json(crate::sync_category_tree().await)
}
