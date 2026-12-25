//! [`super::seller_api`] 的单元测试：树扁平化与属性归一化。

use super::*;
use serde_json::json;

/// 核心回归：末级 desc_cat 下的**每个** type 都要落一行。
///
/// 旧 `flatten_node` 只取 `children.first()`，实测 693 个 cid 挂多个 type_id 被丢弃。
#[test]
fn every_type_node_becomes_a_row() {
    let tree = json!({
        "result": [{
            "description_category_id": 41777519,
            "category_name": "Одежда",
            "disabled": false,
            "children": [
                { "type_name": "Комбинезон", "type_id": 504866259, "disabled": false, "children": [] },
                { "type_name": "Комбинезон", "type_id": 93103, "disabled": false, "children": [] },
                { "type_name": "Комбинезон", "type_id": 970590515, "disabled": false, "children": [] },
            ],
        }],
    });
    let nodes = flatten_tree(&tree, None);
    assert_eq!(nodes.len(), 3, "三个 type 应各落一行");
    let tids: Vec<i64> = nodes.iter().map(|n| n.type_id).collect();
    assert_eq!(tids, vec![504866259, 93103, 970590515]);
    assert!(nodes.iter().all(|n| n.description_category_id == 41777519));
    assert!(nodes.iter().all(|n| n.is_leaf));
    assert!(nodes.iter().all(|n| n.name_ru == "Комбинезон"));
}

/// 中间节点必须落库（type_id=0），否则树形浏览无法展开。
///
/// Seller API 的层级是「desc_cat → desc_cat → … → 末级 desc_cat → type 节点」：
/// 末级 desc_cat 的 children 是 type 节点（无 cid），type 行直接继承该 desc_cat 的 cid，
/// **不再额外产出中间行**。真正的中间节点是「children 里还有 desc_cat」的那些。
#[test]
fn intermediate_nodes_are_kept() {
    let tree = json!({
        "result": [{
            "description_category_id": 15621031,
            "category_name": "Одежда",
            "disabled": false,
            "children": [{
                "description_category_id": 75971892,
                "category_name": "Спортивная одежда",
                "disabled": false,
                "children": [{
                    "description_category_id": 75971893,
                    "category_name": "Велоспорт",
                    "disabled": false,
                    "children": [
                        { "type_name": "Одежда для велоспорта", "type_id": 971010854, "disabled": false, "children": [] },
                    ],
                }],
            }],
        }],
    });
    let nodes = flatten_tree(&tree, None);

    let root = nodes
        .iter()
        .find(|n| n.description_category_id == 15621031)
        .expect("顶层节点缺失");
    assert_eq!(root.type_id, 0);
    assert!(!root.is_leaf);
    assert_eq!(root.parent_category_id, 0);
    assert_eq!(root.depth, 0);

    let mid = nodes
        .iter()
        .find(|n| n.description_category_id == 75971892)
        .expect("中间节点缺失");
    assert_eq!(mid.type_id, 0, "children 含 desc_cat 的节点应为中间节点");
    assert!(!mid.is_leaf);
    assert_eq!(mid.parent_category_id, 15621031);
    assert_eq!(mid.depth, 1);

    // 末级 desc_cat：不单独落中间行，type 节点继承其 cid。
    let leaf = nodes
        .iter()
        .find(|n| n.type_id == 971010854)
        .expect("叶子缺失");
    assert_eq!(
        leaf.description_category_id, 75971893,
        "type 行应继承末级 desc_cat 的 cid"
    );
    assert!(leaf.is_leaf);
    assert_eq!(leaf.parent_category_id, 75971892);
    assert_eq!(leaf.depth, 2);
    assert_eq!(leaf.name_ru, "Одежда для велоспорта");
    assert!(
        !nodes
            .iter()
            .any(|n| n.description_category_id == 75971893 && n.type_id == 0),
        "末级 desc_cat 不应额外产出 type_id=0 的中间行"
    );
}

/// 双语合并：ZH_HANS 树的中文名按 cid 合并到俄文树节点上。
///
/// type 节点在 zh 树里同样没有 cid，其行沿用所属 desc_cat 的中文名。
#[test]
fn zh_names_merged_by_cid() {
    let ru = json!({
        "result": [{
            "description_category_id": 15621031,
            "category_name": "Одежда",
            "children": [{
                "description_category_id": 75971893,
                "category_name": "Велоспорт",
                "children": [
                    { "type_name": "Одежда для велоспорта", "type_id": 971010854, "children": [] },
                ],
            }],
        }],
    });
    let zh = json!({
        "result": [{
            "description_category_id": 15621031,
            "category_name": "服装",
            "children": [{
                "description_category_id": 75971893,
                "category_name": "骑行运动",
                "children": [
                    { "type_name": "骑行服", "type_id": 971010854, "children": [] },
                ],
            }],
        }],
    });
    let nodes = flatten_tree(&ru, Some(&zh));

    let root = nodes
        .iter()
        .find(|n| n.description_category_id == 15621031)
        .unwrap();
    assert_eq!(root.name_zh, "服装");

    // type 行的中文名取所属 desc_cat 的（type 节点无 cid，无法独立合并）。
    let leaf = nodes.iter().find(|n| n.type_id == 971010854).unwrap();
    assert_eq!(leaf.name_zh, "骑行运动");
    assert_eq!(leaf.name_ru, "Одежда для велоспорта");
}

/// zh 树缺失某 cid 时中文名留空，不得用俄文名冒充。
#[test]
fn missing_zh_name_stays_empty() {
    let ru = json!({
        "result": [{ "description_category_id": 1, "category_name": "A", "children": [] }],
    });
    let zh = json!({ "result": [] });
    let nodes = flatten_tree(&ru, Some(&zh));
    assert_eq!(nodes.len(), 1);
    assert_eq!(nodes[0].name_zh, "", "缺失中文名应留空，不得回填俄文");
    assert_eq!(nodes[0].name_ru, "A");
}

/// type_name 缺失时回退 desc_cat 名，避免显示名空白。
#[test]
fn type_name_falls_back_to_category_name() {
    let tree = json!({
        "result": [{
            "description_category_id": 1,
            "category_name": "Обувь",
            "children": [{ "type_id": 100, "children": [] }],
        }],
    });
    let nodes = flatten_tree(&tree, None);
    assert_eq!(nodes.len(), 1);
    assert_eq!(nodes[0].name_ru, "Обувь");
    assert_eq!(nodes[0].type_id, 100);
}

/// disabled 标记：type 节点与 desc_cat 任一为 true 都视为禁用。
#[test]
fn disabled_propagates_from_both_levels() {
    let tree = json!({
        "result": [{
            "description_category_id": 1,
            "category_name": "A",
            "disabled": true,
            "children": [{ "type_id": 100, "disabled": false, "children": [] }],
        }],
    });
    let nodes = flatten_tree(&tree, None);
    assert!(nodes[0].disabled, "父级 disabled 应传递到叶子");
}

/// type_id 缺失/为 0 的 type 节点跳过（无法作为主键）。
#[test]
fn type_nodes_without_type_id_skipped() {
    let tree = json!({
        "result": [{
            "description_category_id": 1,
            "category_name": "A",
            "children": [
                { "type_name": "bad", "children": [] },
                { "type_name": "good", "type_id": 100, "children": [] },
            ],
        }],
    });
    let nodes = flatten_tree(&tree, None);
    assert_eq!(nodes.len(), 1);
    assert_eq!(nodes[0].type_id, 100);
}

/// 既无子类目也无 type 的 desc_cat 仍落一行中间节点，避免树断头。
#[test]
fn empty_category_still_produces_node() {
    let tree = json!({
        "result": [{ "description_category_id": 1, "category_name": "A", "children": [] }],
    });
    let nodes = flatten_tree(&tree, None);
    assert_eq!(nodes.len(), 1);
    assert_eq!(nodes[0].type_id, 0);
    assert!(!nodes[0].is_leaf);
}

/// 混合 children：同时含子类目与 type 节点时，只按子类目递归。
#[test]
fn mixed_children_prefers_desc_children() {
    let tree = json!({
        "result": [{
            "description_category_id": 1,
            "category_name": "A",
            "children": [
                { "description_category_id": 2, "category_name": "B", "children": [] },
                { "type_name": "T", "type_id": 100, "children": [] },
            ],
        }],
    });
    let nodes = flatten_tree(&tree, None);
    // 父节点按中间节点落，子类目递归；type 节点被忽略（该 desc_cat 非末级）。
    assert!(nodes
        .iter()
        .any(|n| n.description_category_id == 1 && n.type_id == 0));
    assert!(nodes.iter().any(|n| n.description_category_id == 2));
    assert!(!nodes.iter().any(|n| n.type_id == 100));
}

#[test]
fn parse_attributes_normalizes_seller_api_shape() {
    let resp = json!({
        "result": {
            "attributes": [
                { "id": 85, "name": "Бренд", "key": "Brand", "is_required": true, "is_important": true, "complex_id": 0 },
                { "id": 0, "name": "invalid" },
            ],
        },
    });
    let attrs = parse_attributes(&resp);
    assert_eq!(attrs.len(), 1, "id<=0 的属性应被过滤");
    assert_eq!(attrs[0].id, 85);
    assert_eq!(attrs[0].key, "Brand");
    assert!(attrs[0].is_required);
    assert!(attrs[0].is_important, "Seller API 独有字段应保留");
}

#[test]
fn empty_tree_yields_no_nodes() {
    assert!(flatten_tree(&json!({}), None).is_empty());
    assert!(flatten_tree(&json!({ "result": [] }), None).is_empty());
}
