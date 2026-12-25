use super::*;

fn row(cid: &str, name: &str, path: &str, count: i64) -> OzonCategoryRow {
    OzonCategoryRow::new(
        cid.to_string(),
        "93037".to_string(),
        &[93037],
        name.to_string(),
        path.to_string(),
        "蝴蝶".to_string(),
        "服装 > 配饰".to_string(),
        count,
        r#"[{"id":"1","name":"Цвет"}]"#.to_string(),
        "leaf_seed".to_string(),
    )
}

#[test]
fn upsert_batch_and_find_by_cid() {
    let repo = OzonCategoryRepository::in_memory();
    let n = repo
        .upsert_batch(&[row("111", "Бабочка", "Одежда > Бабочка", 5)])
        .unwrap();
    assert_eq!(n, 1);
    let v = repo.find_by_cid("111").unwrap().unwrap();
    assert_eq!(v["name_ru"], "Бабочка");
    assert_eq!(v["attribute_count"], 5);
    assert!(!v["name_stem"].as_str().unwrap().is_empty());
    assert!(v["path_stem"].as_str().unwrap().contains(' '));
}

#[test]
fn upsert_is_idempotent_and_updates() {
    let repo = OzonCategoryRepository::in_memory();
    repo.upsert_batch(&[row("111", "Бабочка", "Одежда > Бабочка", 5)])
        .unwrap();
    repo.upsert_batch(&[row("111", "Бабочка", "Одежда > Бабочка", 9)])
        .unwrap();
    let (rows, attrs, covered) = repo.stats().unwrap();
    assert_eq!(rows, 1, "upsert 不新增行");
    assert_eq!(attrs, 9, "attribute_count 被更新");
    assert_eq!(covered, 1);
}

#[test]
fn all_for_match_and_stats() {
    let repo = OzonCategoryRepository::in_memory();
    repo.upsert_batch(&[
        row("111", "Бабочка", "Одежда > Бабочка", 5),
        row("222", "Бейсболка", "Одежда > Бейсболка", 0),
    ])
    .unwrap();
    let all = repo.all_for_match().unwrap();
    assert_eq!(all.len(), 2);
    let (rows, attrs, covered) = repo.stats().unwrap();
    assert_eq!(rows, 2);
    assert_eq!(attrs, 5);
    assert_eq!(covered, 1, "只有 attribute_count>0 算覆盖");
}

#[test]
fn cache_put_get_and_manual_flag() {
    let repo = OzonCategoryRepository::in_memory();
    repo.cache_put(
        "бабочка|одежда бабочка",
        "site-9",
        "Бабочка",
        "Одежда > Бабочка",
        "111",
        "93037",
        0.95,
        "direct",
        "[]",
        1,
    )
    .unwrap();
    let v = repo.cache_get("бабочка|одежда бабочка").unwrap().unwrap();
    assert_eq!(v["cid"], "111");
    assert_eq!(v["method"], "direct");
    assert_eq!(v["manual_confirmed"], 1);
    // 覆盖写
    repo.cache_put(
        "бабочка|одежда бабочка",
        "site-9",
        "Бабочка",
        "Одежда > Бабочка",
        "222",
        "93040",
        0.88,
        "manual",
        "[]",
        0,
    )
    .unwrap();
    let v = repo.cache_get("бабочка|одежда бабочка").unwrap().unwrap();
    assert_eq!(v["cid"], "222");
    assert_eq!(v["manual_confirmed"], 0);
    assert!(repo.cache_get("不存在").unwrap().is_none());
}
