//! ANSI 兼容编号 SQL 迁移执行器（取代在巨型 SCHEMA 字符串中手写 ALTER TABLE）。

use chrono::Utc;
use rusqlite::Connection;
use selection_core::StoreError;

/// 单个编号迁移脚本。
#[derive(Debug, Clone, Copy)]
pub struct Migration {
    pub version: &'static str,
    pub name: &'static str,
    pub sql: &'static str,
}

/// 随包内置的全部编号迁移脚本（按版本号严格升序执行）。
pub const ALL_MIGRATIONS: &[Migration] = &[
    Migration {
        version: "0000",
        name: "baseline_marker",
        sql: include_str!("../../../migrations/0000_baseline_marker.sql"),
    },
    Migration {
        version: "0001",
        name: "selection_v2",
        sql: include_str!("../../../migrations/0001_selection_v2.sql"),
    },
];

/// 在给定连接上幂等执行尚未应用的编号迁移，返回本次新执行的版本号清单。
pub fn apply_migrations(
    conn: &Connection,
    migrations: &[Migration],
) -> Result<Vec<String>, StoreError> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS schema_migrations (
            version TEXT PRIMARY KEY,
            name TEXT NOT NULL,
            applied_at TEXT NOT NULL
        );",
    )
    .map_err(|e| StoreError::Backend(format!("创建 schema_migrations 失败：{e}")))?;

    let mut applied = Vec::new();
    for m in migrations {
        let exists: i64 = conn
            .query_row(
                "SELECT COUNT(1) FROM schema_migrations WHERE version = ?1",
                [m.version],
                |row| row.get(0),
            )
            .map_err(|e| StoreError::Backend(format!("查询迁移状态失败（{}）：{e}", m.version)))?;
        if exists > 0 {
            continue;
        }
        conn.execute_batch(m.sql)
            .map_err(|e| StoreError::Backend(format!("执行迁移 {} 失败：{e}", m.version)))?;
        let now = Utc::now().to_rfc3339();
        conn.execute(
            "INSERT INTO schema_migrations (version, name, applied_at)
             VALUES (?1, ?2, ?3)
             ON CONFLICT(version) DO UPDATE SET name = excluded.name, applied_at = excluded.applied_at",
            [m.version, m.name, now.as_str()],
        )
        .map_err(|e| StoreError::Backend(format!("写入迁移记录失败（{}）：{e}", m.version)))?;
        applied.push(m.version.to_string());
    }
    Ok(applied)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_apply_migrations_idempotent() {
        let conn_res = Connection::open_in_memory();
        assert!(conn_res.is_ok());
        if let Ok(conn) = conn_res {
            let scripts = [Migration {
                version: "0001",
                name: "create_probe_table",
                sql: "CREATE TABLE IF NOT EXISTS probe_items (id INTEGER PRIMARY KEY, code TEXT NOT NULL);",
            }];
            let first = apply_migrations(&conn, &scripts);
            assert_eq!(first.as_deref(), Ok(&["0001".to_string()][..]));
            let second = apply_migrations(&conn, &scripts);
            assert_eq!(second.as_deref(), Ok(&[][..]));
        }
    }

    #[test]
    fn test_all_builtin_migrations_create_v2_tables() {
        let conn = Connection::open_in_memory().expect("open in-memory db");
        let first = apply_migrations(&conn, ALL_MIGRATIONS);
        assert_eq!(
            first.as_deref(),
            Ok(&["0000".to_string(), "0001".to_string()][..])
        );
        let second = apply_migrations(&conn, ALL_MIGRATIONS);
        assert_eq!(second.as_deref(), Ok(&[][..]));

        let count: i64 = conn
            .query_row(
                "SELECT COUNT(1) FROM sqlite_master WHERE type = 'table' AND name IN ('selection_policies', 'selection_rejections')",
                [],
                |r| r.get(0),
            )
            .expect("query sqlite_master");
        assert_eq!(count, 2);
    }
}
