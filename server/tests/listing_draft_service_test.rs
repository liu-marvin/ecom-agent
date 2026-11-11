//! 上架草稿应用服务测试。
use ai_tool_core::persistence::repositories::CategoryMappingRepository;
use serde_json::json;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

// 串行化所有测试，避免多个测试同时重置全局 DB 连接导致互相污染。
static TEST_LOCK: Mutex<()> = Mutex::new(());

fn setup_test_data_dir() -> String {
    let _guard = TEST_LOCK.lock().unwrap();
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("ai-product-tool-test-{}-ls", ts));
    std::fs::create_dir_all(&dir).unwrap();
    std::env::set_var("DATA_DIR", &dir);
    // 重置全局 DB 连接到新的临时目录，确保每个测试使用独立数据库。
    ai_tool_core::db::reset_for_test();
    dir.to_string_lossy().to_string()
}

fn insert_collected_product() -> i64 {
    insert_collected_product_with_variants(json!([]))
}

fn insert_collected_product_with_variants(variants: serde_json::Value) -> i64 {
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
        "my_price",
        "attributes",
        "variants",
    ];
    let placeholders = cols.iter().map(|_| "?").collect::<Vec<_>>().join(",");
    let sql = format!(
        "INSERT INTO collected_products ({}) VALUES ({})",
        cols.join(","),
        placeholders
    );
    ai_tool_core::db::execute_vals_result(
        &sql,
        vec![
            json!(1),
            json!("测试商品"),
            json!("描述文本"),
            json!(["https://a.com/1.jpg"]),
            json!(12345),
            json!(0.5),
            json!(10.0),
            json!(10.0),
            json!(10.0),
            json!("耳机"),
            json!(999.0),
            json!([{"id": 1, "complex_id": 0, "values": [{"value": "тест"}]}]),
            variants,
        ],
    )
    .expect("insert product")
}

fn insert_shop_with_credentials(client_id: &str, api_key: &str) {
    ai_tool_core::db::execute_vals_result(
        "INSERT INTO shops (name, client_id, api_key) VALUES (?,?,?)",
        vec![json!("测试店"), json!(client_id), json!(api_key)],
    )
    .unwrap();
}

async fn setup_category_mapping() {
    ai_tool_core::persistence::repositories::RusqliteCategoryMappingRepository::upsert(&json!({
        "source_category": "耳机",
        "description_category_id": 123,
        "type_id": 456,
        "confidence": 1.0,
        "manual_confirmed": true,
    }))
    .await
    .unwrap();
}

#[tokio::test]
async fn test_listing_draft_generate_creates_pending_draft() {
    let _dir = setup_test_data_dir();
    let pid = insert_collected_product();

    let res = ai_tool_core::listing_drafts_generate(vec![pid], 1).await;
    assert!(res["ok"].as_bool().unwrap());
    assert_eq!(res["created"].as_i64(), Some(1));
}

#[tokio::test]
async fn test_listing_draft_submit_without_auth_fails() {
    let _dir = setup_test_data_dir();

    // 预置类目映射，使 draft 生成时带 category_id
    setup_category_mapping().await;
    insert_shop_with_credentials("", "");

    let pid = insert_collected_product();
    ai_tool_core::listing_drafts_generate(vec![pid], 1).await;

    // 查出刚生成的 draft id
    let list = ai_tool_core::listing_drafts_list(&json!({"shop_id": 1})).await;
    let id = list["items"][0]["id"].as_i64().unwrap();

    let res = ai_tool_core::listing_draft_submit(id).await;
    assert!(!res["ok"].as_bool().unwrap());
    let err = res["error"].as_str().unwrap_or("");
    assert!(
        err.contains("client_id") || err.contains("api_key") || err.contains("认证"),
        "应提示凭证未配置: {}",
        err
    );
}

#[tokio::test]
async fn test_listing_draft_generate_creates_skus_from_variants() {
    let _dir = setup_test_data_dir();
    setup_category_mapping().await;

    let variants = json!([
        {
            "sku_name": "黑色-64GB",
            "offer_id": "offer-black-64",
            "barcode": "2000000000012",
            "price": 899.0,
            "old_price": 999.0,
            "color_name": "黑色",
            "size": "64GB",
            "weight_g": 120.0,
            "length_mm": 150.0,
            "width_mm": 80.0,
            "height_mm": 25.0
        },
        {
            "sku_name": "白色-128GB",
            "offer_id": "offer-white-128",
            "barcode": "2000000000029",
            "price": 1099.0,
            "old_price": 1299.0,
            "color_name": "白色",
            "size": "128GB",
            "weight_g": 130.0,
            "length_mm": 150.0,
            "width_mm": 80.0,
            "height_mm": 25.0
        }
    ]);
    let pid = insert_collected_product_with_variants(variants);

    let res = ai_tool_core::listing_drafts_generate(vec![pid], 1).await;
    assert!(res["ok"].as_bool().unwrap());
    let draft_id = res["draft_ids"][0].as_i64().unwrap();

    let get_res = ai_tool_core::listing_draft_get(draft_id).await;
    let draft = get_res["draft"].clone();
    let saved_variants = draft["variants"].as_array().expect("draft 应包含 variants");
    assert_eq!(saved_variants.len(), 2);
    assert_eq!(saved_variants[0]["offer_id"], "offer-black-64");
    assert_eq!(saved_variants[0]["sku_name"], "黑色-64GB");
    assert_eq!(saved_variants[1]["offer_id"], "offer-white-128");
    assert_eq!(saved_variants[1]["price"], 1099.0);
}

#[tokio::test]
async fn test_listing_draft_update_persists_skus() {
    let _dir = setup_test_data_dir();
    setup_category_mapping().await;

    let pid = insert_collected_product();
    let res = ai_tool_core::listing_drafts_generate(vec![pid], 1).await;
    let draft_id = res["draft_ids"][0].as_i64().unwrap();

    // 通过 update 追加 SKU。
    let variants = json!([
        {
            "sku_name": "红色-256GB",
            "offer_id": "offer-red-256",
            "barcode": "2000000000036",
            "price": 1299.0,
            "old_price": 1499.0,
            "color_name": "红色",
            "size": "256GB",
            "images": ["https://a.com/red-1.jpg"],
            "weight_g": 140.0,
            "length_mm": 150.0,
            "width_mm": 80.0,
            "height_mm": 25.0
        }
    ]);
    let update_body = json!({
        "variants": variants,
        "price": 1299.0,
        "vat": 0.0,
    });
    let update_res = ai_tool_core::listing_draft_update(draft_id, &update_body).await;
    assert!(
        update_res["ok"].as_bool().unwrap(),
        "更新草稿应成功: {:?}",
        update_res
    );

    let get_res = ai_tool_core::listing_draft_get(draft_id).await;
    let draft = get_res["draft"].clone();
    let saved_variants = draft["variants"].as_array().expect("draft 应包含 variants");
    assert_eq!(saved_variants.len(), 1);
    assert_eq!(saved_variants[0]["offer_id"], "offer-red-256");
    assert_eq!(saved_variants[0]["images"].as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn test_listing_draft_submit_rejects_duplicated_variant_offer_id() {
    let _dir = setup_test_data_dir();
    setup_category_mapping().await;
    insert_shop_with_credentials("", "");

    let pid = insert_collected_product();
    let res = ai_tool_core::listing_drafts_generate(vec![pid], 1).await;
    let draft_id = res["draft_ids"][0].as_i64().unwrap();

    // update 会覆盖所有字段，必须基于完整 draft 合并 variants。
    let mut draft = ai_tool_core::listing_draft_get(draft_id).await["draft"].clone();
    draft["variants"] = json!([
        { "offer_id": "same-offer", "price": 100.0 },
        { "offer_id": "same-offer", "price": 200.0 }
    ]);
    ai_tool_core::listing_draft_update(draft_id, &draft).await;

    let submit_res = ai_tool_core::listing_draft_submit(draft_id).await;
    assert!(!submit_res["ok"].as_bool().unwrap());
    let err = submit_res["error"].as_str().unwrap_or("");
    assert!(
        err.contains("duplicated") || err.contains("重复"),
        "应提示 SKU offer_id 重复: {}",
        err
    );
}

#[tokio::test]
async fn test_listing_draft_submit_rejects_invalid_variant_price() {
    let _dir = setup_test_data_dir();
    setup_category_mapping().await;
    insert_shop_with_credentials("", "");

    let pid = insert_collected_product();
    let res = ai_tool_core::listing_drafts_generate(vec![pid], 1).await;
    let draft_id = res["draft_ids"][0].as_i64().unwrap();

    let mut draft = ai_tool_core::listing_draft_get(draft_id).await["draft"].clone();
    draft["variants"] = json!([
        { "offer_id": "variant-1", "price": 0.0 }
    ]);
    ai_tool_core::listing_draft_update(draft_id, &draft).await;

    let submit_res = ai_tool_core::listing_draft_submit(draft_id).await;
    assert!(!submit_res["ok"].as_bool().unwrap());
    let err = submit_res["error"].as_str().unwrap_or("");
    assert!(
        err.contains("price invalid") || err.contains("价格"),
        "应提示 SKU 价格无效: {}",
        err
    );
}

#[tokio::test]
async fn test_listing_draft_update_removes_skus_when_variants_empty() {
    let _dir = setup_test_data_dir();
    setup_category_mapping().await;

    let variants = json!([
        { "offer_id": "v1", "price": 100.0, "sku_name": "V1" }
    ]);
    let pid = insert_collected_product_with_variants(variants);
    let res = ai_tool_core::listing_drafts_generate(vec![pid], 1).await;
    let draft_id = res["draft_ids"][0].as_i64().unwrap();

    let get_res = ai_tool_core::listing_draft_get(draft_id).await;
    assert_eq!(get_res["draft"]["variants"].as_array().unwrap().len(), 1);

    // 更新为空数组，应清空 SKU 子表。
    ai_tool_core::listing_draft_update(draft_id, &json!({"variants": []})).await;

    let get_res = ai_tool_core::listing_draft_get(draft_id).await;
    assert_eq!(get_res["draft"]["variants"].as_array().unwrap().len(), 0);
}

/// 删除草稿：空参数拒绝、单条删除连带清 SKU、重复删除报错、批量删除一次删净。
#[tokio::test]
async fn test_listing_drafts_delete_single_batch_and_empty() {
    let _dir = setup_test_data_dir();

    let empty = ai_tool_core::listing_drafts_delete(vec![]).await;
    assert!(!empty["ok"].as_bool().unwrap(), "空 ids 必须被拒绝");

    setup_category_mapping().await;
    let variants = json!([{ "offer_id": "delete-v1", "price": 100.0, "sku_name": "V1" }]);
    let pid = insert_collected_product_with_variants(variants);
    let created = ai_tool_core::listing_drafts_generate(vec![pid], 1).await;
    let draft_id = created["draft_ids"][0].as_i64().unwrap();
    let draft = ai_tool_core::listing_draft_get(draft_id).await;
    assert_eq!(draft["draft"]["variants"].as_array().unwrap().len(), 1);

    let deleted = ai_tool_core::listing_drafts_delete(vec![draft_id]).await;
    assert!(
        deleted["ok"].as_bool().unwrap(),
        "单条删除应成功: {:?}",
        deleted
    );
    assert_eq!(deleted["deleted"].as_i64(), Some(1));
    assert!(!ai_tool_core::listing_draft_get(draft_id).await["ok"]
        .as_bool()
        .unwrap());
    // SQLite 未开启 PRAGMA foreign_keys，CASCADE 不生效，必须显式删子表。
    let skus = ai_tool_core::db::query_vals(
        "SELECT id FROM listing_draft_skus WHERE draft_id=?",
        vec![json!(draft_id)],
    );
    assert!(skus.is_empty(), "SKU 子表不应残留孤儿数据");

    let missing = ai_tool_core::listing_drafts_delete(vec![draft_id]).await;
    assert!(
        !missing["ok"].as_bool().unwrap(),
        "重复删除应明确报错而非静默成功"
    );

    let id_a = ai_tool_core::db::execute_vals_result(
        "INSERT INTO listing_drafts (name, status) VALUES (?,?)",
        vec![json!("批量A"), json!("pending")],
    )
    .unwrap();
    let id_b = ai_tool_core::db::execute_vals_result(
        "INSERT INTO listing_drafts (name, status) VALUES (?,?)",
        vec![json!("批量B"), json!("pending")],
    )
    .unwrap();
    let batch = ai_tool_core::listing_drafts_delete(vec![id_a, id_b]).await;
    assert!(
        batch["ok"].as_bool().unwrap(),
        "批量删除应成功: {:?}",
        batch
    );
    assert_eq!(batch["deleted"].as_i64(), Some(2));
    let list = ai_tool_core::listing_drafts_list(&json!({})).await;
    assert!(
        list["items"].as_array().unwrap().is_empty(),
        "草稿应全部删净"
    );
}
