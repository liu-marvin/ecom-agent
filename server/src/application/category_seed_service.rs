//! 启动补种：把随包发布的类目树回填进运行库。
//!
//! # 为什么需要
//!
//! 类目树只存在 `app.db::ozon_description_categories`，来源是 Ozon
//! `/v1/description-category/tree` 同步。打包时 `build-app.sh` 会把带类目的
//! `server/data/app.db` 拷进 bundle，但 Tauri 的 `writable_data_dir()`
//! **只在可写库不存在时**才从 bundle 复制：用户目录一旦残留旧空库，之后
//! 再重新打包也不会回填，表现为「选择商品分类 → 暂无分类数据」。
//! 若该卖家账户的 Seller API 被关（`403 code 7`），24h 自动同步也无法自愈。
//!
//! # 契约
//!
//! - 种子库路径取自环境变量 `CATEGORY_SEED_DB`（由 Tauri 打包启动时注入，
//!   指向 bundle 内只读 `data/app.db`）。开发模式无此变量 → 直接跳过。
//! - **仅当本地类目表为 0 行**时补种，已有数据一律不动，不覆盖用户数据。
//! - 补种失败只记日志、不阻塞启动（与 `config_migration` 的容错口径一致）。

use std::path::{Path, PathBuf};

use rusqlite::{params, Connection};

use crate::persistence::repositories::ozon_description_category_repository::OzonDescriptionCategoryRepository;

/// Tauri 注入的种子库路径环境变量。
const SEED_ENV: &str = "CATEGORY_SEED_DB";
/// 需要补种的表。
const TABLE: &str = "ozon_description_categories";

/// 进程启动入口：本地类目表为空时，从随包只读库补种。
///
/// 返回补入行数；跳过或失败分别返回 `Ok(0)` / `Err`，由调用方决定是否记日志。
pub fn seed_categories_if_empty() -> Result<usize, String> {
    let raw = match std::env::var(SEED_ENV) {
        Ok(v) if !v.trim().is_empty() => v,
        _ => return Ok(0),
    };
    let seed_path = PathBuf::from(raw);
    let local_db = crate::db::data_dir().join("app.db");
    if seed_path == local_db {
        // 种子库不能就是运行库本身（ATTACH 同一个文件没有意义）。
        return Ok(0);
    }

    // from_global() 会先确保 SCHEMA 建表，再打开指向同一 app.db 的独立连接。
    let repo = OzonDescriptionCategoryRepository::from_global();
    let handle = repo.db_handle();
    let mut conn = handle
        .lock()
        .map_err(|e| format!("类目库连接锁失败: {}", e))?;
    let n = seed_into(&mut conn, &seed_path)?;
    if n > 0 {
        log::info!("[category_seed] 已从随包库补种 {} 行类目", n);
    }
    Ok(n)
}

/// 把 `seed_path` 的类目表补进 `conn`，仅当本地表为空。返回补入行数。
///
/// 抽成纯函数是为了用 `:memory:` 主连接做隔离单测，不依赖全局 DB 与环境变量。
pub fn seed_into(conn: &mut Connection, seed_path: &Path) -> Result<usize, String> {
    if !seed_path.exists() {
        return Ok(0);
    }
    let local_count: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM ozon_description_categories",
            [],
            |r| r.get(0),
        )
        .map_err(|e| format!("读取本地类目数失败: {}", e))?;
    if local_count > 0 {
        return Ok(0);
    }

    let seed_str = seed_path.to_string_lossy().to_string();
    conn.execute("ATTACH DATABASE ?1 AS category_seed", params![seed_str])
        .map_err(|e| format!("挂载种子库失败: {}", e))?;

    // 无论补种成败都要 DETACH，避免连接上残留挂载影响后续 SQL。
    let inserted = insert_seed_rows(conn);
    let detached = conn.execute_batch("DETACH DATABASE category_seed");
    let n = inserted?;
    detached.map_err(|e| format!("卸载种子库失败: {}", e))?;
    Ok(n)
}

/// 种子库有类目表时整表复制（显式列名，避免两库列顺序不同导致串列）。
fn insert_seed_rows(conn: &Connection) -> Result<usize, String> {
    let has_table: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM category_seed.sqlite_master WHERE type='table' AND name=?1",
            params![TABLE],
            |r| r.get(0),
        )
        .map_err(|e| format!("检查种子库类目表失败: {}", e))?;
    if has_table == 0 {
        return Ok(0);
    }
    conn.execute(
        "INSERT OR REPLACE INTO main.ozon_description_categories \
         (id, type_id, parent_id, name_zh, name_ru, path_zh, path_ru, is_leaf, created_at, updated_at) \
         SELECT id, type_id, parent_id, name_zh, name_ru, path_zh, path_ru, is_leaf, created_at, updated_at \
         FROM category_seed.ozon_description_categories",
        [],
    )
    .map_err(|e| format!("补种类目失败: {}", e))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::persistence::repositories::ozon_description_category_repository::CREATE_TABLE_SQL;

    fn seed_path(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "ai_tool_category_seed_{}_{}",
            std::process::id(),
            tag
        ));
        let _ = std::fs::create_dir_all(&dir);
        dir.join("seed.db")
    }

    fn local_conn() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(CREATE_TABLE_SQL).unwrap();
        conn
    }

    fn write_seed(path: &Path, rows: &[(i64, &str)], with_table: bool) {
        let _ = std::fs::remove_file(path);
        let conn = Connection::open(path).unwrap();
        if with_table {
            conn.execute_batch(CREATE_TABLE_SQL).unwrap();
            for (id, name) in rows {
                conn.execute(
                    "INSERT INTO ozon_description_categories (id, name_zh) VALUES (?1, ?2)",
                    params![id, name],
                )
                .unwrap();
            }
        }
        conn.close().unwrap();
    }

    fn row_count(conn: &Connection) -> i64 {
        conn.query_row("SELECT COUNT(*) FROM ozon_description_categories", [], |r| {
            r.get(0)
        })
        .unwrap()
    }

    /// 复现事故：本地空库 + 随包库有类目 → 必须补种成功。
    #[test]
    fn empty_local_db_is_seeded_from_bundle() {
        let path = seed_path("empty");
        write_seed(&path, &[(1, "服装"), (2, "鞋类"), (3, "电子产品")], true);
        let mut conn = local_conn();
        assert_eq!(row_count(&conn), 0);

        let n = seed_into(&mut conn, &path).unwrap();
        assert_eq!(n, 3);
        assert_eq!(row_count(&conn), 3);
        let name: String = conn
            .query_row(
                "SELECT name_zh FROM ozon_description_categories WHERE id = 2",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(name, "鞋类");
        let _ = std::fs::remove_file(&path);
    }

    /// 本地已有类目时不覆盖（用户在 DB 里的类目数据优先）。
    #[test]
    fn non_empty_local_db_is_untouched() {
        let path = seed_path("nonempty");
        write_seed(&path, &[(1, "服装"), (2, "鞋类")], true);
        let mut conn = local_conn();
        conn.execute(
            "INSERT INTO ozon_description_categories (id, name_zh) VALUES (999, '本地类目')",
            [],
        )
        .unwrap();

        assert_eq!(seed_into(&mut conn, &path).unwrap(), 0);
        assert_eq!(row_count(&conn), 1);
        let name: String = conn
            .query_row("SELECT name_zh FROM ozon_description_categories", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(name, "本地类目");
        let _ = std::fs::remove_file(&path);
    }

    /// 种子文件缺失 / 种子库无类目表：跳过，不报错、不留挂载。
    #[test]
    fn missing_or_invalid_seed_is_noop() {
        let missing = seed_path("missing");
        let _ = std::fs::remove_file(&missing);
        let mut conn = local_conn();
        assert_eq!(seed_into(&mut conn, &missing).unwrap(), 0);

        let no_table = seed_path("no_table");
        write_seed(&no_table, &[], false);
        assert_eq!(seed_into(&mut conn, &no_table).unwrap(), 0);
        assert_eq!(row_count(&conn), 0);
        let _ = std::fs::remove_file(&no_table);
    }

    /// 真实 bundle 路径含中文与空格：验证 ATTACH 用参数绑定不受路径字符影响。
    #[test]
    fn seed_path_with_unicode_and_spaces_works() {
        let dir = std::env::temp_dir().join(format!("ai_tool 选品 seed {}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("app 内置.db");
        write_seed(&path, &[(7, "家居")], true);
        let mut conn = local_conn();
        assert_eq!(seed_into(&mut conn, &path).unwrap(), 1);
        assert_eq!(row_count(&conn), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 补种幂等：第二次调用不重复写入。
    #[test]
    fn seeding_twice_is_idempotent() {
        let path = seed_path("twice");
        write_seed(&path, &[(1, "服装"), (2, "鞋类")], true);
        let mut conn = local_conn();
        assert_eq!(seed_into(&mut conn, &path).unwrap(), 2);
        assert_eq!(seed_into(&mut conn, &path).unwrap(), 0);
        assert_eq!(row_count(&conn), 2);
        let _ = std::fs::remove_file(&path);
    }
}
