//! run 存储抽象与两个实现：
//! - [`SqliteOptimizeRunStore`]：生产实现，写 `ai_listing_optimization_runs` 表；
//! - [`MemoryOptimizeRunStore`]：单测实现，不触库。
//! 抽 trait 的唯一目的是**让 4 段编排可以在没有 SQLite 的情况下被单测覆盖**。

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use rusqlite::{params, Connection, Row};
use serde_json::{json, Value};

use crate::application::now_str;
use crate::db::{db, data_dir};

use super::db_util::to_json_text;
use super::model::{ListingOptimizeRun, CREATE_TABLE_SQL};

/// run 存储抽象。
///
/// 抽 trait 的唯一目的是**让 4 段编排可以在没有 SQLite 的情况下被单测覆盖**
/// （见测试里的 `MemoryOptimizeRunStore`）。生产实现是 [`SqliteOptimizeRunStore`]。
#[async_trait]
pub trait OptimizeRunStore: Send + Sync {
    /// 写入/覆盖 run 头（4 段全 pending）。
    async fn create(&self, run: &ListingOptimizeRun) -> Result<(), String>;
    /// 落某段结果。`stage` ∈ {vision, category, attributes, params}。
    async fn save_stage(
        &self,
        run_id: &str,
        stage: &str,
        status: &str,
        output: &Value,
        error: &str,
    ) -> Result<(), String>;
    /// 标记 run 编排完成（写 finished_at）。
    async fn save_finished(&self, run_id: &str, finished_at: &str) -> Result<(), String>;
    /// 按 run_id 读回。
    async fn load(&self, run_id: &str) -> Result<Option<ListingOptimizeRun>, String>;
    /// 按 draft_id 读回（force_rerun 检查用，取最新一条）。
    async fn load_by_draft(&self, draft_id: i64) -> Result<Option<ListingOptimizeRun>, String>;
}

/// 生产实现：写 `ai_listing_optimization_runs` 表。
///
/// 持有独立的 `Arc<Mutex<Connection>>`（同 P1 `OzonDescriptionCategoryRepository` 模式），
/// 支持 `:memory:` 注入测试；生产用 [`SqliteOptimizeRunStore::from_global`]。
pub struct SqliteOptimizeRunStore {
    db: Arc<Mutex<Connection>>,
}

impl SqliteOptimizeRunStore {
    /// 注入连接构造（测试用 :memory:）。
    pub fn new(db: Arc<Mutex<Connection>>) -> Self {
        Self { db }
    }

    /// 生产环境构造：先确保全局 schema 初始化，再打开指向同一数据库文件的独立连接。
    pub fn from_global() -> Self {
        let _ = db();
        let path = data_dir().join("app.db");
        let conn = Connection::open(&path).expect("open sqlite for listing optimize run store");
        let _ = conn.execute_batch(CREATE_TABLE_SQL);
        Self::new(Arc::new(Mutex::new(conn)))
    }

    fn db_handle(&self) -> Arc<Mutex<Connection>> {
        self.db.clone()
    }

    /// 把某段的 set_clause 与值绑定应用到 DB（spawn_blocking 隔离阻塞 I/O）。
    async fn update_stage_columns(
        &self,
        set_clause: &str,
        run_id: &str,
        status: &str,
        output_text: &str,
        error: &str,
    ) -> Result<(), String> {
        let db = self.db_handle();
        let sql = format!(
            "UPDATE ai_listing_optimization_runs SET {}, updated_at = ? WHERE run_id = ?",
            set_clause
        );
        let params = vec![
            json!(status),
            json!(output_text),
            json!(error),
            json!(now_str()),
            json!(run_id),
        ];
        tokio::task::spawn_blocking(move || {
            let conn = db.lock().map_err(|e| format!("mutex poisoned: {}", e))?;
            execute_on_conn(&conn, &sql, &params)
        })
        .await
        .map_err(|e| e.to_string())?
    }
}

#[async_trait]
impl OptimizeRunStore for SqliteOptimizeRunStore {
    async fn create(&self, run: &ListingOptimizeRun) -> Result<(), String> {
        let db = self.db_handle();
        let run = run.clone();
        tokio::task::spawn_blocking(move || {
            let conn = db.lock().map_err(|e| format!("mutex poisoned: {}", e))?;
            let sql = "INSERT OR REPLACE INTO ai_listing_optimization_runs \
                 (run_id, product_id, draft_id, shop_id, trace_id, optimization_strategy, \
                  vision_status, vision_json, vision_error, \
                  category_status, category_output, category_error, \
                  attributes_status, attributes_output, attributes_error, \
                  params_status, params_output, params_error, \
                  complete_status, complete_output, complete_error, \
                  validate_status, validate_output, validate_error, \
                  created_at, updated_at, finished_at) \
                 VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)";
            let params = vec![
                json!(run.run_id),
                json!(run.product_id),
                json!(run.draft_id),
                json!(run.shop_id),
                json!(run.trace_id),
                json!(run.optimization_strategy),
                json!(run.vision_status),
                json!(to_json_text(&run.vision_json)),
                json!(run.vision_error),
                json!(run.category_status),
                json!(to_json_text(&run.category_output)),
                json!(run.category_error),
                json!(run.attributes_status),
                json!(to_json_text(&run.attributes_output)),
                json!(run.attributes_error),
                json!(run.params_status),
                json!(to_json_text(&run.params_output)),
                json!(run.params_error),
                json!(run.complete_status),
                json!(to_json_text(&run.complete_output)),
                json!(run.complete_error),
                json!(run.validate_status),
                json!(to_json_text(&run.validate_output)),
                json!(run.validate_error),
                json!(run.created_at),
                json!(run.updated_at),
                json!(run.finished_at),
            ];
            execute_on_conn(&conn, sql, &params)
        })
        .await
        .map_err(|e| e.to_string())?
    }

    async fn save_stage(
        &self,
        run_id: &str,
        stage: &str,
        status: &str,
        output: &Value,
        error: &str,
    ) -> Result<(), String> {
        let set_clause = match stage {
            "vision" => "vision_status = ?, vision_json = ?, vision_error = ?",
            "category" => "category_status = ?, category_output = ?, category_error = ?",
            "attributes" => "attributes_status = ?, attributes_output = ?, attributes_error = ?",
            "params" => "params_status = ?, params_output = ?, params_error = ?",
            "complete" => "complete_status = ?, complete_output = ?, complete_error = ?",
            "validate" => "validate_status = ?, validate_output = ?, validate_error = ?",
            other => return Err(format!("未知段: {}", other)),
        };
        self.update_stage_columns(set_clause, run_id, status, &to_json_text(output), error)
            .await
    }

    async fn save_finished(&self, run_id: &str, finished_at: &str) -> Result<(), String> {
        let db = self.db_handle();
        let run_id = run_id.to_string();
        let finished_at = finished_at.to_string();
        tokio::task::spawn_blocking(move || {
            let conn = db.lock().map_err(|e| format!("mutex poisoned: {}", e))?;
            let sql = "UPDATE ai_listing_optimization_runs SET finished_at = ?, updated_at = ? WHERE run_id = ?";
            conn.execute(
                sql,
                params![finished_at, now_str(), run_id],
            )
            .map(|_| ())
            .map_err(|e| e.to_string())
        })
        .await
        .map_err(|e| e.to_string())?
    }

    async fn load(&self, run_id: &str) -> Result<Option<ListingOptimizeRun>, String> {
        let db = self.db_handle();
        let run_id = run_id.to_string();
        tokio::task::spawn_blocking(move || {
            let conn = db.lock().map_err(|e| format!("mutex poisoned: {}", e))?;
            let mut stmt = conn
                .prepare("SELECT * FROM ai_listing_optimization_runs WHERE run_id = ?")
                .map_err(|e| format!("prepare: {}", e))?;
            let mut rows = stmt
                .query_map(params![run_id], |row| row_to_run(row))
                .map_err(|e| format!("query_map: {}", e))?;
            rows.next().transpose().map_err(|e| e.to_string())
        })
        .await
        .map_err(|e| e.to_string())?
    }

    async fn load_by_draft(&self, draft_id: i64) -> Result<Option<ListingOptimizeRun>, String> {
        let db = self.db_handle();
        tokio::task::spawn_blocking(move || {
            let conn = db.lock().map_err(|e| format!("mutex poisoned: {}", e))?;
            let mut stmt = conn
                .prepare(
                    "SELECT * FROM ai_listing_optimization_runs WHERE draft_id = ? \
                     ORDER BY created_at DESC LIMIT 1",
                )
                .map_err(|e| format!("prepare: {}", e))?;
            let mut rows = stmt
                .query_map(params![draft_id], |row| row_to_run(row))
                .map_err(|e| format!("query_map: {}", e))?;
            rows.next().transpose().map_err(|e| e.to_string())
        })
        .await
        .map_err(|e| e.to_string())?
    }
}


/// 在指定连接上执行写入（把 `Vec<Value>` 绑定为 rusqlite 参数）。
///
/// 与 `db::execute_vals_result` 等价，但走**持有的连接**（支持 `:memory:` 注入测试），
/// 而非全局 `db::db()`。
fn execute_on_conn(conn: &Connection, sql: &str, params: &[Value]) -> Result<(), String> {
    let boxed: Vec<Box<dyn rusqlite::ToSql>> = params
        .iter()
        .map(|v| Box::new(sql_value(v)) as Box<dyn rusqlite::ToSql>)
        .collect();
    let refs: Vec<&dyn rusqlite::ToSql> = boxed.iter().map(|b| b.as_ref()).collect();
    conn.execute(sql, &refs[..])
        .map(|_| ())
        .map_err(|e| e.to_string())
}

/// serde_json::Value → rusqlite 值。
fn sql_value(v: &Value) -> rusqlite::types::Value {
    match v {
        Value::Null => rusqlite::types::Value::Null,
        Value::Bool(b) => rusqlite::types::Value::Integer(*b as i64),
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                rusqlite::types::Value::Integer(i)
            } else {
                rusqlite::types::Value::Real(n.as_f64().unwrap_or(0.0))
            }
        }
        Value::String(s) => rusqlite::types::Value::Text(s.clone()),
        other => rusqlite::types::Value::Text(other.to_string()),
    }
}

/// DB 行 → run。
fn row_to_run(row: &Row<'_>) -> rusqlite::Result<ListingOptimizeRun> {
    Ok(ListingOptimizeRun {
        run_id: row.get("run_id")?,
        product_id: row.get("product_id")?,
        draft_id: row.get("draft_id")?,
        shop_id: row.get("shop_id")?,
        trace_id: row.get("trace_id")?,
        optimization_strategy: row.get("optimization_strategy")?,
        vision_status: row.get("vision_status")?,
        vision_json: column_json_rs(row, "vision_json")?,
        vision_error: row.get("vision_error")?,
        category_status: row.get("category_status")?,
        category_output: column_json_rs(row, "category_output")?,
        category_error: row.get("category_error")?,
        attributes_status: row.get("attributes_status")?,
        attributes_output: column_json_rs(row, "attributes_output")?,
        attributes_error: row.get("attributes_error")?,
        params_status: row.get("params_status")?,
        params_output: column_json_rs(row, "params_output")?,
        params_error: row.get("params_error")?,
        complete_status: row.get("complete_status")?,
        complete_output: column_json_rs(row, "complete_output")?,
        complete_error: row.get("complete_error")?,
        validate_status: row.get("validate_status")?,
        validate_output: column_json_rs(row, "validate_output")?,
        validate_error: row.get("validate_error")?,
        created_at: row.get("created_at")?,
        updated_at: row.get("updated_at")?,
        finished_at: row.get("finished_at")?,
    })
}

/// rusqlite Row 版 column_json（TEXT 列可能是 JSON 字符串或已解析值）。
fn column_json_rs(row: &Row<'_>, key: &str) -> rusqlite::Result<Value> {
    let raw: String = row.get(key)?;
    Ok(serde_json::from_str(&raw).unwrap_or_else(|_| json!({})))
}
