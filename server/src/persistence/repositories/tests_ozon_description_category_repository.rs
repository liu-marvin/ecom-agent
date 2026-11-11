//! `ozon_description_category_repository.rs` 中 `mod tests` 的测试代码。
//!
//! 从生产文件抽出，避免实现与测试混排；模块内 `use super::*;` 指向原生产模块，
//! 语义与抽出前一致。

use super::*;

/// 构造内存数据库 + 建表 + 返回 repo。
fn make_repo() -> OzonDescriptionCategoryRepository {
    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch(CREATE_TABLE_SQL).unwrap();
    OzonDescriptionCategoryRepository::new(Arc::new(Mutex::new(conn)))
}

/// upsert_batch + find_by_id 基本读写。
#[test]
fn test_upsert_and_find_by_id() {
    let repo = make_repo();
    let rows = vec![
        OzonDescriptionCategoryRow {
            id: 100,
            type_id: 0,
            parent_id: 0,
            name_zh: String::new(),
            name_ru: "Дом".to_string(),
            path_zh: String::new(),
            path_ru: String::new(),
            is_leaf: 0,
        },
        OzonDescriptionCategoryRow {
            id: 101,
            type_id: 0,
            parent_id: 100,
            name_zh: String::new(),
            name_ru: "Кухня".to_string(),
            path_zh: String::new(),
            path_ru: String::new(),
            is_leaf: 0,
        },
    ];
    let count = repo.upsert_batch(&rows).unwrap();
    assert_eq!(count, 2);

    let row = repo.find_by_id(101).unwrap().unwrap();
    assert_eq!(row["id"].as_i64(), Some(101));
    assert_eq!(row["parent_id"].as_i64(), Some(100));
    assert_eq!(row["name_ru"].as_str(), Some("Кухня"));
    assert_eq!(row["is_leaf"].as_i64(), Some(0));
}

/// upsert_batch 幂等性（INSERT OR REPLACE 覆盖旧值）。
#[test]
fn test_upsert_idempotent() {
    let repo = make_repo();
    let row = OzonDescriptionCategoryRow {
        id: 200,
        type_id: 0,
        parent_id: 0,
        name_zh: String::new(),
        name_ru: "Старое".to_string(),
        path_zh: String::new(),
        path_ru: String::new(),
        is_leaf: 0,
    };
    repo.upsert_batch(&[row.clone()]).unwrap();

    // 覆盖写入新名。
    let row2 = OzonDescriptionCategoryRow {
        id: 200,
        type_id: 0,
        parent_id: 0,
        name_zh: String::new(),
        name_ru: "Новое".to_string(),
        path_zh: String::new(),
        path_ru: String::new(),
        is_leaf: 1,
    };
    repo.upsert_batch(&[row2]).unwrap();

    let row = repo.find_by_id(200).unwrap().unwrap();
    assert_eq!(row["name_ru"].as_str(), Some("Новое"));
    assert_eq!(row["is_leaf"].as_i64(), Some(1));
}

/// reverse_lookup 拼接路径：三层树 Дом/Кухня/Термос。
#[test]
fn test_reverse_lookup_path() {
    let repo = make_repo();
    let rows = vec![
        OzonDescriptionCategoryRow {
            id: 1,
            type_id: 0,
            parent_id: 0,
            name_zh: "家居".to_string(),
            name_ru: "Дом".to_string(),
            path_zh: String::new(),
            path_ru: String::new(),
            is_leaf: 0,
        },
        OzonDescriptionCategoryRow {
            id: 2,
            type_id: 0,
            parent_id: 1,
            name_zh: "厨房".to_string(),
            name_ru: "Кухня".to_string(),
            path_zh: String::new(),
            path_ru: String::new(),
            is_leaf: 0,
        },
        OzonDescriptionCategoryRow {
            id: 3,
            type_id: 94024,
            parent_id: 2,
            name_zh: "保温杯".to_string(),
            name_ru: "Термос".to_string(),
            path_zh: String::new(),
            path_ru: String::new(),
            is_leaf: 1,
        },
    ];
    repo.upsert_batch(&rows).unwrap();

    let result = repo.reverse_lookup(3).unwrap();
    assert_eq!(result["id"].as_i64(), Some(3));
    assert_eq!(result["type_id"].as_i64(), Some(94024));
    assert_eq!(result["is_leaf"].as_i64(), Some(1));
    assert_eq!(result["path_zh"].as_str(), Some("家居/厨房/保温杯"));
    assert_eq!(result["path_ru"].as_str(), Some("Дом/Кухня/Термос"));
}

/// reverse_lookup 根节点路径只有自己。
#[test]
fn test_reverse_lookup_root() {
    let repo = make_repo();
    let rows = vec![OzonDescriptionCategoryRow {
        id: 1,
        type_id: 0,
        parent_id: 0,
        name_zh: "家居".to_string(),
        name_ru: "Дом".to_string(),
        path_zh: String::new(),
        path_ru: String::new(),
        is_leaf: 0,
    }];
    repo.upsert_batch(&rows).unwrap();

    let result = repo.reverse_lookup(1).unwrap();
    assert_eq!(result["path_zh"].as_str(), Some("家居"));
    assert_eq!(result["path_ru"].as_str(), Some("Дом"));
}

/// reverse_lookup 不存在的 id 返回 Err。
#[test]
fn test_reverse_lookup_not_found() {
    let repo = make_repo();
    let result = repo.reverse_lookup(9999);
    assert!(result.is_err());
    assert_eq!(result.unwrap_err(), "not found");
}

/// find_by_type_id 查询。
#[test]
fn test_find_by_type_id() {
    let repo = make_repo();
    let rows = vec![OzonDescriptionCategoryRow {
        id: 500,
        type_id: 94024,
        parent_id: 0,
        name_zh: "保温杯".to_string(),
        name_ru: "Термос".to_string(),
        path_zh: String::new(),
        path_ru: String::new(),
        is_leaf: 1,
    }];
    repo.upsert_batch(&rows).unwrap();

    let row = repo.find_by_type_id(94024).unwrap().unwrap();
    assert_eq!(row["id"].as_i64(), Some(500));
    assert_eq!(row["name_zh"].as_str(), Some("保温杯"));

    assert!(repo.find_by_type_id(99999).unwrap().is_none());
}

/// search_by_keyword：中文名 / 俄文名 / 路径命中。
#[test]
fn test_search_by_keyword_matches_names() {
    let repo = make_repo();
    let rows = vec![
        OzonDescriptionCategoryRow {
            id: 1,
            type_id: 0,
            parent_id: 0,
            name_zh: "家居".to_string(),
            name_ru: "Дом".to_string(),
            path_zh: String::new(),
            path_ru: String::new(),
            is_leaf: 0,
        },
        OzonDescriptionCategoryRow {
            id: 2,
            type_id: 94024,
            parent_id: 1,
            name_zh: "保温杯".to_string(),
            name_ru: "Термос".to_string(),
            path_zh: String::new(),
            path_ru: String::new(),
            is_leaf: 1,
        },
    ];
    repo.upsert_batch(&rows).unwrap();

    // 中文名命中。
    let hits = repo.search_by_keyword("保温杯", 10).unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0]["id"].as_i64(), Some(2));

    // 俄文名命中（不区分大小写由 SQLite LIKE 决定，此处全等命中）。
    let hits_ru = repo.search_by_keyword("Термос", 10).unwrap();
    assert_eq!(hits_ru.len(), 1);
    assert_eq!(hits_ru[0]["name_ru"].as_str(), Some("Термос"));
}

/// search_by_keyword：limit 截断 + 叶子优先排序。
#[test]
fn test_search_by_keyword_leaf_priority_and_limit() {
    let repo = make_repo();
    let rows = vec![
        OzonDescriptionCategoryRow {
            id: 1,
            type_id: 0,
            parent_id: 0,
            name_zh: "杯".to_string(),
            name_ru: String::new(),
            path_zh: String::new(),
            path_ru: String::new(),
            is_leaf: 0,
        },
        OzonDescriptionCategoryRow {
            id: 2,
            type_id: 94024,
            parent_id: 1,
            name_zh: "保温杯".to_string(),
            name_ru: String::new(),
            path_zh: String::new(),
            path_ru: String::new(),
            is_leaf: 1,
        },
        OzonDescriptionCategoryRow {
            id: 3,
            type_id: 94025,
            parent_id: 1,
            name_zh: "旅行杯".to_string(),
            name_ru: String::new(),
            path_zh: String::new(),
            path_ru: String::new(),
            is_leaf: 1,
        },
    ];
    repo.upsert_batch(&rows).unwrap();

    // "杯" 命中 3 行，叶子优先：2、3 在前，1 在后。
    let hits = repo.search_by_keyword("杯", 10).unwrap();
    assert_eq!(hits.len(), 3);
    assert_eq!(hits[0]["id"].as_i64(), Some(2));
    assert_eq!(hits[1]["id"].as_i64(), Some(3));
    assert_eq!(hits[2]["id"].as_i64(), Some(1));

    // limit 截断：只取 2 行。
    let limited = repo.search_by_keyword("杯", 2).unwrap();
    assert_eq!(limited.len(), 2);

    // 空关键词返回空。
    assert!(repo.search_by_keyword("  ", 10).unwrap().is_empty());
}

/// get_children：三层树 parent 0 → child 1 → child 2。
#[test]
fn test_get_children() {
    let repo = make_repo();
    let rows = vec![
        OzonDescriptionCategoryRow {
            id: 1,
            type_id: 0,
            parent_id: 0,
            name_zh: "手机".to_string(),
            name_ru: String::new(),
            path_zh: "手机".to_string(),
            path_ru: String::new(),
            is_leaf: 0,
        },
        OzonDescriptionCategoryRow {
            id: 2,
            type_id: 0,
            parent_id: 1,
            name_zh: "手机壳".to_string(),
            name_ru: String::new(),
            path_zh: "手机/手机壳".to_string(),
            path_ru: String::new(),
            is_leaf: 1,
        },
        OzonDescriptionCategoryRow {
            id: 4,
            type_id: 0,
            parent_id: 0,
            name_zh: "电脑".to_string(),
            name_ru: String::new(),
            path_zh: "电脑".to_string(),
            path_ru: String::new(),
            is_leaf: 0,
        },
    ];
    repo.upsert_batch(&rows).unwrap();

    // 顶层（parent_id = 0）按 id 升序返回 1、4。
    let top = repo.get_children(0).unwrap();
    let ids: Vec<i64> = top.iter().map(|r| r.id).collect();
    assert_eq!(ids, vec![1, 4]);

    // 第二层 child 1 → child 2。
    let children = repo.get_children(1).unwrap();
    let ids: Vec<i64> = children.iter().map(|r| r.id).collect();
    assert_eq!(ids, vec![2]);

    // 不存在的 parent 返回空。
    let none = repo.get_children(999).unwrap();
    assert!(none.is_empty());
}

/// get_toplevel_nodes 等价于 get_children(0)。
#[test]
fn test_get_toplevel_nodes() {
    let repo = make_repo();
    let rows = vec![
        OzonDescriptionCategoryRow {
            id: 1,
            type_id: 0,
            parent_id: 0,
            name_zh: "手机".to_string(),
            name_ru: String::new(),
            path_zh: String::new(),
            path_ru: String::new(),
            is_leaf: 0,
        },
        OzonDescriptionCategoryRow {
            id: 2,
            type_id: 0,
            parent_id: 1,
            name_zh: "手机壳".to_string(),
            name_ru: String::new(),
            path_zh: String::new(),
            path_ru: String::new(),
            is_leaf: 1,
        },
        OzonDescriptionCategoryRow {
            id: 4,
            type_id: 0,
            parent_id: 0,
            name_zh: "电脑".to_string(),
            name_ru: String::new(),
            path_zh: String::new(),
            path_ru: String::new(),
            is_leaf: 0,
        },
    ];
    repo.upsert_batch(&rows).unwrap();

    let top = repo.get_toplevel_nodes().unwrap();
    let via_children = repo.get_children(0).unwrap();
    assert_eq!(top.len(), via_children.len());
    let top_ids: Vec<i64> = top.iter().map(|r| r.id).collect();
    let child_ids: Vec<i64> = via_children.iter().map(|r| r.id).collect();
    assert_eq!(top_ids, child_ids);
    assert_eq!(top_ids, vec![1, 4]);
}

/// count_children / has_children。
#[test]
fn test_count_children_and_has_children() {
    let repo = make_repo();
    let rows = vec![
        OzonDescriptionCategoryRow {
            id: 100,
            type_id: 0,
            parent_id: 0,
            name_zh: "A".to_string(),
            name_ru: String::new(),
            path_zh: String::new(),
            path_ru: String::new(),
            is_leaf: 0,
        },
        OzonDescriptionCategoryRow {
            id: 101,
            type_id: 0,
            parent_id: 0,
            name_zh: "B".to_string(),
            name_ru: String::new(),
            path_zh: String::new(),
            path_ru: String::new(),
            is_leaf: 0,
        },
        OzonDescriptionCategoryRow {
            id: 102,
            type_id: 0,
            parent_id: 0,
            name_zh: "C".to_string(),
            name_ru: String::new(),
            path_zh: String::new(),
            path_ru: String::new(),
            is_leaf: 0,
        },
    ];
    repo.upsert_batch(&rows).unwrap();

    assert_eq!(repo.count_children(0).unwrap(), 3);
    assert!(repo.has_children(0).unwrap());
    assert!(!repo.has_children(999999).unwrap());
}

/// search_tree：中文名命中、叶子优先排序、空查询、limit 截断。
#[test]
fn test_search_tree() {
    let repo = make_repo();
    let rows = vec![
        OzonDescriptionCategoryRow {
            id: 10,
            type_id: 0,
            parent_id: 0,
            name_zh: "手机".to_string(),
            name_ru: String::new(),
            path_zh: String::new(),
            path_ru: String::new(),
            is_leaf: 0,
        },
        OzonDescriptionCategoryRow {
            id: 11,
            type_id: 12345,
            parent_id: 10,
            name_zh: "手机壳".to_string(),
            name_ru: String::new(),
            path_zh: "手机/手机壳".to_string(),
            path_ru: String::new(),
            is_leaf: 1,
        },
        OzonDescriptionCategoryRow {
            id: 12,
            type_id: 67890,
            parent_id: 0,
            name_zh: "笔记本电脑".to_string(),
            name_ru: String::new(),
            path_zh: String::new(),
            path_ru: String::new(),
            is_leaf: 1,
        },
        OzonDescriptionCategoryRow {
            id: 13,
            type_id: 11111,
            parent_id: 10,
            name_zh: "手机膜".to_string(),
            name_ru: String::new(),
            path_zh: "手机/手机膜".to_string(),
            path_ru: String::new(),
            is_leaf: 1,
        },
    ];
    repo.upsert_batch(&rows).unwrap();

    // "手机" 命中 10(手机,中间)/11(手机壳,叶子)/13(手机膜,叶子)；笔记本电脑不命中。
    let hits = repo.search_tree("手机", 50).unwrap();
    let ids: Vec<i64> = hits.iter().map(|r| r.id).collect();
    assert_eq!(ids, vec![11, 13, 10]); // 叶子优先，再按 id 升序

    // 空查询返回空。
    assert!(repo.search_tree("", 50).unwrap().is_empty());

    // limit 截断：只保留前 2 条（均为叶子 11、13）。
    let limited = repo.search_tree("手机", 2).unwrap();
    assert_eq!(limited.len(), 2);
    let limited_ids: Vec<i64> = limited.iter().map(|r| r.id).collect();
    assert_eq!(limited_ids, vec![11, 13]);
}
