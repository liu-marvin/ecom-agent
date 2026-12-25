//! 采集补全与完整度评分测试。
use serde_json::json;
use std::time::{SystemTime, UNIX_EPOCH};

fn setup_test_data_dir() -> String {
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("ai-product-tool-test-{}-enrich", ts));
    std::fs::create_dir_all(&dir).unwrap();
    std::env::set_var("DATA_DIR", &dir);
    dir.to_string_lossy().to_string()
}

fn insert_product(vals: Vec<serde_json::Value>) -> i64 {
    let cols = [
        "task_id",
        "title",
        "description",
        "images",
        "sku",
        "weight_kg",
        "length_cm",
        "width_cm",
        "height_cm",
        "category_name",
    ];
    let placeholders = cols.iter().map(|_| "?").collect::<Vec<_>>().join(",");
    let sql = format!(
        "INSERT INTO collected_products ({}) VALUES ({})",
        cols.join(","),
        placeholders
    );
    ai_tool_core::db::execute_vals_result(&sql, vals).expect("insert product")
}

#[tokio::test]
async fn test_collection_completeness_empty_product() {
    let _dir = setup_test_data_dir();
    // 不插入商品，应返回未找到
    let r = ai_tool_core::collection_completeness(9999).await;
    assert!(!r["ok"].as_bool().unwrap());
}

#[tokio::test]
async fn test_collection_completeness_partial() {
    let _dir = setup_test_data_dir();
    let id = insert_product(vec![
        json!(1),
        json!("测试商品"),
        json!("描述文本"),
        json!("[\"https://a.com/1.jpg\"]"),
        json!(12345),
        json!(0.5),
        json!(10.0),
        json!(10.0),
        json!(10.0),
        json!("类目A"),
    ]);

    let r = ai_tool_core::collection_completeness(id).await;
    assert!(r["ok"].as_bool().unwrap());
    assert_eq!(r["score"].as_i64().unwrap(), 70);
    assert!(r["ready"].as_bool().unwrap());
    let missing = r["missing"].as_array().unwrap();
    assert!(missing.is_empty());
}

#[tokio::test]
async fn test_collection_completeness_missing_fields() {
    let _dir = setup_test_data_dir();
    let id = insert_product(vec![
        json!(1),
        json!("只有标题"),
        json!(""),
        json!("[]"),
        json!(0),
        json!(0.0),
        json!(0.0),
        json!(0.0),
        json!(0.0),
        json!(""),
    ]);

    let r = ai_tool_core::collection_completeness(id).await;
    assert!(r["ok"].as_bool().unwrap());
    assert_eq!(r["score"].as_i64().unwrap(), 10);
    assert!(!r["ready"].as_bool().unwrap());
    let missing = r["missing"].as_array().unwrap();
    assert!(missing.contains(&json!("description")));
    assert!(missing.contains(&json!("images")));
}
