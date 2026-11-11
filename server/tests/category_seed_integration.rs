//! 启动补种入口的集成测试。
//!
//! 故意放在 `tests/` 独立进程：入口函数依赖全局 `DATA_DIR` / OnceLock DB 连接，
//! 放进 lib 单测会和其它用例共享状态，在全量并行跑时被 `CONFIG_DB_LOCK` 的
//! PoisonError 牵连（既存测试污染问题），单独跑却通过。

use ai_tool_core::application::category_seed_service::seed_categories_if_empty;
use ai_tool_core::persistence::repositories::ozon_description_category_repository::CREATE_TABLE_SQL;
use rusqlite::Connection;

#[test]
fn startup_seed_fills_empty_runtime_db() {
    let dir = std::env::temp_dir().join(format!(
        "ai_tool_category_seed_it_{}",
        std::process::id()
    ));
    let _ = std::fs::create_dir_all(&dir);
    let app_db = dir.join("app.db");
    let seed_db = dir.join("bundle_app.db");
    let _ = std::fs::remove_file(&app_db);
    let _ = std::fs::remove_file(&seed_db);

    // 模拟 bundle 内随包发布的、带类目树的 app.db。
    {
        let conn = Connection::open(&seed_db).unwrap();
        conn.execute_batch(CREATE_TABLE_SQL).unwrap();
        conn.execute(
            "INSERT INTO ozon_description_categories (id, name_zh) VALUES (1, '服装')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO ozon_description_categories (id, name_zh) VALUES (2, '鞋类')",
            [],
        )
        .unwrap();
    }

    // 开发模式：未注入种子库路径 → 跳过，不创建运行库。
    std::env::set_var("DATA_DIR", &dir);
    std::env::remove_var("CATEGORY_SEED_DB");
    assert_eq!(seed_categories_if_empty().unwrap(), 0);
    assert!(!app_db.exists());

    // 打包模式：Tauri 注入 CATEGORY_SEED_DB → 空运行库被补种。
    std::env::set_var("CATEGORY_SEED_DB", &seed_db);
    assert_eq!(seed_categories_if_empty().unwrap(), 2);

    let conn = Connection::open(&app_db).unwrap();
    let count: i64 = conn
        .query_row("SELECT COUNT(*) FROM ozon_description_categories", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(count, 2);
    let name: String = conn
        .query_row(
            "SELECT name_zh FROM ozon_description_categories WHERE id = 2",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(name, "鞋类");
    drop(conn);

    // 已有类目时不再补种（不覆盖用户数据）。
    assert_eq!(seed_categories_if_empty().unwrap(), 0);
    let _ = std::fs::remove_dir_all(&dir);
}
