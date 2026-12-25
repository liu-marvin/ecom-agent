//! Ozon 类目目录 Repository：统一表 `ozon_category_catalog` 的读写。
//!
//! # 为什么是新表
//!
//! 旧设计有两张结构不同的表，编辑页与设置页各读一张，导致「手动选择类目加载不出」
//! 「手动填 ID 报类目未找到」「俄语类目匹配候选缺失」三个问题（详见 issue 排查记录）。
//!
//! 新表把两个数据源（Seller API / Cookie 登录态）收敛到同一结构，仅 `source` 字段区分。
//!
//! # 分列 upsert：根治覆盖 bug
//!
//! 旧 `ozon_categories` 的 upsert 是 `ON CONFLICT DO UPDATE SET` 全字段覆盖，
//! 而属性抓取阶段只带属性字段、把类目名/路径/type_id 传空串，于是**抓一次属性就把
//! 类目名清空**（实测 3158 行被清掉 3138 行）。
//!
//! 本 Repository 拆成两个写方法，各自只写自己负责的列：
//! - [`Self::upsert_tree_fields`]：只写树字段，**绝不碰** `attributes_json`
//! - [`Self::upsert_attribute_fields`]：只写属性字段，**绝不碰**树字段
//!
//! 不再依赖「调用方别传空串」这种约定。

use std::sync::{Arc, Mutex};

use rusqlite::{params, Connection};
use serde_json::{json, Value};

use crate::application::ozon_catalog::model::CatalogNode;

/// 建表 DDL（生产幂等创建 + 测试 `:memory:` 初始化共用）。
pub const CREATE_TABLE_SQL: &str = r#"
CREATE TABLE IF NOT EXISTS ozon_category_catalog (
  description_category_id INTEGER NOT NULL,
  type_id INTEGER NOT NULL DEFAULT 0,
  parent_category_id INTEGER NOT NULL DEFAULT 0,
  depth INTEGER NOT NULL DEFAULT 0,
  is_leaf INTEGER NOT NULL DEFAULT 0,
  disabled INTEGER NOT NULL DEFAULT 0,
  name_ru TEXT NOT NULL DEFAULT '',
  name_zh TEXT NOT NULL DEFAULT '',
  path_ru TEXT NOT NULL DEFAULT '',
  path_zh TEXT NOT NULL DEFAULT '',
  attribute_count INTEGER NOT NULL DEFAULT 0,
  attributes_json TEXT NOT NULL DEFAULT '[]',
  attrs_synced_at TEXT NOT NULL DEFAULT '',
  source TEXT NOT NULL DEFAULT '',
  tree_synced_at TEXT NOT NULL DEFAULT '',
  updated_at TEXT NOT NULL DEFAULT '',
  PRIMARY KEY (description_category_id, type_id)
);
CREATE INDEX IF NOT EXISTS idx_catalog_parent ON ozon_category_catalog(parent_category_id);
CREATE INDEX IF NOT EXISTS idx_catalog_type ON ozon_category_catalog(type_id);
CREATE INDEX IF NOT EXISTS idx_catalog_name_ru ON ozon_category_catalog(name_ru);
CREATE INDEX IF NOT EXISTS idx_catalog_name_zh ON ozon_category_catalog(name_zh);
CREATE INDEX IF NOT EXISTS idx_catalog_source ON ozon_category_catalog(source);
"#;

/// 同步状态表：支持断点续传 + 设置页进度展示。
pub const CREATE_STATE_TABLE_SQL: &str = r#"
CREATE TABLE IF NOT EXISTS ozon_catalog_sync_state (
  id INTEGER PRIMARY KEY CHECK (id = 1),
  status TEXT NOT NULL DEFAULT 'idle',
  source TEXT NOT NULL DEFAULT '',
  phase TEXT NOT NULL DEFAULT '',
  total INTEGER NOT NULL DEFAULT 0,
  processed INTEGER NOT NULL DEFAULT 0,
  tree_nodes INTEGER NOT NULL DEFAULT 0,
  attrs_ok INTEGER NOT NULL DEFAULT 0,
  attrs_fail INTEGER NOT NULL DEFAULT 0,
  last_error TEXT NOT NULL DEFAULT '',
  started_at TEXT NOT NULL DEFAULT '',
  updated_at TEXT NOT NULL DEFAULT ''
);
INSERT OR IGNORE INTO ozon_catalog_sync_state(id) VALUES (1);
"#;

/// 一行目录数据（读侧）。
#[derive(Debug, Clone, Default)]
pub struct CatalogRow {
    pub description_category_id: i64,
    pub type_id: i64,
    pub parent_category_id: i64,
    pub depth: i32,
    pub is_leaf: bool,
    pub disabled: bool,
    pub name_ru: String,
    pub name_zh: String,
    pub path_ru: String,
    pub path_zh: String,
    pub attribute_count: i64,
    pub attributes_json: String,
    pub source: String,
}

impl CatalogRow {
    /// 转为 [`CatalogNode`]（丢掉属性字段）。
    pub fn to_node(&self) -> CatalogNode {
        CatalogNode {
            description_category_id: self.description_category_id,
            type_id: self.type_id,
            parent_category_id: self.parent_category_id,
            depth: self.depth,
            is_leaf: self.is_leaf,
            disabled: self.disabled,
            name_ru: self.name_ru.clone(),
            name_zh: self.name_zh.clone(),
            path_ru: self.path_ru.clone(),
            path_zh: self.path_zh.clone(),
            source: self.source.clone(),
        }
    }

    /// 序列化为前端节点 JSON（含按语言算好的 display_name）。
    pub fn to_api_value(&self, lang: &str, children_count: i64) -> Value {
        let node = self.to_node();
        json!({
            "description_category_id": self.description_category_id,
            "type_id": self.type_id,
            "parent_category_id": self.parent_category_id,
            "depth": self.depth,
            "is_leaf": self.is_leaf,
            "disabled": self.disabled,
            "category_name": self.name_ru,
            "category_name_zh": self.name_zh,
            "path_ru": self.path_ru,
            "path_zh": self.path_zh,
            "display_name": node.display_name(lang),
            "display_path": node.display_path(lang),
            "has_children": children_count > 0,
            "children_count": children_count,
            "attribute_count": self.attribute_count,
            "source": self.source,
        })
    }
}

/// Clone：`Arc<Mutex<Connection>>` 共享同一连接。
#[derive(Clone)]
pub struct OzonCategoryCatalogRepository {
    db: Arc<Mutex<Connection>>,
}

impl OzonCategoryCatalogRepository {
    /// 注入连接（测试用 `:memory:`，生产用文件连接）。
    pub fn new(db: Arc<Mutex<Connection>>) -> Self {
        Self { db }
    }

    /// 生产构造：确保全局 schema 后打开同一 app.db 的独立连接。
    pub fn from_global() -> Self {
        let _ = crate::db::db();
        let path = crate::db::data_dir().join("app.db");
        let conn = Connection::open(&path).expect("open sqlite for ozon catalog repo");
        let _ = conn.execute_batch(CREATE_TABLE_SQL);
        let _ = conn.execute_batch(CREATE_STATE_TABLE_SQL);
        Self::new(Arc::new(Mutex::new(conn)))
    }

    /// 内存库构造（测试用）。
    #[cfg(test)]
    pub fn in_memory() -> Self {
        let conn = Connection::open_in_memory().expect("in-memory sqlite");
        conn.execute_batch(CREATE_TABLE_SQL)
            .expect("create catalog table");
        conn.execute_batch(CREATE_STATE_TABLE_SQL)
            .expect("create state table");
        Self::new(Arc::new(Mutex::new(conn)))
    }

    /// 返回内部连接 Arc（供 spawn_blocking 场景）。
    pub fn db_handle(&self) -> Arc<Mutex<Connection>> {
        self.db.clone()
    }

    fn lock(&self) -> Result<std::sync::MutexGuard<'_, Connection>, String> {
        self.db.lock().map_err(|e| format!("mutex poisoned: {e}"))
    }

    // ─────────────────────── 写：树字段 ───────────────────────

    /// 清空整张类目目录表，返回删除行数。
    ///
    /// 供 `reset` 全量重抓使用：旧行（尤其 type_id 已被覆盖 bug 清空的暂存行）
    /// 会与新拉取的树结构混在一起，必须先清干净才能「从 0 开始」。
    ///
    /// **不可逆**：调用方应先确认用户意图（设置页需二次确认）。
    pub fn truncate(&self) -> Result<usize, String> {
        let conn = self.lock()?;
        let n = conn
            .execute("DELETE FROM ozon_category_catalog", [])
            .map_err(|e| format!("truncate: {e}"))?;
        Ok(n)
    }

    /// 批量 upsert **树字段**（事务）。**绝不覆盖** `attributes_json` / `attribute_count`。
    ///
    /// 这是根治旧表覆盖 bug 的关键：属性抓取与类目树同步各写各的列，互不干扰。
    pub fn upsert_tree_fields(&self, nodes: &[CatalogNode]) -> Result<usize, String> {
        if nodes.is_empty() {
            return Ok(0);
        }
        let mut conn = self.lock()?;
        let now = crate::application::now_str();
        let tx = conn.transaction().map_err(|e| format!("begin tx: {e}"))?;
        let mut count = 0usize;
        {
            let mut stmt = tx
                .prepare(
                    "INSERT INTO ozon_category_catalog \
                     (description_category_id, type_id, parent_category_id, depth, is_leaf, \
                      disabled, name_ru, name_zh, path_ru, path_zh, source, tree_synced_at, updated_at) \
                     VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?12) \
                     ON CONFLICT(description_category_id, type_id) DO UPDATE SET \
                       parent_category_id=excluded.parent_category_id, \
                       depth=excluded.depth, \
                       is_leaf=excluded.is_leaf, \
                       disabled=excluded.disabled, \
                       name_ru=CASE WHEN excluded.name_ru!='' THEN excluded.name_ru ELSE ozon_category_catalog.name_ru END, \
                       name_zh=CASE WHEN excluded.name_zh!='' THEN excluded.name_zh ELSE ozon_category_catalog.name_zh END, \
                       path_ru=CASE WHEN excluded.path_ru!='' THEN excluded.path_ru ELSE ozon_category_catalog.path_ru END, \
                       path_zh=CASE WHEN excluded.path_zh!='' THEN excluded.path_zh ELSE ozon_category_catalog.path_zh END, \
                       source=excluded.source, \
                       tree_synced_at=excluded.tree_synced_at, \
                       updated_at=excluded.updated_at",
                )
                .map_err(|e| format!("prepare tree upsert: {e}"))?;
            for n in nodes {
                stmt.execute(params![
                    n.description_category_id,
                    n.type_id,
                    n.parent_category_id,
                    n.depth,
                    i32::from(n.is_leaf),
                    i32::from(n.disabled),
                    n.name_ru,
                    n.name_zh,
                    n.path_ru,
                    n.path_zh,
                    n.source,
                    now,
                ])
                .map_err(|e| {
                    format!(
                        "execute tree upsert cid={} tid={}: {e}",
                        n.description_category_id, n.type_id
                    )
                })?;
                count += 1;
            }
        }
        tx.commit().map_err(|e| format!("commit tree: {e}"))?;
        Ok(count)
    }

    // ─────────────────────── 写：属性字段 ───────────────────────

    /// 批量 upsert **属性字段**（事务）。**绝不覆盖**树字段（类目名/路径/父子关系）。
    ///
    /// `attrs` 每项为 `(description_category_id, type_id, attributes_json, attribute_count)`。
    /// 属性为空数组时跳过，避免用空属性覆盖已有数据。
    pub fn upsert_attribute_fields(
        &self,
        attrs: &[(i64, i64, String, i64)],
    ) -> Result<usize, String> {
        if attrs.is_empty() {
            return Ok(0);
        }
        let mut conn = self.lock()?;
        let now = crate::application::now_str();
        let tx = conn.transaction().map_err(|e| format!("begin tx: {e}"))?;
        let mut count = 0usize;
        {
            let mut stmt = tx
                .prepare(
                    "INSERT INTO ozon_category_catalog \
                     (description_category_id, type_id, attributes_json, attribute_count, \
                      attrs_synced_at, updated_at) \
                     VALUES (?1,?2,?3,?4,?5,?5) \
                     ON CONFLICT(description_category_id, type_id) DO UPDATE SET \
                       attributes_json=excluded.attributes_json, \
                       attribute_count=excluded.attribute_count, \
                       attrs_synced_at=excluded.attrs_synced_at, \
                       updated_at=excluded.updated_at",
                )
                .map_err(|e| format!("prepare attr upsert: {e}"))?;
            for (cid, tid, json_str, attr_count) in attrs {
                // 空属性不覆盖：抓取失败/无权限时返回空数组，写进去会抹掉已有属性。
                if *attr_count <= 0 || json_str.trim() == "[]" {
                    continue;
                }
                stmt.execute(params![cid, tid, json_str, attr_count, now])
                    .map_err(|e| format!("execute attr upsert cid={cid} tid={tid}: {e}"))?;
                count += 1;
            }
        }
        tx.commit().map_err(|e| format!("commit attrs: {e}"))?;
        Ok(count)
    }

    // ─────────────────────── 读 ───────────────────────

    fn row_mapper(row: &rusqlite::Row<'_>) -> rusqlite::Result<CatalogRow> {
        Ok(CatalogRow {
            description_category_id: row.get(0)?,
            type_id: row.get(1)?,
            parent_category_id: row.get(2)?,
            depth: row.get(3)?,
            is_leaf: row.get::<_, i32>(4)? != 0,
            disabled: row.get::<_, i32>(5)? != 0,
            name_ru: row.get(6)?,
            name_zh: row.get(7)?,
            path_ru: row.get(8)?,
            path_zh: row.get(9)?,
            attribute_count: row.get(10)?,
            attributes_json: row.get(11)?,
            source: row.get(12)?,
        })
    }

    const SELECT_COLS: &'static str =
        "description_category_id, type_id, parent_category_id, depth, \
         is_leaf, disabled, name_ru, name_zh, path_ru, path_zh, attribute_count, \
         attributes_json, source";

    /// 按复合主键精确查询。
    pub fn find(&self, cid: i64, type_id: i64) -> Result<Option<CatalogRow>, String> {
        let conn = self.lock()?;
        let sql = format!(
            "SELECT {} FROM ozon_category_catalog \
             WHERE description_category_id=?1 AND type_id=?2",
            Self::SELECT_COLS
        );
        let mut stmt = conn
            .prepare(&sql)
            .map_err(|e| format!("prepare find: {e}"))?;
        let mut rows = stmt
            .query_map(params![cid, type_id], Self::row_mapper)
            .map_err(|e| format!("query find: {e}"))?;
        match rows.next() {
            Some(r) => r.map(Some).map_err(|e| format!("map find: {e}")),
            None => Ok(None),
        }
    }

    /// 按 cid 查询全部 type_id 行（一个 cid 可挂多个 type_id）。
    pub fn find_by_cid(&self, cid: i64) -> Result<Vec<CatalogRow>, String> {
        let conn = self.lock()?;
        let sql = format!(
            "SELECT {} FROM ozon_category_catalog \
             WHERE description_category_id=?1 ORDER BY type_id ASC",
            Self::SELECT_COLS
        );
        let mut stmt = conn
            .prepare(&sql)
            .map_err(|e| format!("prepare find_by_cid: {e}"))?;
        let rows = stmt
            .query_map(params![cid], Self::row_mapper)
            .map_err(|e| format!("query find_by_cid: {e}"))?;
        Ok(rows.filter_map(|r| r.ok()).collect())
    }

    /// 按 type_id 反查（兼容旧 `find_by_type_id`，type_id 在新表中不再是主键）。
    pub fn find_by_type_id(&self, type_id: i64) -> Result<Vec<CatalogRow>, String> {
        let conn = self.lock()?;
        let sql = format!(
            "SELECT {} FROM ozon_category_catalog WHERE type_id=?1",
            Self::SELECT_COLS
        );
        let mut stmt = conn
            .prepare(&sql)
            .map_err(|e| format!("prepare find_by_type_id: {e}"))?;
        let rows = stmt
            .query_map(params![type_id], Self::row_mapper)
            .map_err(|e| format!("query find_by_type_id: {e}"))?;
        Ok(rows.filter_map(|r| r.ok()).collect())
    }

    /// 取某父节点下的直接子节点（树形懒加载）。
    ///
    /// `parent_id = 0` 返回顶层节点。
    pub fn get_children(&self, parent_id: i64) -> Result<Vec<CatalogRow>, String> {
        let conn = self.lock()?;
        let sql = format!(
            "SELECT {} FROM ozon_category_catalog WHERE parent_category_id=?1 \
             ORDER BY is_leaf ASC, name_ru ASC, type_id ASC",
            Self::SELECT_COLS
        );
        let mut stmt = conn
            .prepare(&sql)
            .map_err(|e| format!("prepare get_children: {e}"))?;
        let rows = stmt
            .query_map(params![parent_id], Self::row_mapper)
            .map_err(|e| format!("query get_children: {e}"))?;
        Ok(rows.filter_map(|r| r.ok()).collect())
    }

    /// 统计某节点的直接子节点数（前端 children_count 角标）。
    pub fn count_children(&self, parent_id: i64) -> Result<i64, String> {
        let conn = self.lock()?;
        conn.query_row(
            "SELECT COUNT(*) FROM ozon_category_catalog WHERE parent_category_id=?1",
            params![parent_id],
            |r| r.get::<_, i64>(0),
        )
        .map_err(|e| format!("count_children: {e}"))
    }

    /// 全局模糊搜索（匹配俄文名/中文名/俄文路径/中文路径），叶子优先。
    pub fn search(&self, query: &str, limit: u32) -> Result<Vec<CatalogRow>, String> {
        let keyword = query.trim();
        if keyword.is_empty() {
            return Ok(Vec::new());
        }
        let conn = self.lock()?;
        let pattern = format!("%{keyword}%");
        let sql = format!(
            "SELECT {} FROM ozon_category_catalog \
             WHERE name_ru LIKE ?1 OR name_zh LIKE ?1 OR path_ru LIKE ?1 OR path_zh LIKE ?1 \
             ORDER BY is_leaf DESC, attribute_count DESC, description_category_id ASC LIMIT ?2",
            Self::SELECT_COLS
        );
        let mut stmt = conn
            .prepare(&sql)
            .map_err(|e| format!("prepare search: {e}"))?;
        let rows = stmt
            .query_map(params![pattern, i64::from(limit)], Self::row_mapper)
            .map_err(|e| format!("query search: {e}"))?;
        Ok(rows.filter_map(|r| r.ok()).collect())
    }

    /// 取全部可挂商品的叶子（`type_id > 0`），供类目名匹配与 AI 推荐候选预筛。
    ///
    /// 可选 `source` 过滤；`None` 表示不过滤。
    pub fn all_leaves(&self, source: Option<&str>) -> Result<Vec<CatalogRow>, String> {
        let conn = self.lock()?;
        let sql = match source {
            Some(_) => format!(
                "SELECT {} FROM ozon_category_catalog WHERE type_id>0 AND source=?1 \
                 ORDER BY description_category_id ASC, type_id ASC",
                Self::SELECT_COLS
            ),
            None => format!(
                "SELECT {} FROM ozon_category_catalog WHERE type_id>0 \
                 ORDER BY description_category_id ASC, type_id ASC",
                Self::SELECT_COLS
            ),
        };
        let mut stmt = conn
            .prepare(&sql)
            .map_err(|e| format!("prepare all_leaves: {e}"))?;
        let rows = match source {
            Some(s) => stmt
                .query_map(params![s], Self::row_mapper)
                .map_err(|e| format!("query all_leaves: {e}"))?,
            None => stmt
                .query_map([], Self::row_mapper)
                .map_err(|e| format!("query all_leaves: {e}"))?,
        };
        Ok(rows.filter_map(|r| r.ok()).collect())
    }

    /// 按 cid 取该类目下的全部 type_id（升序），供 resolve_leaf_type_id 使用。
    pub fn type_ids_of(&self, cid: i64) -> Result<Vec<i64>, String> {
        let conn = self.lock()?;
        let mut stmt = conn
            .prepare(
                "SELECT type_id FROM ozon_category_catalog \
                 WHERE description_category_id=?1 AND type_id>0 ORDER BY type_id ASC",
            )
            .map_err(|e| format!("prepare type_ids_of: {e}"))?;
        let rows = stmt
            .query_map(params![cid], |r| r.get::<_, i64>(0))
            .map_err(|e| format!("query type_ids_of: {e}"))?;
        Ok(rows.filter_map(|r| r.ok()).collect())
    }

    /// 取全部叶子并按 cid 聚合成匹配器所需的行形态。
    ///
    /// [`crate::application::category_name_matcher::recall_top`] 需要
    /// `{cid, name_stem, path_stem, name_ru, path_ru, type_ids_json}`。
    /// 新表是 `(cid, type_id)` 复合主键，同一 cid 的多个 type_id 是不同行，
    /// 这里按 cid 聚合成一行、`type_ids_json` 收集全部 type_id。
    ///
    /// 词干在此现算（新表不存 stem 列，避免同步时漏算导致候选消失）。
    pub fn all_for_match(&self) -> Result<Vec<Value>, String> {
        use crate::application::category_name_matcher::{normalize_ru, stem_path, stem_ru};
        use std::collections::BTreeMap;

        let leaves = self.all_leaves(None)?;
        // BTreeMap 保证 cid 顺序稳定，避免匹配结果随遍历顺序抖动。
        let mut grouped: BTreeMap<i64, (String, String, Vec<i64>)> = BTreeMap::new();
        for row in leaves {
            // 名称/路径为空的行无法参与匹配（旧表因覆盖 bug 大量此类行）。
            if row.name_ru.trim().is_empty() {
                continue;
            }
            let entry = grouped
                .entry(row.description_category_id)
                .or_insert_with(|| (row.name_ru.clone(), row.path_ru.clone(), Vec::new()));
            if !entry.2.contains(&row.type_id) {
                entry.2.push(row.type_id);
            }
        }

        Ok(grouped
            .into_iter()
            .map(|(cid, (name_ru, path_ru, mut type_ids))| {
                type_ids.sort_unstable();
                json!({
                    "cid": cid.to_string(),
                    "name_ru": name_ru,
                    "path_ru": path_ru,
                    "name_stem": stem_ru(&normalize_ru(&name_ru)),
                    "path_stem": stem_path(&path_ru),
                    "type_ids_json": serde_json::to_string(&type_ids)
                        .unwrap_or_else(|_| "[]".to_string()),
                })
            })
            .collect())
    }

    /// 取全部有迁移暂存属性的 cid（`type_id=0` 且 `attribute_count>0`）。
    ///
    /// 迁移 bin 把旧表属性落到 `(cid, 0)` 暂存行（type_id 已被覆盖 bug 清空），
    /// 树同步后由 [`crate::application::ozon_catalog::service::CatalogSyncService::backfill_staged_attributes`]
    /// 回填到真实 type_id 行。
    pub fn staged_cids(&self) -> Result<Vec<i64>, String> {
        let conn = self.lock()?;
        let mut stmt = conn
            .prepare(
                "SELECT DISTINCT description_category_id FROM ozon_category_catalog \
                 WHERE type_id=0 AND attribute_count>0 ORDER BY description_category_id ASC",
            )
            .map_err(|e| format!("prepare staged_cids: {e}"))?;
        let rows = stmt
            .query_map([], |r| r.get::<_, i64>(0))
            .map_err(|e| format!("query staged_cids: {e}"))?;
        Ok(rows.filter_map(|r| r.ok()).collect())
    }

    /// 统计：总行数 / 叶子数 / 已抓属性行数 / 属性总数。
    pub fn stats(&self) -> Result<(i64, i64, i64, i64), String> {
        let conn = self.lock()?;
        conn.query_row(
            "SELECT COUNT(*), \
                    COALESCE(SUM(CASE WHEN type_id>0 THEN 1 ELSE 0 END),0), \
                    COALESCE(SUM(CASE WHEN attribute_count>0 THEN 1 ELSE 0 END),0), \
                    COALESCE(SUM(attribute_count),0) \
             FROM ozon_category_catalog",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .map_err(|e| format!("stats: {e}"))
    }

    /// 按 source 统计行数。
    pub fn stats_by_source(&self) -> Result<Vec<(String, i64)>, String> {
        let conn = self.lock()?;
        let mut stmt = conn
            .prepare("SELECT source, COUNT(*) FROM ozon_category_catalog GROUP BY source")
            .map_err(|e| format!("prepare stats_by_source: {e}"))?;
        let rows = stmt
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))
            .map_err(|e| format!("query stats_by_source: {e}"))?;
        Ok(rows.filter_map(|r| r.ok()).collect())
    }

    // ─────────────────────── 同步状态 ───────────────────────

    /// 读同步状态。
    pub fn state_get(&self) -> Result<Value, String> {
        let conn = self.lock()?;
        conn.query_row(
            "SELECT status, source, phase, total, processed, tree_nodes, attrs_ok, attrs_fail, \
                    last_error, started_at, updated_at \
             FROM ozon_catalog_sync_state WHERE id=1",
            [],
            |r| {
                Ok(json!({
                    "status": r.get::<_, String>(0)?,
                    "source": r.get::<_, String>(1)?,
                    "phase": r.get::<_, String>(2)?,
                    "total": r.get::<_, i64>(3)?,
                    "processed": r.get::<_, i64>(4)?,
                    "tree_nodes": r.get::<_, i64>(5)?,
                    "attrs_ok": r.get::<_, i64>(6)?,
                    "attrs_fail": r.get::<_, i64>(7)?,
                    "last_error": r.get::<_, String>(8)?,
                    "started_at": r.get::<_, String>(9)?,
                    "updated_at": r.get::<_, String>(10)?,
                }))
            },
        )
        .map_err(|e| format!("state_get: {e}"))
    }

    /// 更新同步状态（只写非 None 的字段）。
    pub fn state_update(&self, patch: &Value) -> Result<(), String> {
        let conn = self.lock()?;
        let now = crate::application::now_str();
        let get_str = |k: &str| patch.get(k).and_then(|v| v.as_str()).map(str::to_string);
        let get_i64 = |k: &str| patch.get(k).and_then(|v| v.as_i64());

        // 逐字段 COALESCE：未传的字段保持原值。
        conn.execute(
            "UPDATE ozon_catalog_sync_state SET \
               status=COALESCE(?1, status), \
               source=COALESCE(?2, source), \
               phase=COALESCE(?3, phase), \
               total=COALESCE(?4, total), \
               processed=COALESCE(?5, processed), \
               tree_nodes=COALESCE(?6, tree_nodes), \
               attrs_ok=COALESCE(?7, attrs_ok), \
               attrs_fail=COALESCE(?8, attrs_fail), \
               last_error=COALESCE(?9, last_error), \
               started_at=COALESCE(?10, started_at), \
               updated_at=?11 \
             WHERE id=1",
            params![
                get_str("status"),
                get_str("source"),
                get_str("phase"),
                get_i64("total"),
                get_i64("processed"),
                get_i64("tree_nodes"),
                get_i64("attrs_ok"),
                get_i64("attrs_fail"),
                get_str("last_error"),
                get_str("started_at"),
                now,
            ],
        )
        .map_err(|e| format!("state_update: {e}"))?;
        Ok(())
    }
}

#[cfg(test)]
#[path = "tests_ozon_category_catalog_repository.rs"]
mod tests_ozon_category_catalog_repository;
