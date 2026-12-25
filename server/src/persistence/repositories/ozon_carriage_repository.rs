//! OGL / rFBS carriage 发运单本地留痕的持久化。
//!
//! 只做 SQL 拼装与参数绑定：业务校验在 `application/ozon_carriage_service.rs`。
//! 所有写入经 `persistence::blocking` 落到阻塞线程池，避免 SQLite 锁占用 tokio worker。
use serde_json::{json, Value};

use crate::persistence::blocking;
use crate::persistence::error::PersistenceError;

pub struct OzonCarriageRepository;

fn p(row: &Value, k: &str) -> Value {
    row.get(k).cloned().unwrap_or(Value::Null)
}

/// JSON 列统一存序列化文本：读回时 `db::query::to_json` 会还原成对象。
fn json_text(v: &Value) -> Value {
    match v {
        Value::String(s) => json!(s),
        Value::Null => json!(""),
        other => json!(other.to_string()),
    }
}

/// 创建时的固定字段（仓、配送方式、时段）在冲突更新时不覆盖，防止误改历史留痕。
const UPSERT_SQL: &str = "INSERT INTO ozon_carriages \
 (shop_id,carriage_id,delivery_method_id,warehouse_id,warehouse_name,is_ogl,\
  first_mile_date,first_mile_from_time,first_mile_to_time,status,postings_count,\
  last_action,pass_json,raw_json,error,created_at,updated_at) \
 VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?) \
 ON CONFLICT(shop_id,carriage_id) DO UPDATE SET \
  status=CASE WHEN excluded.status IN ('', 'null') \
    THEN ozon_carriages.status ELSE excluded.status END, \
  postings_count=excluded.postings_count, \
  last_action=excluded.last_action, \
  pass_json=CASE WHEN excluded.pass_json IN ('{}', '', 'null') \
    THEN ozon_carriages.pass_json ELSE excluded.pass_json END, \
  raw_json=excluded.raw_json, error=excluded.error, \
  updated_at=excluded.updated_at";

impl OzonCarriageRepository {
    /// 以 `(shop_id, carriage_id)` 为唯一键留痕；`carriage_id<=0` 由服务层拦截。
    pub async fn upsert(row: &Value) -> Result<(), PersistenceError> {
        let now = json!(chrono::Local::now().to_rfc3339());
        let params = vec![
            p(row, "shop_id"),
            p(row, "carriage_id"),
            p(row, "delivery_method_id"),
            p(row, "warehouse_id"),
            p(row, "warehouse_name"),
            p(row, "is_ogl"),
            p(row, "first_mile_date"),
            p(row, "first_mile_from_time"),
            p(row, "first_mile_to_time"),
            p(row, "status"),
            p(row, "postings_count"),
            p(row, "last_action"),
            json_text(&p(row, "pass_json")),
            json_text(&p(row, "raw_json")),
            p(row, "error"),
            now.clone(),
            now,
        ];
        blocking::execute_vals_result(UPSERT_SQL.to_string(), params)
            .await
            .map(|_| ())
    }

    /// 最近发运单列表；`shop_id=0` 表示不过滤。
    pub async fn list(shop_id: i64, limit: i64) -> Result<Vec<Value>, PersistenceError> {
        blocking::query_vals(
            "SELECT * FROM ozon_carriages WHERE (?=0 OR shop_id=?) \
             ORDER BY updated_at DESC LIMIT ?"
                .to_string(),
            vec![json!(shop_id), json!(shop_id), json!(limit.clamp(1, 200))],
        )
        .await
    }

    /// 单条留痕，供详情与状态刷新使用。
    pub async fn get(shop_id: i64, carriage_id: i64) -> Result<Option<Value>, PersistenceError> {
        let rows = blocking::query_vals(
            "SELECT * FROM ozon_carriages WHERE shop_id=? AND carriage_id=? LIMIT 1".to_string(),
            vec![json!(shop_id), json!(carriage_id)],
        )
        .await?;
        Ok(rows.into_iter().next())
    }
}
