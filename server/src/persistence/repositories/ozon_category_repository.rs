//! 卖家后台俄语类目属性库 Repository（`ozon_categories` / match cache / sync state）。
//!
//! 与 `OzonDescriptionCategoryRepository` 同款独立 `Arc<Mutex<Connection>>` 模式，
//! 支持 `:memory:` 注入做隔离测试；生产用 `from_global()` 打开同一 app.db。
//! 数据来源是 ego-lite 抓取的 `ozon_attributes_all_ru.json` + `ozon_names_ru.json` + `ozon_leaves.json`。

use std::sync::{Arc, Mutex};

use rusqlite::{params, Connection};
use serde_json::Value;

use crate::application::category_name_matcher::{normalize_ru, stem_path, stem_ru};

#[cfg(test)]
#[path = "tests_ozon_category_repository.rs"]
mod tests_ozon_category_repository;

pub const CREATE_TABLE_SQL: &str = r#"
CREATE TABLE IF NOT EXISTS ozon_categories (
  cid TEXT PRIMARY KEY,
  type_id TEXT DEFAULT '',
  type_ids_json TEXT DEFAULT '[]',
  name_ru TEXT DEFAULT '',
  path_ru TEXT DEFAULT '',
  name_zh TEXT DEFAULT '',
  path_zh TEXT DEFAULT '',
  name_stem TEXT DEFAULT '',
  path_stem TEXT DEFAULT '',
  attribute_count INTEGER DEFAULT 0,
  attributes_json TEXT DEFAULT '[]',
  source TEXT DEFAULT '',
  fetched_at TEXT DEFAULT '',
  updated_at TEXT DEFAULT ''
);
CREATE INDEX IF NOT EXISTS idx_ozon_categories_name_stem ON ozon_categories(name_stem);
CREATE INDEX IF NOT EXISTS idx_ozon_categories_type_id ON ozon_categories(type_id);
CREATE TABLE IF NOT EXISTS ozon_category_match_cache (
  query_norm TEXT PRIMARY KEY,
  site_id TEXT DEFAULT '',
  query_name TEXT DEFAULT '',
  query_path TEXT DEFAULT '',
  cid TEXT DEFAULT '',
  type_id TEXT DEFAULT '',
  score REAL DEFAULT 0,
  method TEXT DEFAULT '',
  candidates_json TEXT DEFAULT '[]',
  manual_confirmed INTEGER DEFAULT 0,
  created_at TEXT DEFAULT '',
  updated_at TEXT DEFAULT ''
);
CREATE INDEX IF NOT EXISTS idx_ocmc_cid ON ozon_category_match_cache(cid);
CREATE TABLE IF NOT EXISTS ozon_attribute_sync_state (
  id INTEGER PRIMARY KEY CHECK (id = 1),
  status TEXT DEFAULT 'idle',
  phase TEXT DEFAULT '',
  source_file TEXT DEFAULT '',
  next_index INTEGER DEFAULT 0,
  processed INTEGER DEFAULT 0,
  ok_count INTEGER DEFAULT 0,
  fail_count INTEGER DEFAULT 0,
  total INTEGER DEFAULT 0,
  last_error TEXT DEFAULT '',
  started_at TEXT DEFAULT '',
  updated_at TEXT DEFAULT ''
);
INSERT OR IGNORE INTO ozon_attribute_sync_state(id) VALUES (1);
"#;

/// 一行 `ozon_categories`（写入侧类型）。
#[derive(Debug, Clone)]
pub struct OzonCategoryRow {
    pub cid: String,
    pub type_id: String,
    pub type_ids_json: String,
    pub name_ru: String,
    pub path_ru: String,
    pub name_zh: String,
    pub path_zh: String,
    pub attribute_count: i64,
    pub attributes_json: String,
    pub source: String,
}

impl OzonCategoryRow {
    /// 由原始字段构造并计算 name_stem/path_stem。
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        cid: String,
        type_id: String,
        type_ids: &[i64],
        name_ru: String,
        path_ru: String,
        name_zh: String,
        path_zh: String,
        attribute_count: i64,
        attributes_json: String,
        source: String,
    ) -> Self {
        Self {
            cid,
            type_id,
            type_ids_json: serde_json::to_string(type_ids).unwrap_or_else(|_| "[]".to_string()),
            name_ru,
            path_ru,
            name_zh,
            path_zh,
            attribute_count,
            attributes_json,
            source,
        }
    }

    fn stems(&self) -> (String, String) {
        (
            stem_ru(&normalize_ru(&self.name_ru)),
            stem_path(&self.path_ru),
        )
    }
}

#[derive(Clone)]
pub struct OzonCategoryRepository {
    db: Arc<Mutex<Connection>>,
}

impl OzonCategoryRepository {
    pub fn new(db: Arc<Mutex<Connection>>) -> Self {
        Self { db }
    }

    /// 生产构造：确保全局 schema 后打开同一 app.db 的独立连接。
    pub fn from_global() -> Self {
        let _ = crate::db::db();
        let path = crate::db::data_dir().join("app.db");
        let conn = Connection::open(&path).expect("open sqlite for ozon category repo");
        let _ = conn.execute_batch(CREATE_TABLE_SQL);
        Self::new(Arc::new(Mutex::new(conn)))
    }

    pub fn db_handle(&self) -> Arc<Mutex<Connection>> {
        self.db.clone()
    }

    /// 内存库构造（测试用）。
    #[cfg(test)]
    pub fn in_memory() -> Self {
        let conn = Connection::open_in_memory().expect("in-memory sqlite");
        conn.execute_batch(CREATE_TABLE_SQL).expect("create tables");
        Self::new(Arc::new(Mutex::new(conn)))
    }

    /// 批量 upsert（事务）。返回写入行数。
    pub fn upsert_batch(&self, rows: &[OzonCategoryRow]) -> Result<usize, String> {
        let mut conn = self.db.lock().map_err(|e| format!("mutex poisoned: {e}"))?;
        let now = crate::application::now_str();
        let tx = conn.transaction().map_err(|e| format!("begin tx: {e}"))?;
        let mut count = 0usize;
        {
            let mut stmt = tx
                .prepare(
                    "INSERT INTO ozon_categories \
                     (cid, type_id, type_ids_json, name_ru, path_ru, name_zh, path_zh, \
                      name_stem, path_stem, attribute_count, attributes_json, source, \
                      fetched_at, updated_at) \
                     VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14) \
                     ON CONFLICT(cid) DO UPDATE SET \
                       type_id=excluded.type_id, type_ids_json=excluded.type_ids_json, \
                       name_ru=excluded.name_ru, path_ru=excluded.path_ru, \
                       name_zh=excluded.name_zh, path_zh=excluded.path_zh, \
                       name_stem=excluded.name_stem, path_stem=excluded.path_stem, \
                       attribute_count=excluded.attribute_count, \
                       attributes_json=excluded.attributes_json, source=excluded.source, \
                       fetched_at=excluded.fetched_at, updated_at=excluded.updated_at",
                )
                .map_err(|e| format!("prepare: {e}"))?;
            for r in rows {
                let (name_stem, path_stem) = r.stems();
                stmt.execute(params![
                    r.cid,
                    r.type_id,
                    r.type_ids_json,
                    r.name_ru,
                    r.path_ru,
                    r.name_zh,
                    r.path_zh,
                    name_stem,
                    path_stem,
                    r.attribute_count,
                    r.attributes_json,
                    r.source,
                    now,
                    now,
                ])
                .map_err(|e| format!("execute cid={}: {e}", r.cid))?;
                count += 1;
            }
        }
        tx.commit().map_err(|e| format!("commit: {e}"))?;
        Ok(count)
    }

    /// 按 cid 取属性库行（Value 形态，供映射服务读取 attributes_json）。
    pub fn find_by_cid(&self, cid: &str) -> Result<Option<Value>, String> {
        let conn = self.db.lock().map_err(|e| format!("mutex poisoned: {e}"))?;
        let mut stmt = conn
            .prepare(
                "SELECT cid, type_id, type_ids_json, name_ru, path_ru, name_zh, path_zh, \
                 name_stem, path_stem, attribute_count, attributes_json, source \
                 FROM ozon_categories WHERE cid=?1",
            )
            .map_err(|e| format!("prepare: {e}"))?;
        let mut rows = stmt
            .query_map(params![cid], Self::row_to_value)
            .map_err(|e| format!("query: {e}"))?;
        match rows.next() {
            Some(v) => v.map(Some).map_err(|e| format!("map: {e}")),
            None => Ok(None),
        }
    }

    /// 取所有用于类目名匹配的行（Value 形态，含 stems/type_ids_json）。
    pub fn all_for_match(&self) -> Result<Vec<Value>, String> {
        let conn = self.db.lock().map_err(|e| format!("mutex poisoned: {e}"))?;
        let mut stmt = conn
            .prepare(
                "SELECT cid, type_id, type_ids_json, name_ru, path_ru, name_zh, path_zh, \
                 name_stem, path_stem, attribute_count, attributes_json, source \
                 FROM ozon_categories WHERE name_stem != ''",
            )
            .map_err(|e| format!("prepare: {e}"))?;
        let rows = stmt
            .query_map([], Self::row_to_value)
            .map_err(|e| format!("query: {e}"))?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r.map_err(|e| format!("map: {e}"))?);
        }
        Ok(out)
    }

    fn row_to_value(row: &rusqlite::Row<'_>) -> rusqlite::Result<Value> {
        Ok(serde_json::json!({
            "cid": row.get::<_, String>(0)?,
            "type_id": row.get::<_, String>(1)?,
            "type_ids_json": row.get::<_, String>(2)?,
            "name_ru": row.get::<_, String>(3)?,
            "path_ru": row.get::<_, String>(4)?,
            "name_zh": row.get::<_, String>(5)?,
            "path_zh": row.get::<_, String>(6)?,
            "name_stem": row.get::<_, String>(7)?,
            "path_stem": row.get::<_, String>(8)?,
            "attribute_count": row.get::<_, i64>(9)?,
            "attributes_json": row.get::<_, String>(10)?,
            "source": row.get::<_, String>(11)?,
        }))
    }

    /// 列出全部 cid（供在线同步时按库内类目抓属性，不依赖本地文件）。
    pub fn all_cids(&self) -> Result<Vec<String>, String> {
        let conn = self.db.lock().map_err(|e| format!("mutex poisoned: {e}"))?;
        let mut stmt = conn
            .prepare("SELECT cid FROM ozon_categories ORDER BY cid")
            .map_err(|e| format!("prepare: {e}"))?;
        let rows = stmt
            .query_map([], |r| r.get::<_, String>(0))
            .map_err(|e| format!("query: {e}"))?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r.map_err(|e| format!("map: {e}"))?);
        }
        Ok(out)
    }

    /// 统计：总行数 / 属性总数 / 覆盖行数。
    pub fn stats(&self) -> Result<(i64, i64, i64), String> {
        let conn = self.db.lock().map_err(|e| format!("mutex poisoned: {e}"))?;
        let (rows, attrs, covered): (i64, i64, i64) = conn
            .query_row(
                "SELECT COUNT(*), COALESCE(SUM(attribute_count),0), \
                 COALESCE(SUM(CASE WHEN attribute_count>0 THEN 1 ELSE 0 END),0) \
                 FROM ozon_categories",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .map_err(|e| format!("stats: {e}"))?;
        Ok((rows, attrs, covered))
    }

    // ---------- 匹配缓存 ----------

    /// 读匹配缓存。命中且 `manual_confirmed=1` 时由调用方直通。
    pub fn cache_get(&self, query_norm: &str) -> Result<Option<Value>, String> {
        let conn = self.db.lock().map_err(|e| format!("mutex poisoned: {e}"))?;
        let mut stmt = conn
            .prepare(
                "SELECT query_norm, site_id, query_name, query_path, cid, type_id, score, \
                 method, candidates_json, manual_confirmed \
                 FROM ozon_category_match_cache WHERE query_norm=?1",
            )
            .map_err(|e| format!("prepare: {e}"))?;
        let mut rows = stmt
            .query_map(params![query_norm], |r| {
                Ok(serde_json::json!({
                    "query_norm": r.get::<_,String>(0)?,
                    "site_id": r.get::<_,String>(1)?,
                    "query_name": r.get::<_,String>(2)?,
                    "query_path": r.get::<_,String>(3)?,
                    "cid": r.get::<_,String>(4)?,
                    "type_id": r.get::<_,String>(5)?,
                    "score": r.get::<_,f64>(6)?,
                    "method": r.get::<_,String>(7)?,
                    "candidates_json": r.get::<_,String>(8)?,
                    "manual_confirmed": r.get::<_,i64>(9)?,
                }))
            })
            .map_err(|e| format!("query: {e}"))?;
        match rows.next() {
            Some(v) => v.map(Some).map_err(|e| format!("map: {e}")),
            None => Ok(None),
        }
    }

    /// 写匹配缓存。
    #[allow(clippy::too_many_arguments)]
    pub fn cache_put(
        &self,
        query_norm: &str,
        site_id: &str,
        query_name: &str,
        query_path: &str,
        cid: &str,
        type_id: &str,
        score: f64,
        method: &str,
        candidates_json: &str,
        manual_confirmed: i64,
    ) -> Result<(), String> {
        let conn = self.db.lock().map_err(|e| format!("mutex poisoned: {e}"))?;
        let now = crate::application::now_str();
        conn.execute(
            "INSERT INTO ozon_category_match_cache \
             (query_norm, site_id, query_name, query_path, cid, type_id, score, method, \
              candidates_json, manual_confirmed, created_at, updated_at) \
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?11) \
             ON CONFLICT(query_norm) DO UPDATE SET \
               site_id=excluded.site_id, cid=excluded.cid, type_id=excluded.type_id, \
               score=excluded.score, method=excluded.method, \
               candidates_json=excluded.candidates_json, \
               manual_confirmed=excluded.manual_confirmed, updated_at=excluded.updated_at",
            params![
                query_norm,
                site_id,
                query_name,
                query_path,
                cid,
                type_id,
                score,
                method,
                candidates_json,
                manual_confirmed,
                now
            ],
        )
        .map_err(|e| format!("cache_put: {e}"))?;
        Ok(())
    }
}
