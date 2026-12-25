//! Seller API 数据源适配器：`/v1/description-category/tree` + `/attribute`。
//!
//! # 树结构（官方契约）
//!
//! ```text
//! { result: [ { description_category_id, category_name, disabled, children: [...] } ] }
//! ```
//!
//! - 中间节点：带 `description_category_id` + `children`（含子类目）
//! - 末级 desc_cat：`children` 全是 **type 节点** `{type_name, type_id, disabled, children: []}`，
//!   **type 节点没有 `description_category_id`**
//!
//! # 与旧实现的差异
//!
//! 旧 `flatten_node`（`ozon_category_sync_service.rs`）末级只取 `children.first()`，
//! 一个 desc_cat 下的其余 type 被丢弃（实测 693 个 cid 挂多个 type_id）。
//! 本适配器为**每个 type 节点各产出一行**，主键 `(cid, type_id)`。
//!
//! # 双语
//!
//! 官方支持 `language` 请求体：`DEFAULT` 俄文 / `ZH_HANS` 简体中文。
//! 拉两次按 `description_category_id` 合并，避免 AI 翻译成本。

use std::collections::HashMap;

use serde_json::Value;

use crate::application::ozon_catalog::model::{
    as_i64_loose, as_string_loose, CatalogAttribute, CatalogNode, SOURCE_SELLER_API,
};

/// 语言：俄文（官方 DEFAULT）。
pub const LANG_RU: &str = "DEFAULT";
/// 语言：简体中文（官方 ZH_HANS）。
pub const LANG_ZH: &str = "ZH_HANS";

/// 递归遍历 Seller API 类目树，产出**含中间节点**的归一化节点列表。
///
/// `ru_tree` / `zh_tree` 分别是 `DEFAULT` / `ZH_HANS` 的原始响应；
/// 中文名按 `description_category_id` 合并，缺失时留空。
///
/// # type 节点处理
///
/// type 节点无 `description_category_id`，继承父 desc_cat 的 cid，
/// 每个 type 产出一行 `(cid, type_id)`，`is_leaf = true`。
pub fn flatten_tree(ru_tree: &Value, zh_tree: Option<&Value>) -> Vec<CatalogNode> {
    let zh_names = zh_tree.map(build_zh_name_map).unwrap_or_default();
    let mut out = Vec::new();
    let empty: Vec<Value> = Vec::new();
    let result = ru_tree
        .get("result")
        .and_then(|v| v.as_array())
        .unwrap_or(&empty);
    for node in result {
        walk(node, 0, 0, &zh_names, &mut out);
    }
    out
}

/// 建立 cid → 中文类目名映射（供合并）。
fn build_zh_name_map(tree: &Value) -> HashMap<i64, String> {
    let mut map = HashMap::new();
    let empty: Vec<Value> = Vec::new();
    let result = tree
        .get("result")
        .and_then(|v| v.as_array())
        .unwrap_or(&empty);
    for node in result {
        collect_zh(node, &mut map);
    }
    map
}

fn collect_zh(node: &Value, map: &mut HashMap<i64, String>) {
    let Some(cid) = as_i64_loose(node.get("description_category_id")) else {
        return;
    };
    if cid == 0 {
        return;
    }
    let name = as_string_loose(node.get("category_name"));
    if !name.is_empty() {
        map.insert(cid, name);
    }
    if let Some(children) = node.get("children").and_then(|v| v.as_array()) {
        for child in children {
            collect_zh(child, map);
        }
    }
}

/// 递归处理单个 desc_cat 节点。
fn walk(
    node: &Value,
    parent_id: i64,
    depth: i32,
    zh_names: &HashMap<i64, String>,
    out: &mut Vec<CatalogNode>,
) {
    let Some(cid) = as_i64_loose(node.get("description_category_id")) else {
        return;
    };
    if cid == 0 {
        return;
    }
    let name_ru = as_string_loose(node.get("category_name"));
    let name_zh = zh_names.get(&cid).cloned().unwrap_or_default();
    let disabled = node
        .get("disabled")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let children = node.get("children").and_then(|v| v.as_array());

    // 区分「子类目」与「type 节点」：前者带 description_category_id，后者只带 type_id。
    let (desc_children, type_children): (Vec<&Value>, Vec<&Value>) = children
        .map(|arr| {
            arr.iter().partition(|c| {
                as_i64_loose(c.get("description_category_id")).is_some_and(|id| id != 0)
            })
        })
        .unwrap_or_default();

    if !desc_children.is_empty() {
        // 中间节点：type_id=0，不可挂商品。
        out.push(CatalogNode {
            description_category_id: cid,
            type_id: 0,
            parent_category_id: parent_id,
            depth,
            is_leaf: false,
            disabled,
            name_ru: name_ru.clone(),
            name_zh: name_zh.clone(),
            path_ru: String::new(),
            path_zh: String::new(),
            source: SOURCE_SELLER_API.to_string(),
        });
        for child in desc_children {
            walk(child, cid, depth + 1, zh_names, out);
        }
        return;
    }

    if type_children.is_empty() {
        // 无子类目也无 type：仍落一行中间节点，避免树形浏览出现断头分支。
        out.push(CatalogNode {
            description_category_id: cid,
            type_id: 0,
            parent_category_id: parent_id,
            depth,
            is_leaf: false,
            disabled,
            name_ru,
            name_zh,
            path_ru: String::new(),
            path_zh: String::new(),
            source: SOURCE_SELLER_API.to_string(),
        });
        return;
    }

    // 末级 desc_cat：每个 type 节点各产出一行（修复旧实现只取 first 的丢弃问题）。
    for t in type_children {
        let type_id = as_i64_loose(t.get("type_id")).unwrap_or(0);
        if type_id == 0 {
            continue;
        }
        let type_name_ru = as_string_loose(t.get("type_name"));
        let type_disabled = t.get("disabled").and_then(|v| v.as_bool()).unwrap_or(false);
        out.push(CatalogNode {
            description_category_id: cid,
            type_id,
            parent_category_id: parent_id,
            depth,
            is_leaf: true,
            disabled: disabled || type_disabled,
            // type 节点名优先，回退 desc_cat 名（保证显示名非空）。
            name_ru: if type_name_ru.is_empty() {
                name_ru.clone()
            } else {
                type_name_ru
            },
            name_zh: name_zh.clone(),
            path_ru: String::new(),
            path_zh: String::new(),
            source: SOURCE_SELLER_API.to_string(),
        });
    }
}

/// 从 Seller API 属性响应归一化出属性列表。
pub fn parse_attributes(resp: &Value) -> Vec<CatalogAttribute> {
    crate::application::ozon_catalog::model::extract_attributes(resp)
        .iter()
        .map(CatalogAttribute::from_seller_api)
        .filter(|a| a.id > 0)
        .collect()
}

#[cfg(test)]
#[path = "tests_seller_api.rs"]
mod tests_seller_api;
