//! Ozon 描述类目树 Repository：CRUD + reverse lookup。
//!
//! 设计依据：AI 模块一键优化设计 §3.1 / §3.2。
//!
//! 持有独立的 `Arc<Mutex<Connection>>` 而非复用全局 `db::db()`，目的是支持
//! 单元测试用 `:memory:` 数据库注入（设计 §2 P1 文件清单要求）。
//! 生产环境通过 [`OzonDescriptionCategoryRepository::from_global`] 构造，
//! 会先确保全局 schema 初始化，再打开指向同一数据库文件的独立连接。
//!
//! # 为什么不沿用 `blocking::*` 模式
//!
//! 现有 Repository（如 `category_mapping_repository`）是 unit struct + `blocking::*`，
//! 它们依赖全局 `db::db()` 静态连接，无法注入 `:memory:` 做隔离测试。
//! 本 Repository 是测试驱动的独立连接模式，不破坏既有模式，仅并行存在。

use std::sync::{Arc, Mutex};

use rusqlite::{params, Connection};
use serde_json::{json, Value};

/// Ozon 类目树一行数据（映射 `ozon_description_categories` 表）。
#[derive(Debug, Clone)]
pub struct OzonDescriptionCategoryRow {
    /// Ozon description_category_id（表主键）。
    pub id: i64,
    /// Ozon type_id（叶子节点才有，本期留 0）。
    pub type_id: i64,
    /// 父类目 ID（根节点为 0）。
    pub parent_id: i64,
    /// 中文名称（首次同步留空，后续 AI 翻译填充）。
    pub name_zh: String,
    /// 俄文名称（Ozon API 原始返回）。
    pub name_ru: String,
    /// 中文路径（如 "家居/厨房/保温杯"）。
    pub path_zh: String,
    /// 俄文路径。
    pub path_ru: String,
    /// 是否叶子节点（1=可挂商品）。
    pub is_leaf: i32,
}

/// 建表 DDL（测试用 `:memory:` 数据库初始化 + 生产环境幂等创建）。
pub const CREATE_TABLE_SQL: &str = r#"
CREATE TABLE IF NOT EXISTS ozon_description_categories (
  id INTEGER PRIMARY KEY,
  type_id INTEGER DEFAULT 0,
  parent_id INTEGER DEFAULT 0,
  name_zh TEXT DEFAULT '',
  name_ru TEXT DEFAULT '',
  path_zh TEXT DEFAULT '',
  path_ru TEXT DEFAULT '',
  is_leaf INTEGER DEFAULT 0,
  created_at TEXT,
  updated_at TEXT
);
CREATE INDEX IF NOT EXISTS idx_ozon_cat_parent ON ozon_description_categories(parent_id);
CREATE INDEX IF NOT EXISTS idx_ozon_cat_type ON ozon_description_categories(type_id);
"#;

/// Clone：`Arc<Mutex<Connection>>` 共享同一连接，克隆仅递增引用计数。
#[derive(Clone)]
pub struct OzonDescriptionCategoryRepository {
    db: Arc<Mutex<Connection>>,
}

impl OzonDescriptionCategoryRepository {
    /// 注入连接构造（测试用 `:memory:`，生产用文件连接）。
    pub fn new(db: Arc<Mutex<Connection>>) -> Self {
        Self { db }
    }

    /// 生产环境构造：先确保全局 schema 初始化，再打开指向同一数据库文件的独立连接。
    pub fn from_global() -> Self {
        // 确保 SCHEMA 已执行（含 ozon_description_categories 建表）。
        let _ = crate::db::db();
        let path = crate::db::data_dir().join("app.db");
        let conn = Connection::open(&path).expect("open sqlite for ozon category repo");
        // 兜底建表（旧库可能从未执行 SCHEMA）。
        let _ = conn.execute_batch(CREATE_TABLE_SQL);
        Self::new(Arc::new(Mutex::new(conn)))
    }

    /// 返回内部连接的 Arc 克隆（供 spawn_blocking 场景使用）。
    pub fn db_handle(&self) -> Arc<Mutex<Connection>> {
        self.db.clone()
    }

    /// 批量 upsert（INSERT OR REPLACE，事务包裹）。
    ///
    /// 返回写入行数。
    pub fn upsert_batch(&self, rows: &[OzonDescriptionCategoryRow]) -> Result<usize, String> {
        let mut conn = self
            .db
            .lock()
            .map_err(|e| format!("mutex poisoned: {}", e))?;
        let now = crate::application::now_str();
        let tx = conn.transaction().map_err(|e| format!("begin tx: {}", e))?;
        let mut count = 0usize;
        {
            let mut stmt = tx
                .prepare(
                    "INSERT OR REPLACE INTO ozon_description_categories \
                     (id, type_id, parent_id, name_zh, name_ru, path_zh, path_ru, is_leaf, \
                      created_at, updated_at) \
                     VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
                )
                .map_err(|e| format!("prepare: {}", e))?;
            for r in rows {
                stmt.execute(params![
                    r.id,
                    r.type_id,
                    r.parent_id,
                    r.name_zh,
                    r.name_ru,
                    r.path_zh,
                    r.path_ru,
                    r.is_leaf,
                    now,
                    now,
                ])
                .map_err(|e| format!("execute: {}", e))?;
                count += 1;
            }
        }
        tx.commit().map_err(|e| format!("commit: {}", e))?;
        Ok(count)
    }

    /// 按 id 查询单行。
    pub fn find_by_id(&self, id: i64) -> Result<Option<Value>, String> {
        let conn = self
            .db
            .lock()
            .map_err(|e| format!("mutex poisoned: {}", e))?;
        let mut stmt = conn
            .prepare(
                "SELECT id, type_id, parent_id, name_zh, name_ru, path_zh, path_ru, is_leaf \
                 FROM ozon_description_categories WHERE id = ?",
            )
            .map_err(|e| format!("prepare: {}", e))?;
        let row = stmt
            .query_row(params![id], |row| {
                Ok(json!({
                    "id": row.get::<_, i64>(0)?,
                    "type_id": row.get::<_, i64>(1)?,
                    "parent_id": row.get::<_, i64>(2)?,
                    "name_zh": row.get::<_, String>(3)?,
                    "name_ru": row.get::<_, String>(4)?,
                    "path_zh": row.get::<_, String>(5)?,
                    "path_ru": row.get::<_, String>(6)?,
                    "is_leaf": row.get::<_, i32>(7)?,
                }))
            })
            .ok();
        Ok(row)
    }

    /// 按 type_id 查询单行。
    pub fn find_by_type_id(&self, type_id: i64) -> Result<Option<Value>, String> {
        let conn = self
            .db
            .lock()
            .map_err(|e| format!("mutex poisoned: {}", e))?;
        let mut stmt = conn
            .prepare(
                "SELECT id, type_id, parent_id, name_zh, name_ru, path_zh, path_ru, is_leaf \
                 FROM ozon_description_categories WHERE type_id = ?",
            )
            .map_err(|e| format!("prepare: {}", e))?;
        let row = stmt
            .query_row(params![type_id], |row| {
                Ok(json!({
                    "id": row.get::<_, i64>(0)?,
                    "type_id": row.get::<_, i64>(1)?,
                    "parent_id": row.get::<_, i64>(2)?,
                    "name_zh": row.get::<_, String>(3)?,
                    "name_ru": row.get::<_, String>(4)?,
                    "path_zh": row.get::<_, String>(5)?,
                    "path_ru": row.get::<_, String>(6)?,
                    "is_leaf": row.get::<_, i32>(7)?,
                }))
            })
            .ok();
        Ok(row)
    }

    /// 按关键词模糊匹配类目（P2 · recommend_contextual 候选预筛）。
    ///
    /// 对 `name_zh` / `name_ru` / `path_zh` / `path_ru` 任一列做 `LIKE '%keyword%'`，
    /// 叶子（可挂商品）优先，返回最多 `limit` 行。
    ///
    /// 返回行结构：`{id, type_id, parent_id, name_zh, name_ru, path_zh, path_ru, is_leaf}`。
    pub fn search_by_keyword(&self, keyword: &str, limit: usize) -> Result<Vec<Value>, String> {
        let keyword = keyword.trim();
        if keyword.is_empty() {
            return Ok(Vec::new());
        }
        let conn = self
            .db
            .lock()
            .map_err(|e| format!("mutex poisoned: {}", e))?;
        let pattern = format!("%{}%", keyword);
        let limit_i64 = limit as i64;
        let mut stmt = conn
            .prepare(
                "SELECT id, type_id, parent_id, name_zh, name_ru, path_zh, path_ru, is_leaf \
                 FROM ozon_description_categories \
                 WHERE name_zh LIKE ?1 OR name_ru LIKE ?1 OR path_zh LIKE ?1 OR path_ru LIKE ?1 \
                 ORDER BY is_leaf DESC, id ASC LIMIT ?2",
            )
            .map_err(|e| format!("prepare: {}", e))?;
        let rows = stmt
            .query_map(params![pattern, limit_i64], |row| {
                Ok(json!({
                    "id": row.get::<_, i64>(0)?,
                    "type_id": row.get::<_, i64>(1)?,
                    "parent_id": row.get::<_, i64>(2)?,
                    "name_zh": row.get::<_, String>(3)?,
                    "name_ru": row.get::<_, String>(4)?,
                    "path_zh": row.get::<_, String>(5)?,
                    "path_ru": row.get::<_, String>(6)?,
                    "is_leaf": row.get::<_, i32>(7)?,
                }))
            })
            .map_err(|e| format!("query_map: {}", e))?;
        Ok(rows.filter_map(|r| r.ok()).collect())
    }

    /// Reverse lookup：按 id 返回类目详情，含递归拼接的 path。
    ///
    /// 返回 `{id, type_id, name_zh, name_ru, path_zh, path_ru, is_leaf}`。
    /// 找不到时返回 `Err("not found")`。
    pub fn reverse_lookup(&self, id: i64) -> Result<Value, String> {
        // 先查目标节点。
        let target = self
            .find_by_id(id)?
            .ok_or_else(|| "not found".to_string())?;

        // 递归拼接 path：从 target.parent_id 向上遍历到 parent_id=0（根）。
        let mut path_zh_parts: Vec<String> = Vec::new();
        let mut path_ru_parts: Vec<String> = Vec::new();

        // 先放当前节点名。
        let name_zh = target
            .get("name_zh")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let name_ru = target
            .get("name_ru")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        path_zh_parts.push(name_zh);
        path_ru_parts.push(name_ru);

        // 向上遍历 parent 链。
        let mut parent_id = target
            .get("parent_id")
            .and_then(|v| v.as_i64())
            .unwrap_or(0);
        let mut depth = 0i32;
        while parent_id > 0 && depth < 64 {
            depth += 1; // 防环
            let parent = self.find_by_id(parent_id)?;
            match parent {
                Some(p) => {
                    let pzh = p
                        .get("name_zh")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string();
                    let pru = p
                        .get("name_ru")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string();
                    path_zh_parts.push(pzh);
                    path_ru_parts.push(pru);
                    parent_id = p.get("parent_id").and_then(|v| v.as_i64()).unwrap_or(0);
                }
                None => break, // parent 不存在，停止
            }
        }

        // path 从根到叶子（反转：我们收集的是叶子到根，需要翻转）。
        path_zh_parts.reverse();
        path_ru_parts.reverse();

        let path_zh = path_zh_parts.join("/");
        let path_ru = path_ru_parts.join("/");

        Ok(json!({
            "id": target.get("id").unwrap_or(&json!(0)),
            "type_id": target.get("type_id").unwrap_or(&json!(0)),
            "name_zh": target.get("name_zh").unwrap_or(&json!("")),
            "name_ru": target.get("name_ru").unwrap_or(&json!("")),
            "path_zh": path_zh,
            "path_ru": path_ru,
            "is_leaf": target.get("is_leaf").unwrap_or(&json!(0)),
        }))
    }

    /// 行映射：SELECT 列顺序 → `OzonDescriptionCategoryRow`。
    ///
    /// 供 `get_children` / `search_tree` 等批量查询复用，避免重复闭包。
    fn row_mapper(row: &rusqlite::Row) -> rusqlite::Result<OzonDescriptionCategoryRow> {
        Ok(OzonDescriptionCategoryRow {
            id: row.get(0)?,
            type_id: row.get(1)?,
            parent_id: row.get(2)?,
            name_zh: row.get(3)?,
            name_ru: row.get(4)?,
            path_zh: row.get(5)?,
            path_ru: row.get(6)?,
            is_leaf: row.get(7)?,
        })
    }

    /// 获取某节点的直接子节点（parent_id = ?），按 id 升序懒加载。
    pub fn get_children(&self, parent_id: i64) -> Result<Vec<OzonDescriptionCategoryRow>, String> {
        let conn = self
            .db
            .lock()
            .map_err(|e| format!("mutex poisoned: {}", e))?;
        let mut stmt = conn
            .prepare(
                "SELECT id, type_id, parent_id, name_zh, name_ru, path_zh, path_ru, is_leaf \
                 FROM ozon_description_categories WHERE parent_id = ? ORDER BY id ASC",
            )
            .map_err(|e| format!("prepare: {}", e))?;
        let rows = stmt
            .query_map(params![parent_id], Self::row_mapper)
            .map_err(|e| format!("query_map: {}", e))?;
        Ok(rows.filter_map(|r| r.ok()).collect())
    }

    /// 获取顶层节点（parent_id = 0 的直接子节点）。
    pub fn get_toplevel_nodes(&self) -> Result<Vec<OzonDescriptionCategoryRow>, String> {
        self.get_children(0)
    }

    /// 统计某节点的直接子节点数量（用于前端 children_count 角标）。
    pub fn count_children(&self, parent_id: i64) -> Result<i64, String> {
        let conn = self
            .db
            .lock()
            .map_err(|e| format!("mutex poisoned: {}", e))?;
        let count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM ozon_description_categories WHERE parent_id = ?",
                params![parent_id],
                |row| row.get::<_, i64>(0),
            )
            .map_err(|e| format!("count_children: {}", e))?;
        Ok(count)
    }

    /// 判断某节点是否有子节点（用于前端懒加载箭头）。
    pub fn has_children(&self, parent_id: i64) -> Result<bool, String> {
        Ok(self.count_children(parent_id)? > 0)
    }

    /// 模糊搜索分类（匹配中文名/俄文名/中文路径/俄文路径），返回扁平列表（限 limit 条）。
    ///
    /// 叶子（可挂商品）优先，便于用户直接命中可上架的叶子类目。
    pub fn search_tree(
        &self,
        query: &str,
        limit: u32,
    ) -> Result<Vec<OzonDescriptionCategoryRow>, String> {
        let keyword = query.trim();
        if keyword.is_empty() {
            return Ok(Vec::new());
        }
        let conn = self
            .db
            .lock()
            .map_err(|e| format!("mutex poisoned: {}", e))?;
        let pattern = format!("%{}%", keyword);
        let limit_i64 = limit as i64;
        let mut stmt = conn
            .prepare(
                "SELECT id, type_id, parent_id, name_zh, name_ru, path_zh, path_ru, is_leaf \
                 FROM ozon_description_categories \
                 WHERE name_zh LIKE ?1 OR name_ru LIKE ?1 OR path_zh LIKE ?1 OR path_ru LIKE ?1 \
                 ORDER BY is_leaf DESC, id ASC LIMIT ?2",
            )
            .map_err(|e| format!("prepare: {}", e))?;
        let rows = stmt
            .query_map(params![pattern, limit_i64], Self::row_mapper)
            .map_err(|e| format!("query_map: {}", e))?;
        Ok(rows.filter_map(|r| r.ok()).collect())
    }
}

// ─────────────────────────── 单元测试 ───────────────────────────

#[cfg(test)]
#[path = "tests_ozon_description_category_repository.rs"]
mod tests_ozon_description_category_repository;
