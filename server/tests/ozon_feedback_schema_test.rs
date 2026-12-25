//! Ozon 反馈回写：schema 幂等 + upsert 语义护栏（集成测试）。
//!
//! 覆盖两条容易回归的约定：
//! 1. 新库 SCHEMA 必须建出两张反馈表，且 listing_drafts 带三码映射列；
//! 2. 同一 (shop_id, offer_id) 只保留一行，且定时同步传空数组不能抹掉导入错误。
use ai_tool_core::db;
use ai_tool_core::persistence::repositories::OzonFeedbackRepository;
use serde_json::json;
use std::time::{SystemTime, UNIX_EPOCH};

fn setup_test_data_dir() -> String {
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("ai-product-tool-test-{}-feedback", ts));
    std::fs::create_dir_all(&dir).unwrap();
    std::env::set_var("DATA_DIR", &dir);
    dir.to_string_lossy().to_string()
}

/// axum 的 matchit 在重复注册同一路径时会 panic，这里守住新增的 7 条路由。
#[test]
fn ozon_feedback_routes_register_without_panic() {
    let _ = ai_tool_core::api::register_routes(axum::Router::new());
}

#[tokio::test]
async fn feedback_schema_is_created_and_upsert_preserves_import_errors() {
    let _dir = setup_test_data_dir();
    {
        let conn = db::db().lock().unwrap();
        let mut stmt = conn
            .prepare("SELECT name FROM sqlite_master WHERE type='table' AND name LIKE 'ozon_%'")
            .unwrap();
        let names: Vec<String> = stmt
            .query_map([], |r| r.get::<_, String>(0))
            .unwrap()
            .map(|x| x.unwrap())
            .collect();
        assert!(names.contains(&"ozon_product_feedback".to_string()));
        assert!(names.contains(&"ozon_feedback_sync_runs".to_string()));

        let mut stmt = conn.prepare("PRAGMA table_info(listing_drafts)").unwrap();
        let cols: Vec<String> = stmt
            .query_map([], |r| r.get::<_, String>(1))
            .unwrap()
            .map(|x| x.unwrap())
            .collect();
        assert!(cols.contains(&"ozon_product_id".to_string()));
        assert!(cols.contains(&"ozon_sku".to_string()));
    }

    let first = json!({
        "shop_id": 1,
        "draft_id": 7,
        "offer_id": "A",
        "content_rating": 42.0,
        "import_errors_json": [{"message": "缺少主图"}],
    });
    OzonFeedbackRepository::upsert_feedback(&first)
        .await
        .unwrap();

    let second = json!({
        "shop_id": 1,
        "draft_id": 7,
        "offer_id": "A",
        "content_rating": 82.0,
        "import_errors_json": [],
    });
    OzonFeedbackRepository::upsert_feedback(&second)
        .await
        .unwrap();

    let items = OzonFeedbackRepository::list_feedback(&json!({ "shop_id": 1 }))
        .await
        .unwrap();
    assert_eq!(items.len(), 1, "同一 shop+offer 只保留一行当前快照");
    assert_eq!(items[0]["content_rating"], 82.0);
    let errors = items[0]["import_errors_json"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    assert_eq!(errors.len(), 1, "同步传空数组不应抹掉导入错误");
}
