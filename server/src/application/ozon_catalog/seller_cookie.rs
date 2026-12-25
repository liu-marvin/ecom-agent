//! Cookie（EgoLite 登录态）数据源适配器：`seller-tree` + `get-item-attribute-model`。
//!
//! # 树结构
//!
//! ```text
//! { result: { "<node_id>": {
//!     descriptionCategoryId, descriptionCategoryName, descriptionTypeId,
//!     nodes: { "<child_id>": { ... } }   // 空对象 = 叶子
//! } } }
//! ```
//!
//! 与 Seller API 的关键差异：
//! - 节点用 `nodes` **对象**（非数组）表达层级，键是节点 id
//! - 叶子节点**同时带** `descriptionCategoryId` 与 `descriptionTypeId`，
//!   而 Seller API 的 type 节点没有 cid
//! - 字段名是 camelCase
//!
//! # 与旧实现的差异
//!
//! 旧 `parse_seller_tree`（`ozon_attribute_sync_service.rs:81-127`）只输出 `nodes` 为空的
//! **叶子**，中间节点全丢 → 树形浏览无从展开。本适配器产出**含中间节点**的完整树。
//!
//! # 语言
//!
//! 探针 `fetch_seller_tree.js` 硬编码 `x-o3-language: "ru"`。能否用 `zh` 拿中文名
//! **未经实测**，因此本适配器把中文名作为可选输入：传入 `zh_tree` 时按 cid 合并，
//! 不传则 `name_zh` 留空（由 [`CatalogNode::display_name`] 回退俄文名）。

use std::collections::HashMap;

use serde_json::Value;

use crate::application::ozon_catalog::model::{
    as_i64_loose, as_string_loose, CatalogAttribute, CatalogNode, SOURCE_SELLER_COOKIE,
};

/// 递归遍历 seller-tree，产出**含中间节点**的归一化节点列表。
///
/// `zh_tree` 可选：提供时按 cid 合并中文名。
pub fn flatten_tree(ru_tree: &Value, zh_tree: Option<&Value>) -> Vec<CatalogNode> {
    let zh_names = zh_tree.map(build_zh_name_map).unwrap_or_default();
    let mut out = Vec::new();
    let Some(result) = ru_tree.get("result").and_then(|v| v.as_object()) else {
        return out;
    };
    // 顶层按节点 id 排序，保证多次同步顺序稳定。
    let mut roots: Vec<(&String, &Value)> = result.iter().collect();
    roots.sort_by(|a, b| a.0.cmp(b.0));
    for (_, node) in roots {
        walk(node, 0, 0, &[], &zh_names, &mut out);
    }
    out
}

/// 建立 cid → 中文名映射。
fn build_zh_name_map(tree: &Value) -> HashMap<i64, String> {
    let mut map = HashMap::new();
    let Some(result) = tree.get("result").and_then(|v| v.as_object()) else {
        return map;
    };
    for node in result.values() {
        collect_zh(node, &mut map);
    }
    map
}

fn collect_zh(node: &Value, map: &mut HashMap<i64, String>) {
    let cid = as_i64_loose(node.get("descriptionCategoryId")).unwrap_or(0);
    if cid != 0 {
        let name = as_string_loose(node.get("descriptionCategoryName"));
        if !name.is_empty() {
            map.insert(cid, name);
        }
    }
    if let Some(children) = node.get("nodes").and_then(|v| v.as_object()) {
        for child in children.values() {
            collect_zh(child, map);
        }
    }
}

/// 递归处理单个节点。`path_ru` 累积祖先名，用于搜索与面包屑展示。
fn walk(
    node: &Value,
    parent_id: i64,
    depth: i32,
    ancestors: &[String],
    zh_names: &HashMap<i64, String>,
    out: &mut Vec<CatalogNode>,
) {
    let cid = as_i64_loose(node.get("descriptionCategoryId")).unwrap_or(0);
    if cid == 0 {
        return;
    }
    let name_ru = as_string_loose(node.get("descriptionCategoryName"));
    let name_zh = zh_names.get(&cid).cloned().unwrap_or_default();
    let disabled = node
        .get("disabled")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let children = node.get("nodes").and_then(|v| v.as_object());
    let has_children = children.map(|m| !m.is_empty()).unwrap_or(false);

    let mut path_ru: Vec<String> = ancestors.to_vec();
    if !name_ru.is_empty() {
        path_ru.push(name_ru.clone());
    }
    let path_ru_str = path_ru.join(" > ");

    if has_children {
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
            path_ru: path_ru_str,
            path_zh: String::new(),
            source: SOURCE_SELLER_COOKIE.to_string(),
        });
        let Some(kids) = children else { return };
        let mut sorted: Vec<(&String, &Value)> = kids.iter().collect();
        sorted.sort_by(|a, b| a.0.cmp(b.0));
        for (_, child) in sorted {
            walk(child, cid, depth + 1, &path_ru, zh_names, out);
        }
        return;
    }

    // 叶子：同时带 cid 与 tid。
    let type_id = as_i64_loose(node.get("descriptionTypeId")).unwrap_or(0);
    out.push(CatalogNode {
        description_category_id: cid,
        type_id,
        parent_category_id: parent_id,
        depth,
        // 有 type_id 才能挂商品；无 type_id 的叶子仍落库（避免树断头）但不可选。
        is_leaf: type_id > 0,
        disabled,
        name_ru,
        name_zh,
        path_ru: path_ru_str,
        path_zh: String::new(),
        source: SOURCE_SELLER_COOKIE.to_string(),
    });
}

/// 从 `get-item-attribute-model` 响应归一化出属性列表。
pub fn parse_attributes(resp: &Value) -> Vec<CatalogAttribute> {
    crate::application::ozon_catalog::model::extract_attributes(resp)
        .iter()
        .map(CatalogAttribute::from_seller_cookie)
        .filter(|a| a.id > 0)
        .collect()
}

/// 提取需要抓属性的 cid 列表（去重、升序）。
///
/// Cookie 源属性接口只接受 `description_category_id`（无 type_id），
/// 因此按 cid 去重；属性落库时写到该 cid 的每个 type_id 行。
pub fn collect_cids(nodes: &[CatalogNode]) -> Vec<i64> {
    let mut cids: Vec<i64> = nodes
        .iter()
        .filter(|n| n.is_selectable())
        .map(|n| n.description_category_id)
        .collect();
    cids.sort_unstable();
    cids.dedup();
    cids
}

#[cfg(test)]
#[path = "tests_seller_cookie.rs"]
mod tests_seller_cookie;
