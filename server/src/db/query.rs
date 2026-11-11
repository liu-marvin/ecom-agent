//! 通用 SQLite 查询 / 写入 API 与 JSON 值转换。

use rusqlite::types::Value as SqlValue;
use serde_json::{json, Map, Value};

use super::connection::db;

fn to_json(v: SqlValue) -> Value {
    match v {
        SqlValue::Null => Value::Null,
        SqlValue::Integer(i) => json!(i),
        SqlValue::Real(f) => json!(f),
        SqlValue::Text(t) => {
            // 若文本是合法 JSON 数组或对象，反序列化为对应 Value，
            // 保证 images / attributes / dimensions / bullets 等 JSON 字段 round-trip 不丢失类型。
            // 非 JSON 文本保持原字符串，避免把普通字符串 "123" 误解析为数字。
            let trimmed = t.trim();
            if trimmed.starts_with('[') || trimmed.starts_with('{') {
                if let Ok(parsed) = serde_json::from_str(trimmed) {
                    return parsed;
                }
            }
            Value::String(t)
        }
        SqlValue::Blob(b) => Value::String(String::from_utf8_lossy(&b).to_string()),
    }
}

/// 执行查询，返回 JSON 对象数组。params 为 rusqlite 绑定参数。
/// 错误时返回空数组并打印日志，避免 panic 导致 Mutex 毒化。
pub fn query_json(sql: &str, params: &[&dyn rusqlite::ToSql]) -> Vec<Value> {
    // 使用 unwrap_or_else 处理 poisoned mutex，避免一次 panic 导致后续所有查询都失败
    let conn = match db().lock() {
        Ok(c) => c,
        Err(poisoned) => {
            eprintln!("[DB] Mutex poisoned, recovering: {}", poisoned);
            poisoned.into_inner()
        }
    };
    let mut stmt = match conn.prepare(sql) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("[DB] query_json prepare failed: {} | SQL: {}", e, sql);
            return vec![];
        }
    };
    let cols: Vec<String> = stmt.column_names().iter().map(|s| s.to_string()).collect();
    let rows = match stmt.query_map(params, |row| {
        let mut m = Map::new();
        for (i, c) in cols.iter().enumerate() {
            let v: SqlValue = row.get(i)?;
            m.insert(c.clone(), to_json(v));
        }
        Ok(m)
    }) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("[DB] query_json query_map failed: {} | SQL: {}", e, sql);
            return vec![];
        }
    };
    rows.filter_map(|r| r.ok()).map(Value::Object).collect()
}

/// 执行写入，返回 last_insert_rowid。
/// 错误时返回 0 并打印日志，避免 panic 导致 Mutex 毒化。
pub fn execute(sql: &str, params: &[&dyn rusqlite::ToSql]) -> i64 {
    // 使用 unwrap_or_else 处理 poisoned mutex，避免一次 panic 导致后续所有查询都失败
    let conn = match db().lock() {
        Ok(c) => c,
        Err(poisoned) => {
            eprintln!("[DB] Mutex poisoned, recovering: {}", poisoned);
            poisoned.into_inner()
        }
    };
    match conn.execute(sql, params) {
        Ok(_) => conn.last_insert_rowid(),
        Err(e) => {
            eprintln!("[DB] execute failed: {} | SQL: {}", e, sql);
            0
        }
    }
}

/// 取单行。
pub fn get_one(sql: &str, params: &[&dyn rusqlite::ToSql]) -> Option<Value> {
    query_json(sql, params).into_iter().next()
}

// ---- 按 serde_json::Value 绑定（避免手写每个参数类型） ----

pub(crate) fn to_sql_val(v: &Value) -> SqlValue {
    match v {
        Value::Null => SqlValue::Null,
        Value::Bool(b) => SqlValue::Integer(*b as i64),
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                SqlValue::Integer(i)
            } else {
                SqlValue::Real(n.as_f64().unwrap_or(0.0))
            }
        }
        Value::String(s) => SqlValue::Text(s.clone()),
        other => SqlValue::Text(other.to_string()),
    }
}

/// 查询，参数以 JSON Value 列表传入（NULL/数值/字符串均按真实类型绑定）。
pub fn query_vals(sql: &str, params: Vec<Value>) -> Vec<Value> {
    query_vals_result(sql, params).unwrap_or_else(|e| {
        eprintln!("[DB] query_vals failed: {} | SQL: {}", e, sql);
        vec![]
    })
}

/// 查询（返回 Result），用于需要错误处理的场景。
pub fn query_vals_result(sql: &str, params: Vec<Value>) -> Result<Vec<Value>, String> {
    // 使用 unwrap_or_else 处理 poisoned mutex，避免一次 panic 导致后续所有查询都失败
    let conn = db()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let mut stmt = conn
        .prepare(sql)
        .map_err(|e| format!("prepare failed [{}]: {}", sql, e))?;
    let cols: Vec<String> = stmt.column_names().iter().map(|s| s.to_string()).collect();
    let boxed: Vec<Box<dyn rusqlite::ToSql>> = params
        .iter()
        .map(|v| Box::new(to_sql_val(v)) as Box<dyn rusqlite::ToSql>)
        .collect();
    let refs: Vec<&dyn rusqlite::ToSql> = boxed.iter().map(|b| b.as_ref()).collect();
    let rows = stmt
        .query_map(&refs[..], |row| {
            let mut m = Map::new();
            for (i, c) in cols.iter().enumerate() {
                let v: SqlValue = row.get(i)?;
                m.insert(c.clone(), to_json(v));
            }
            Ok(m)
        })
        .map_err(|e| format!("query failed: {}", e))?;
    Ok(rows.filter_map(|r| r.ok()).map(Value::Object).collect())
}

/// 写入，参数以 JSON Value 列表传入，返回 last_insert_rowid。
pub fn execute_vals(sql: &str, params: Vec<Value>) -> i64 {
    execute_vals_result(sql, params).unwrap_or_else(|e| {
        eprintln!("[DB] execute_vals failed: {} | SQL: {}", e, sql);
        0
    })
}

/// 写入，参数以 JSON Value 列表传入，返回 `Result<last_insert_rowid, String>`。
/// 用于关键路径（如 `lib.rs::insert_product`）的防崩溃保护：单条插入失败不应导致
/// 整个 tokio 任务 panic、浏览器被强制回收。
pub fn execute_vals_result(sql: &str, params: Vec<Value>) -> Result<i64, String> {
    // 使用 unwrap_or_else 处理 poisoned mutex，避免一次 panic 导致后续所有查询都失败
    let conn = db()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let mut stmt = conn
        .prepare(sql)
        .map_err(|e| format!("prepare failed [{}]: {}", sql, e))?;
    let boxed: Vec<Box<dyn rusqlite::ToSql>> = params
        .iter()
        .map(|v| Box::new(to_sql_val(v)) as Box<dyn rusqlite::ToSql>)
        .collect();
    let refs: Vec<&dyn rusqlite::ToSql> = boxed.iter().map(|b| b.as_ref()).collect();
    stmt
        .execute(&refs[..])
        .map_err(|e| format!("execute failed: {}", e))?;
    Ok(conn.last_insert_rowid())
}

/// 取单行（Value 参数）。
pub fn get_one_vals(sql: &str, params: Vec<Value>) -> Option<Value> {
    query_vals(sql, params).into_iter().next()
}

// ---- prompt 覆盖层（P2 · Prompt 治理，设计 §4.1）----

/// 读取全部**已启用**的 prompt 覆盖行。
///
/// `prompt_overrides` 是 prompt 的热更 / A-B 通道：内置 prompt 编译期嵌入在
/// `ai::prompt::builtin`，本表存在且 `enabled = 1` 时才覆盖之。表为空是正常状态
/// （无需预置数据），此时全量走内置 prompt。
///
/// 消费方：[`crate::ai::prompt::refresh_overrides`]（经 `spawn_blocking` 调用，
/// 不会阻塞 tokio worker 线程）。
pub fn list_prompt_overrides() -> Vec<Value> {
    query_json(
        "SELECT prompt_id, system, user_template, version, enabled FROM prompt_overrides WHERE enabled = 1",
        &[],
    )
}
