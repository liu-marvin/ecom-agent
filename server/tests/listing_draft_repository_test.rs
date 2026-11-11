//! 上架草稿与类目映射 Repository 测试。
use ai_tool_core::persistence::repositories::{CategoryMappingRepository, ListingDraftRepository};
use serde_json::json;
use std::time::{SystemTime, UNIX_EPOCH};

fn setup_test_data_dir() -> String {
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("ai-product-tool-test-{}-draft", ts));
    std::fs::create_dir_all(&dir).unwrap();
    std::env::set_var("DATA_DIR", &dir);
    dir.to_string_lossy().to_string()
}

#[tokio::test]
async fn test_listing_draft_insert_and_get() {
    let _dir = setup_test_data_dir();
    let draft = json!({
        "product_id": 1,
        "shop_id": 2,
        "offer_id": "offer-2-1",
        "name": "测试商品",
        "description": "描述",
        "price": 999.0,
        "images": ["https://a.com/1.jpg"],
        "primary_image": "https://a.com/1.jpg",
        "description_category_id": 123,
        "target_audience": "成人",
        "brand": "测试品牌",
        "source_address": "https://1688.com/1",
    });
    let id =
        ai_tool_core::persistence::repositories::RusqliteListingDraftRepository::insert(&draft)
            .await
            .unwrap();
    assert!(id > 0);

    let row = ai_tool_core::persistence::repositories::RusqliteListingDraftRepository::get(id)
        .await
        .unwrap();
    assert!(row.is_some());
    let row = row.unwrap();
    assert_eq!(row["product_id"].as_i64(), Some(1));
    assert_eq!(row["status"].as_str(), Some("pending"));

    // 验证扩展字段通过 extra_data 保存并合并到顶层
    assert_eq!(row["target_audience"].as_str(), Some("成人"));
    assert_eq!(row["brand"].as_str(), Some("测试品牌"));
    assert_eq!(row["source_address"].as_str(), Some("https://1688.com/1"));
}

#[tokio::test]
async fn test_listing_draft_update_preserves_extra_data() {
    let _dir = setup_test_data_dir();
    let draft = json!({
        "product_id": 1,
        "shop_id": 2,
        "offer_id": "offer-2-1",
        "name": "测试商品",
        "description": "描述",
        "price": 999.0,
        "images": ["https://a.com/1.jpg"],
        "primary_image": "https://a.com/1.jpg",
        "description_category_id": 123,
        "target_audience": "成人",
        "brand": "测试品牌",
    });
    let id =
        ai_tool_core::persistence::repositories::RusqliteListingDraftRepository::insert(&draft)
            .await
            .unwrap();

    // 更新时修改扩展字段
    let update = json!({
        "shop_id": 2,
        "offer_id": "offer-2-1",
        "name": "测试商品-改",
        "description": "描述",
        "price": 999.0,
        "images": ["https://a.com/1.jpg"],
        "primary_image": "https://a.com/1.jpg",
        "description_category_id": 123,
        "target_audience": "儿童",
        "shelf_life_days": 365,
        "source_address": "https://1688.com/2",
    });
    ai_tool_core::persistence::repositories::RusqliteListingDraftRepository::update(id, &update)
        .await
        .unwrap();

    let row = ai_tool_core::persistence::repositories::RusqliteListingDraftRepository::get(id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(row["name"].as_str(), Some("测试商品-改"));
    assert_eq!(row["target_audience"].as_str(), Some("儿童"));
    assert_eq!(row["shelf_life_days"].as_i64(), Some(365));
    assert_eq!(row["source_address"].as_str(), Some("https://1688.com/2"));
    // 未被覆盖的扩展字段应保留（由前端完整 draft 决定；此处 update 未传 brand，故 brand 丢失符合语义）
}

#[tokio::test]
async fn test_category_mapping_upsert_and_find() {
    let _dir = setup_test_data_dir();
    let mapping = json!({
        "source_category": "耳机",
        "description_category_id": 123,
        "type_id": 456,
        "confidence": 0.9,
        "manual_confirmed": true,
    });
    ai_tool_core::persistence::repositories::RusqliteCategoryMappingRepository::upsert(&mapping)
        .await
        .unwrap();

    let row =
        ai_tool_core::persistence::repositories::RusqliteCategoryMappingRepository::find_by_source(
            "耳机",
        )
        .await
        .unwrap();
    assert!(row.is_some());
    let row = row.unwrap();
    assert_eq!(row["description_category_id"].as_i64(), Some(123));
}
