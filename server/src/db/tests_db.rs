//! `db.rs` 中 `mod tests` 的测试代码。
//!
//! 从生产文件抽出，避免实现与测试混排；模块内 `use super::*;` 指向原生产模块，
//! 语义与抽出前一致。

use super::*;
use serde_json::json;

/// 缺失值必须映射为 `SqlValue::Null`（绝不 0），保证 insert_product 将缺失重量/尺寸写入 DB 为 NULL。
#[test]
fn test_to_sql_val_null_vs_zero() {
    assert!(matches!(to_sql_val(&Value::Null), SqlValue::Null));
    // 数值 0 必须映射为 Integer(0)，与 NULL 明确区分（显示层靠 source_status 区分 0 与缺失）
    assert!(matches!(to_sql_val(&json!(0)), SqlValue::Integer(0)));
    assert!(matches!(to_sql_val(&json!(1.5)), SqlValue::Real(_)));
    assert!(matches!(to_sql_val(&json!("x")), SqlValue::Text(_)));
}

/// 护栏：ensure_columns 在各表已存在时可无错误执行，并按表补齐关键列。
#[test]
fn test_ensure_columns_idempotent_migration() {
    let conn = Connection::open(":memory:").unwrap();
    for t in [
        "tasks",
        "collected_products",
        "product_sources",
        "enrichment_jobs",
        "enrichment_reviews",
        "listing_drafts",
    ] {
        conn.execute(&format!("CREATE TABLE {} (id INTEGER)", t), [])
            .unwrap();
    }
    // 不 panic 即说明各表迁移助手均可执行（错误被 let _ = 吞掉）
    ensure_columns(&conn);
    let cols: Vec<String> = conn
        .prepare("PRAGMA table_info(tasks)")
        .unwrap()
        .query_map([], |r| r.get::<_, String>(1))
        .unwrap()
        .map(|x| x.unwrap())
        .collect();
    assert!(cols.contains(&"progress".to_string()));
    assert!(cols.contains(&"category_id".to_string()));
}

/// 旧库升级只补 `platform` 列和 `product_source_attempts` 表，不回填存量数据。
/// 存量行的平台标识与采集终态都保持空，由新一轮采集写入。
#[test]
fn test_source_platform_migration_adds_columns_without_backfill() {
    let conn = Connection::open(":memory:").unwrap();
    conn.execute_batch(SCHEMA).unwrap();
    conn.execute(
        "INSERT INTO product_sources (product_id, link) \
         VALUES (1, 'https://detail.1688.com/offer/1.html')",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO product_sources (product_id, link) \
         VALUES (1, 'https://mobile.yangkeduo.com/goods.html?gid=2')",
        [],
    )
    .unwrap();
    ensure_columns(&conn);

    let mut stmt = conn
        .prepare("SELECT platform FROM product_sources ORDER BY id")
        .unwrap();
    let platforms: Vec<String> = stmt
        .query_map([], |r| r.get::<_, String>(0))
        .unwrap()
        .map(|x| x.unwrap())
        .collect();
    assert_eq!(
        platforms,
        vec![String::new(), String::new()],
        "历史行不应被按域名回填"
    );

    let attempts: i64 = conn
        .query_row("SELECT COUNT(*) FROM product_source_attempts", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(attempts, 0, "不应从既有货源行回填终态");

    // 新数据仍可正常写入平台标识与终态。
    conn.execute(
        "INSERT INTO product_sources (product_id, link, platform) \
         VALUES (2, 'https://detail.1688.com/offer/3.html', '1688')",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO product_source_attempts (product_id, platform, status, found_count) \
         VALUES (2, '1688', 'found', 1)",
        [],
    )
    .unwrap();
    let new_platform: String = conn
        .query_row(
            "SELECT platform FROM product_sources WHERE product_id = 2",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(new_platform, "1688");
}
