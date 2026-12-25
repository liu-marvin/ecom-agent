//! [`super::seller_cookie`] 的单元测试。

use super::*;
use serde_json::json;

/// 核心回归：中间节点必须落库。
///
/// 旧 `parse_seller_tree` 只输出 `nodes` 为空的叶子，中间节点全丢，
/// 导致编辑页树形浏览无从展开。
#[test]
fn intermediate_nodes_are_kept() {
    let tree = json!({
        "result": {
            "root1": {
                "descriptionCategoryId": 15621031,
                "descriptionCategoryName": "Одежда",
                "descriptionTypeId": "0",
                "nodes": {
                    "mid1": {
                        "descriptionCategoryId": 75971892,
                        "descriptionCategoryName": "Спортивная одежда",
                        "descriptionTypeId": "0",
                        "nodes": {
                            "leaf1": {
                                "descriptionCategoryId": 75971893,
                                "descriptionCategoryName": "Одежда для велоспорта",
                                "descriptionTypeId": "971010854",
                                "nodes": {},
                            },
                        },
                    },
                },
            },
        },
    });
    let nodes = flatten_tree(&tree, None);
    assert_eq!(nodes.len(), 3, "根/中间/叶子都必须落库");

    let root = nodes
        .iter()
        .find(|n| n.description_category_id == 15621031)
        .unwrap();
    assert_eq!(root.type_id, 0);
    assert!(!root.is_leaf);
    assert_eq!(root.depth, 0);
    assert_eq!(root.parent_category_id, 0);

    let mid = nodes
        .iter()
        .find(|n| n.description_category_id == 75971892)
        .unwrap();
    assert_eq!(mid.type_id, 0);
    assert_eq!(mid.parent_category_id, 15621031);
    assert_eq!(mid.depth, 1);

    let leaf = nodes
        .iter()
        .find(|n| n.description_category_id == 75971893)
        .unwrap();
    assert_eq!(leaf.type_id, 971010854);
    assert!(leaf.is_leaf);
    assert_eq!(leaf.parent_category_id, 75971892);
    assert_eq!(leaf.depth, 2);
}

/// 路径累积：叶子 path_ru 应含全部祖先名。
#[test]
fn path_ru_accumulates_ancestors() {
    let tree = json!({
        "result": {
            "r": {
                "descriptionCategoryId": 1,
                "descriptionCategoryName": "Одежда",
                "nodes": {
                    "m": {
                        "descriptionCategoryId": 2,
                        "descriptionCategoryName": "Спортивная одежда",
                        "nodes": {
                            "l": {
                                "descriptionCategoryId": 3,
                                "descriptionCategoryName": "Одежда для велоспорта",
                                "descriptionTypeId": 971010854,
                                "nodes": {},
                            },
                        },
                    },
                },
            },
        },
    });
    let nodes = flatten_tree(&tree, None);
    let leaf = nodes
        .iter()
        .find(|n| n.description_category_id == 3)
        .unwrap();
    assert_eq!(
        leaf.path_ru,
        "Одежда > Спортивная одежда > Одежда для велоспорта"
    );
    // 旧表 path_ru 是搜索依据，必须非空。
    assert!(!leaf.path_ru.is_empty());
}

/// Cookie 源数值字段是字符串，必须正确解析。
#[test]
fn string_numeric_fields_parsed() {
    let tree = json!({
        "result": {
            "r": {
                "descriptionCategoryId": "75971893",
                "descriptionCategoryName": "A",
                "descriptionTypeId": "971010854",
                "nodes": {},
            },
        },
    });
    let nodes = flatten_tree(&tree, None);
    assert_eq!(nodes.len(), 1);
    assert_eq!(nodes[0].description_category_id, 75971893);
    assert_eq!(nodes[0].type_id, 971010854);
    assert!(nodes[0].is_leaf);
}

/// 无 type_id 的叶子落库但不可选（避免树断头）。
#[test]
fn leaf_without_type_id_is_not_selectable() {
    let tree = json!({
        "result": {
            "r": {
                "descriptionCategoryId": 1,
                "descriptionCategoryName": "A",
                "descriptionTypeId": "0",
                "nodes": {},
            },
        },
    });
    let nodes = flatten_tree(&tree, None);
    assert_eq!(nodes.len(), 1);
    assert_eq!(nodes[0].type_id, 0);
    assert!(!nodes[0].is_leaf);
    assert!(!nodes[0].is_selectable());
}

/// 中文名按 cid 合并；zh 树缺失时留空。
#[test]
fn zh_names_merged_when_provided() {
    let ru = json!({
        "result": {
            "r": {
                "descriptionCategoryId": 1,
                "descriptionCategoryName": "Одежда",
                "descriptionTypeId": 100,
                "nodes": {},
            },
        },
    });
    let zh = json!({
        "result": {
            "r": {
                "descriptionCategoryId": 1,
                "descriptionCategoryName": "服装",
                "nodes": {},
            },
        },
    });

    let with_zh = flatten_tree(&ru, Some(&zh));
    assert_eq!(with_zh[0].name_zh, "服装");

    let without = flatten_tree(&ru, None);
    assert_eq!(without[0].name_zh, "", "未提供 zh 树时中文名应留空");
    // 显示名回退俄文，编辑页不会空白。
    assert_eq!(without[0].display_name("zh"), "Одежда");
}

/// cid 为 0 / 缺失的节点跳过（无法作为主键）。
#[test]
fn nodes_without_cid_skipped() {
    let tree = json!({
        "result": {
            "bad": { "descriptionCategoryName": "no id", "nodes": {} },
            "good": {
                "descriptionCategoryId": 1,
                "descriptionCategoryName": "A",
                "descriptionTypeId": 100,
                "nodes": {},
            },
        },
    });
    let nodes = flatten_tree(&tree, None);
    assert_eq!(nodes.len(), 1);
    assert_eq!(nodes[0].description_category_id, 1);
}

/// 同一 cid 挂多个 type_id（不同节点）时各落一行。
#[test]
fn multiple_type_ids_for_same_cid() {
    let tree = json!({
        "result": {
            "a": {
                "descriptionCategoryId": 41777519,
                "descriptionCategoryName": "Комбинезон",
                "descriptionTypeId": "504866259",
                "nodes": {},
            },
            "b": {
                "descriptionCategoryId": 41777519,
                "descriptionCategoryName": "Комбинезон",
                "descriptionTypeId": "93103",
                "nodes": {},
            },
        },
    });
    let nodes = flatten_tree(&tree, None);
    assert_eq!(nodes.len(), 2);
    let mut tids: Vec<i64> = nodes.iter().map(|n| n.type_id).collect();
    tids.sort_unstable();
    assert_eq!(tids, vec![93103, 504866259]);
}

#[test]
fn collect_cids_dedups_and_sorts() {
    let nodes = vec![
        CatalogNode {
            description_category_id: 3,
            type_id: 300,
            is_leaf: true,
            ..Default::default()
        },
        CatalogNode {
            description_category_id: 1,
            type_id: 100,
            is_leaf: true,
            ..Default::default()
        },
        CatalogNode {
            description_category_id: 3,
            type_id: 301,
            is_leaf: true,
            ..Default::default()
        },
        CatalogNode {
            description_category_id: 2,
            type_id: 0, // 中间节点不参与
            ..Default::default()
        },
    ];
    assert_eq!(
        collect_cids(&nodes),
        vec![1, 3],
        "应去重、升序、排除中间节点"
    );
}

#[test]
fn parse_attributes_normalizes_cookie_shape() {
    let resp = json!({
        "result": [{
            "attributes": [
                { "id": "8292", "name": "Объединить", "key": "ModelName", "sort_order": "40" },
                { "id": "0", "name": "invalid" },
            ],
        }],
    });
    let attrs = parse_attributes(&resp);
    assert_eq!(attrs.len(), 1);
    assert_eq!(attrs[0].id, 8292, "字符串 id 必须解析");
    assert_eq!(attrs[0].sort_order, 40);
    assert!(!attrs[0].is_important, "Cookie 源无 is_important");
}

#[test]
fn empty_tree_yields_no_nodes() {
    assert!(flatten_tree(&json!({}), None).is_empty());
    assert!(flatten_tree(&json!({ "result": {} }), None).is_empty());
    assert!(flatten_tree(&json!({ "result": [] }), None).is_empty());
}
