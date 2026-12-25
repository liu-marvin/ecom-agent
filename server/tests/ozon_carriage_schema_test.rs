//! OGL carriage 发运单：schema 幂等 + upsert 语义护栏（集成测试）。
//!
//! 覆盖三条容易回归的约定：
//! 1. 新库 SCHEMA 必须建出 `ozon_carriages` 及唯一索引；
//! 2. 同一 `(shop_id, carriage_id)` 只保留一行，后续操作不覆盖创建时的仓/配送方式；
//! 3. 状态为空时不抹掉上一次状态（approve / cancel 响应未必带 status）。
use ai_tool_core::db;
use ai_tool_core::persistence::repositories::OzonCarriageRepository;
use serde_json::json;
use std::time::{SystemTime, UNIX_EPOCH};

fn setup_test_data_dir() -> String {
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("ai-product-tool-test-{}-carriage", ts));
    std::fs::create_dir_all(&dir).unwrap();
    std::env::set_var("DATA_DIR", &dir);
    dir.to_string_lossy().to_string()
}

/// axum 的 matchit 在重复注册同一路径时会 panic，这里守住新增路由。
#[test]
fn ogl_carriage_routes_register_without_panic() {
    let _ = ai_tool_core::api::register_routes(axum::Router::new());
}

#[tokio::test]
async fn carriage_schema_is_created_and_upsert_keeps_created_fields() {
    let _dir = setup_test_data_dir();
    {
        let conn = db::db().lock().unwrap();
        let mut stmt = conn
            .prepare("SELECT name FROM sqlite_master WHERE type='table' AND name='ozon_carriages'")
            .unwrap();
        let names: Vec<String> = stmt
            .query_map([], |r| r.get::<_, String>(0))
            .unwrap()
            .map(|x| x.unwrap())
            .collect();
        assert!(names.contains(&"ozon_carriages".to_string()));

        let mut stmt = conn.prepare("PRAGMA table_info(ozon_carriages)").unwrap();
        let cols: Vec<String> = stmt
            .query_map([], |r| r.get::<_, String>(1))
            .unwrap()
            .map(|x| x.unwrap())
            .collect();
        for c in ["carriage_id", "delivery_method_id", "is_ogl", "pass_json"] {
            assert!(cols.contains(&c.to_string()), "缺少列 {}", c);
        }
    }

    let created = json!({
        "shop_id": 1, "carriage_id": 9001, "delivery_method_id": 12,
        "warehouse_id": 34, "warehouse_name": "中通广州仓", "is_ogl": true,
        "first_mile_from_time": "09:00", "first_mile_to_time": "18:00",
        "status": "new", "last_action": "create",
        "pass_json": {}, "raw_json": { "ok": true }, "error": "",
    });
    OzonCarriageRepository::upsert(&created).await.unwrap();

    let approved = json!({
        "shop_id": 1, "carriage_id": 9001,
        "status": "formed", "last_action": "approve",
        "pass_json": {}, "raw_json": { "status": "formed" }, "error": "",
    });
    OzonCarriageRepository::upsert(&approved).await.unwrap();

    let rows = OzonCarriageRepository::list(1, 10).await.unwrap();
    assert_eq!(rows.len(), 1, "同一 shop+carriage 只保留一行");
    assert_eq!(rows[0]["delivery_method_id"], 12);
    assert_eq!(rows[0]["warehouse_name"], "中通广州仓");
    assert_eq!(rows[0]["status"], "formed");
    assert_eq!(rows[0]["last_action"], "approve");

    // 部分接口响应不带状态，空串不能把已记录的 formed 抹掉。
    let pass = json!({
        "shop_id": 1, "carriage_id": 9001,
        "status": "", "last_action": "pass_create",
        "pass_json": { "pass": "P-1" }, "raw_json": {}, "error": "",
    });
    OzonCarriageRepository::upsert(&pass).await.unwrap();
    let one = OzonCarriageRepository::get(1, 9001).await.unwrap().unwrap();
    assert_eq!(one["status"], "formed");
    assert_eq!(one["last_action"], "pass_create");
    assert_eq!(one["pass_json"]["pass"], "P-1");
}
