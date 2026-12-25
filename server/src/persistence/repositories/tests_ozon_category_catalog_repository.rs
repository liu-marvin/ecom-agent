//! [`super`] 的单元测试：重点覆盖「树字段与属性字段分列 upsert 互不覆盖」。

use super::*;
use crate::application::ozon_catalog::model::{SOURCE_SELLER_API, SOURCE_SELLER_COOKIE};

fn node(cid: i64, tid: i64, parent: i64, leaf: bool, ru: &str) -> CatalogNode {
    CatalogNode {
        description_category_id: cid,
        type_id: tid,
        parent_category_id: parent,
        depth: if parent == 0 { 0 } else { 1 },
        is_leaf: leaf,
        disabled: false,
        name_ru: ru.to_string(),
        name_zh: String::new(),
        path_ru: ru.to_string(),
        path_zh: String::new(),
        source: SOURCE_SELLER_API.to_string(),
    }
}

/// 核心回归：属性抓取**不得**清空类目名/路径/父子关系。
///
/// 旧 `ozon_categories` 的 upsert 全字段覆盖，属性抓取阶段传空串，
/// 实测把 3158 行的类目名清掉了 3138 行。
#[test]
fn attribute_upsert_does_not_wipe_tree_fields() {
    let repo = OzonCategoryCatalogRepository::in_memory();
    repo.upsert_tree_fields(&[node(
        75971892,
        971010854,
        15621031,
        true,
        "Одежда для велоспорта",
    )])
    .unwrap();

    // 模拟属性抓取：只带属性字段。
    repo.upsert_attribute_fields(&[(
        75971892,
        971010854,
        r#"[{"id":85,"name":"Бренд"}]"#.to_string(),
        1,
    )])
    .unwrap();

    let row = repo.find(75971892, 971010854).unwrap().unwrap();
    assert_eq!(
        row.name_ru, "Одежда для велоспорта",
        "类目名被属性抓取清空了"
    );
    assert_eq!(row.path_ru, "Одежда для велоспорта");
    assert_eq!(row.parent_category_id, 15621031);
    assert!(row.is_leaf);
    assert_eq!(row.attribute_count, 1);
}

/// 反向回归：类目树同步**不得**抹掉已抓到的属性。
#[test]
fn tree_upsert_does_not_wipe_attributes() {
    let repo = OzonCategoryCatalogRepository::in_memory();
    repo.upsert_tree_fields(&[node(1, 100, 0, true, "A")])
        .unwrap();
    repo.upsert_attribute_fields(&[(1, 100, r#"[{"id":85}]"#.to_string(), 1)])
        .unwrap();

    // 第二次树同步（改名）。
    repo.upsert_tree_fields(&[node(1, 100, 0, true, "A2")])
        .unwrap();

    let row = repo.find(1, 100).unwrap().unwrap();
    assert_eq!(row.name_ru, "A2", "树同步应更新类目名");
    assert_eq!(row.attribute_count, 1, "属性被树同步抹掉了");
    assert_eq!(row.attributes_json, r#"[{"id":85}]"#);
}

/// 空属性不得覆盖已有属性（抓取失败/无权限时返回空数组）。
#[test]
fn empty_attributes_do_not_overwrite_existing() {
    let repo = OzonCategoryCatalogRepository::in_memory();
    repo.upsert_tree_fields(&[node(1, 100, 0, true, "A")])
        .unwrap();
    repo.upsert_attribute_fields(&[(1, 100, r#"[{"id":85}]"#.to_string(), 1)])
        .unwrap();

    let written = repo
        .upsert_attribute_fields(&[(1, 100, "[]".to_string(), 0)])
        .unwrap();
    assert_eq!(written, 0, "空属性不应写入");

    let row = repo.find(1, 100).unwrap().unwrap();
    assert_eq!(row.attribute_count, 1);
    assert_eq!(row.attributes_json, r#"[{"id":85}]"#);
}

/// 树同步时名称为空不得覆盖已有名称（某源只提供单语时）。
#[test]
fn empty_name_does_not_overwrite_existing() {
    let repo = OzonCategoryCatalogRepository::in_memory();
    repo.upsert_tree_fields(&[node(1, 100, 0, true, "Одежда")])
        .unwrap();

    let mut partial = node(1, 100, 0, true, "");
    partial.source = SOURCE_SELLER_COOKIE.to_string();
    repo.upsert_tree_fields(&[partial]).unwrap();

    let row = repo.find(1, 100).unwrap().unwrap();
    assert_eq!(row.name_ru, "Одежда", "空名覆盖了已有俄文名");
    assert_eq!(row.source, SOURCE_SELLER_COOKIE, "source 应更新");
}

/// 复合主键：同一 cid 的不同 type_id 是不同行。
#[test]
fn composite_key_allows_multiple_type_ids_per_cid() {
    let repo = OzonCategoryCatalogRepository::in_memory();
    // 实测 693 个 cid 挂多个 type_id。
    repo.upsert_tree_fields(&[
        node(41777519, 504866259, 100, true, "Комбинезон"),
        node(41777519, 93103, 100, true, "Комбинезон"),
        node(41777519, 970590515, 100, true, "Комбинезон"),
    ])
    .unwrap();

    let rows = repo.find_by_cid(41777519).unwrap();
    assert_eq!(rows.len(), 3);
    let tids = repo.type_ids_of(41777519).unwrap();
    assert_eq!(tids, vec![93103, 504866259, 970590515], "type_id 应升序");

    // 精确查复合键。
    assert!(repo.find(41777519, 93103).unwrap().is_some());
    assert!(repo.find(41777519, 999).unwrap().is_none());
}

/// 中间节点 type_id=0 不可挂商品，但必须能被树形浏览读到。
#[test]
fn intermediate_nodes_stored_with_zero_type_id() {
    let repo = OzonCategoryCatalogRepository::in_memory();
    repo.upsert_tree_fields(&[
        node(15621031, 0, 0, false, "Одежда"),
        node(75971892, 971010854, 15621031, true, "Одежда для велоспорта"),
    ])
    .unwrap();

    let top = repo.get_children(0).unwrap();
    assert_eq!(top.len(), 1);
    assert_eq!(top[0].description_category_id, 15621031);
    assert_eq!(top[0].type_id, 0);
    assert!(!top[0].is_leaf);

    let kids = repo.get_children(15621031).unwrap();
    assert_eq!(kids.len(), 1);
    assert_eq!(kids[0].type_id, 971010854);
    assert_eq!(repo.count_children(15621031).unwrap(), 1);
}

#[test]
fn search_matches_names_and_paths_leaf_first() {
    let repo = OzonCategoryCatalogRepository::in_memory();
    let mut zh = node(1, 100, 0, true, "Одежда");
    zh.name_zh = "服装".into();
    zh.path_zh = "服装 > 运动服装".into();
    repo.upsert_tree_fields(&[
        zh,
        node(2, 0, 0, false, "Одежда"),
        node(3, 300, 0, true, "Обувь"),
    ])
    .unwrap();

    // 俄文命中。
    let hits = repo.search("Одежда", 10).unwrap();
    assert_eq!(hits.len(), 2);
    assert_eq!(hits[0].description_category_id, 1, "叶子应排前面");

    // 中文命中。
    let zh_hits = repo.search("服装", 10).unwrap();
    assert_eq!(zh_hits.len(), 1);
    assert_eq!(zh_hits[0].description_category_id, 1);

    // 路径命中。
    assert_eq!(repo.search("运动服装", 10).unwrap().len(), 1);

    // 空查询返回空。
    assert!(repo.search("  ", 10).unwrap().is_empty());
}

#[test]
fn all_leaves_filters_by_source() {
    let repo = OzonCategoryCatalogRepository::in_memory();
    let mut cookie = node(2, 200, 0, true, "B");
    cookie.source = SOURCE_SELLER_COOKIE.to_string();
    repo.upsert_tree_fields(&[
        node(1, 100, 0, true, "A"),
        cookie,
        node(3, 0, 0, false, "C"), // 中间节点
    ])
    .unwrap();

    assert_eq!(repo.all_leaves(None).unwrap().len(), 2, "中间节点不应出现");
    assert_eq!(repo.all_leaves(Some(SOURCE_SELLER_API)).unwrap().len(), 1);
    assert_eq!(
        repo.all_leaves(Some(SOURCE_SELLER_COOKIE)).unwrap().len(),
        1
    );
}

#[test]
fn find_by_type_id_returns_all_matching_rows() {
    let repo = OzonCategoryCatalogRepository::in_memory();
    repo.upsert_tree_fields(&[
        node(1, 100, 0, true, "A"),
        node(2, 100, 0, true, "B"),
        node(3, 300, 0, true, "C"),
    ])
    .unwrap();

    let hits = repo.find_by_type_id(100).unwrap();
    assert_eq!(hits.len(), 2, "type_id 在新表不是主键，可能对应多个 cid");
}

#[test]
fn stats_reports_totals() {
    let repo = OzonCategoryCatalogRepository::in_memory();
    repo.upsert_tree_fields(&[node(1, 100, 0, true, "A"), node(2, 0, 0, false, "B")])
        .unwrap();
    repo.upsert_attribute_fields(&[(1, 100, r#"[{"id":1},{"id":2}]"#.to_string(), 2)])
        .unwrap();

    let (rows, leaves, covered, attrs) = repo.stats().unwrap();
    assert_eq!(rows, 2);
    assert_eq!(leaves, 1);
    assert_eq!(covered, 1);
    assert_eq!(attrs, 2);

    let by_source = repo.stats_by_source().unwrap();
    assert_eq!(by_source.len(), 1);
    assert_eq!(by_source[0], (SOURCE_SELLER_API.to_string(), 2));
}

#[test]
fn state_patch_keeps_unspecified_fields() {
    let repo = OzonCategoryCatalogRepository::in_memory();
    repo.state_update(&json!({
        "status": "running", "source": SOURCE_SELLER_COOKIE, "phase": "tree", "total": 100,
    }))
    .unwrap();

    let s = repo.state_get().unwrap();
    assert_eq!(s["status"], "running");
    assert_eq!(s["source"], SOURCE_SELLER_COOKIE);
    assert_eq!(s["total"], 100);

    // 只改 phase，其余保持。
    repo.state_update(&json!({ "phase": "attrs", "processed": 20 }))
        .unwrap();
    let s2 = repo.state_get().unwrap();
    assert_eq!(s2["phase"], "attrs");
    assert_eq!(s2["processed"], 20);
    assert_eq!(s2["status"], "running", "未传字段被清空了");
    assert_eq!(s2["source"], SOURCE_SELLER_COOKIE);
    assert_eq!(s2["total"], 100);
}

#[test]
fn to_api_value_exposes_display_name_and_children() {
    let repo = OzonCategoryCatalogRepository::in_memory();
    let mut n = node(1, 100, 0, true, "Одежда");
    n.name_zh = "服装".into();
    repo.upsert_tree_fields(&[n]).unwrap();
    let row = repo.find(1, 100).unwrap().unwrap();

    let zh = row.to_api_value("zh", 3);
    assert_eq!(zh["display_name"], "服装");
    assert_eq!(zh["has_children"], true);
    assert_eq!(zh["children_count"], 3);
    assert_eq!(zh["category_name"], "Одежда");

    let ru = row.to_api_value("ru", 0);
    assert_eq!(ru["display_name"], "Одежда");
    assert_eq!(ru["has_children"], false);
}
