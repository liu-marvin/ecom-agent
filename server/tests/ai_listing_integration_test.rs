//! AI + Listing 集成测试：使用临时目录数据库验证上架草稿完整流程。
//!
//! 说明：本测试不调用真实 AI/Ozon 服务，只验证：
//! 1. 采集商品完整度评分；
//! 2. 类目映射保存与读取；
//! 3. 从采集商品生成 listing_draft；
//! 4. 草稿更新后状态变为 ready。

use serde_json::json;
use std::path::PathBuf;

fn temp_data_dir() -> PathBuf {
    let dir = std::env::temp_dir().join(format!("ai-product-tool-test-{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    std::env::set_var("DATA_DIR", dir.to_str().unwrap());
    dir
}

fn reset_db() {
    temp_data_dir();
    ai_tool_core::db::reset_for_test();
}

fn insert_collected_product() -> i64 {
    let now = chrono::Local::now().to_rfc3339();
    let params = vec![
        json!("测试商品标题"),
        json!("这是一段测试描述，用于完整度评分。"),
        json!([
            "https://example.com/img1.jpg",
            "https://example.com/img2.jpg"
        ]),
        json!(12345i64), // sku
        json!(0.5f64),   // weight_kg
        json!(10.0f64),  // length_cm
        json!(8.0f64),   // width_cm
        json!(6.0f64),   // height_cm
        json!("测试类目"),
        json!(100.0f64), // my_price
        json!(now),
    ];
    ai_tool_core::db::execute_vals_result(
        "INSERT INTO collected_products (title, description, images, sku, weight_kg, length_cm, width_cm, height_cm, category_name, my_price, collected_at) VALUES (?,?,?,?,?,?,?,?,?,?,?)",
        params,
    )
    .unwrap()
}

#[tokio::test]
async fn test_collection_completeness_score() {
    reset_db();
    let pid = insert_collected_product();
    let res = ai_tool_core::collection_completeness(pid).await;
    assert!(res["ok"].is_null() || res.get("score").is_some());
    let score = res["score"].as_i64().unwrap_or(0);
    assert!(score >= 60, "完整度应达到可上架标准，实际 {}", score);
    assert!(res["ready"].as_bool().unwrap_or(false));
}

#[tokio::test]
async fn test_category_mapping_save_and_reuse() {
    reset_db();
    let mapping = json!({
        "source_category": "测试类目",
        "description_category_id": 123456789i64,
        "type_id": 987654321i64,
        "confidence": 0.95,
        "manual_confirmed": true,
    });
    let save_res = ai_tool_core::category_mapping_save(&mapping).await;
    assert!(save_res["ok"].as_bool().unwrap_or(false));

    let list_res = ai_tool_core::category_mapping_list().await;
    assert!(list_res["ok"].as_bool().unwrap_or(false));
    let items = list_res["items"].as_array().expect("items 应为数组");
    assert_eq!(items.len(), 1);
    assert_eq!(
        items[0]["source_category"].as_str().unwrap_or(""),
        "测试类目"
    );
}

#[tokio::test]
async fn test_generate_listing_draft() {
    reset_db();
    let pid = insert_collected_product();

    // 预先保存类目映射，确保生成草稿时能命中类目
    let mapping = json!({
        "source_category": "测试类目",
        "description_category_id": 123456789i64,
        "type_id": 987654321i64,
        "confidence": 0.95,
        "manual_confirmed": true,
    });
    ai_tool_core::category_mapping_save(&mapping).await;

    // 生成草稿
    let gen_res = ai_tool_core::listing_drafts_generate(vec![pid], 1).await;
    assert!(gen_res["ok"].as_bool().unwrap_or(false));
    assert_eq!(gen_res["created"].as_i64().unwrap_or(0), 1);
    let draft_ids: Vec<i64> = gen_res["draft_ids"]
        .as_array()
        .expect("draft_ids 应为数组")
        .iter()
        .filter_map(|v| v.as_i64())
        .collect();
    assert_eq!(draft_ids.len(), 1);

    // 读取草稿
    let get_res = ai_tool_core::listing_draft_get(draft_ids[0]).await;
    assert!(get_res["ok"].as_bool().unwrap_or(false));
    let draft = get_res["draft"].as_object().expect("draft 应为对象");
    assert_eq!(draft["product_id"].as_i64().unwrap_or(0), pid);
    assert_eq!(draft["shop_id"].as_i64().unwrap_or(0), 1);
    assert_eq!(draft["status"].as_str().unwrap_or(""), "pending");
    assert_eq!(
        draft["description_category_id"].as_i64().unwrap_or(0),
        123456789
    );
    assert_eq!(draft["type_id"].as_i64().unwrap_or(0), 987654321);
}

#[tokio::test]
async fn test_update_draft_changes_status_to_ready() {
    reset_db();
    let pid = insert_collected_product();

    let mapping = json!({
        "source_category": "测试类目",
        "description_category_id": 123456789i64,
        "type_id": 987654321i64,
        "confidence": 0.95,
        "manual_confirmed": true,
    });
    ai_tool_core::category_mapping_save(&mapping).await;

    let gen_res = ai_tool_core::listing_drafts_generate(vec![pid], 1).await;
    let draft_ids: Vec<i64> = gen_res["draft_ids"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|v| v.as_i64())
        .collect();
    let draft_id = draft_ids[0];

    let update_payload = json!({
        "name": "俄语标题示例",
        "description": "俄语描述示例",
        "bullets": ["卖点1", "卖点2"],
        "description_category_id": 123456789i64,
        "type_id": 987654321i64,
        "price": 150.0f64,
        "currency_code": "RUB",
        "images": ["https://example.com/img1.jpg"],
        "primary_image": "https://example.com/img1.jpg",
        "dimensions": {
            "length_cm": 10.0f64,
            "width_cm": 8.0f64,
            "height_cm": 6.0f64,
            "weight_kg": 0.5f64,
        },
    });
    let update_res = ai_tool_core::listing_draft_update(draft_id, &update_payload).await;
    assert!(update_res["ok"].as_bool().unwrap_or(false));

    let get_res = ai_tool_core::listing_draft_get(draft_id).await;
    let draft = get_res["draft"].as_object().unwrap();
    assert_eq!(draft["status"].as_str().unwrap_or(""), "ready");
    assert_eq!(draft["name"].as_str().unwrap_or(""), "俄语标题示例");
}
