//! Ozon 商品反馈与同步批次的持久化。
//!
//! 只做 SQL 拼装与参数绑定，不含业务判定（解析见
//! `application/ozon_feedback_parse.rs`）。所有写入经 `persistence::blocking`
//! 落到阻塞线程池，避免 SQLite 锁占用 tokio worker。
use serde_json::{json, Value};

use crate::persistence::blocking;
use crate::persistence::error::PersistenceError;

pub struct OzonFeedbackRepository;

/// 取字段，缺失一律 NULL（让 NOT NULL 之外的 REAL 列保留「未取到」语义）。
fn p(row: &Value, k: &str) -> Value {
    row.get(k).cloned().unwrap_or(Value::Null)
}

/// JSON 列统一存序列化文本：读回时 `db::query::to_json` 会还原成对象/数组。
fn json_text(v: &Value) -> Value {
    match v {
        Value::String(s) => json!(s),
        Value::Null => json!(""),
        other => json!(other.to_string()),
    }
}

const UPSERT_SQL: &str = "INSERT INTO ozon_product_feedback \
 (shop_id,draft_id,offer_id,ozon_product_id,ozon_sku,status_state,status_description,\
  status_tooltip,visibility,content_rating,rating_groups_json,defect_count,\
  price_index_color,price_index_value,competitor_min_price,price_currency,stock_total,\
  stock_by_warehouse_json,import_errors_json,raw_json,last_error,synced_at) \
 VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?) \
 ON CONFLICT(shop_id,offer_id) DO UPDATE SET \
  draft_id=excluded.draft_id, ozon_product_id=excluded.ozon_product_id, \
  ozon_sku=excluded.ozon_sku, status_state=excluded.status_state, \
  status_description=excluded.status_description, status_tooltip=excluded.status_tooltip, \
  visibility=excluded.visibility, content_rating=excluded.content_rating, \
  rating_groups_json=excluded.rating_groups_json, defect_count=excluded.defect_count, \
  price_index_color=excluded.price_index_color, price_index_value=excluded.price_index_value, \
  competitor_min_price=excluded.competitor_min_price, price_currency=excluded.price_currency, \
  stock_total=excluded.stock_total, stock_by_warehouse_json=excluded.stock_by_warehouse_json, \
  import_errors_json=CASE WHEN excluded.import_errors_json IN ('[]', '', 'null') \
    THEN ozon_product_feedback.import_errors_json ELSE excluded.import_errors_json END, \
  raw_json=excluded.raw_json, \
  last_error=excluded.last_error, synced_at=excluded.synced_at";

impl OzonFeedbackRepository {
    /// 当前快照 upsert：`(shop_id, offer_id)` 冲突时覆盖，不回填历史行。
    pub async fn upsert_feedback(row: &Value) -> Result<(), PersistenceError> {
        let params = vec![
            p(row, "shop_id"),
            p(row, "draft_id"),
            p(row, "offer_id"),
            p(row, "ozon_product_id"),
            p(row, "ozon_sku"),
            p(row, "status_state"),
            p(row, "status_description"),
            p(row, "status_tooltip"),
            p(row, "visibility"),
            p(row, "content_rating"),
            json_text(&p(row, "rating_groups_json")),
            p(row, "defect_count"),
            p(row, "price_index_color"),
            p(row, "price_index_value"),
            p(row, "competitor_min_price"),
            p(row, "price_currency"),
            p(row, "stock_total"),
            json_text(&p(row, "stock_by_warehouse_json")),
            json_text(&p(row, "import_errors_json")),
            json_text(&p(row, "raw_json")),
            p(row, "last_error"),
            json!(chrono::Local::now().to_rfc3339()),
        ];
        blocking::execute_vals_result(UPSERT_SQL.to_string(), params)
            .await
            .map(|_| ())
    }

    /// 反馈列表：`shop_id=0` 表示不过滤，`offer_id` 为空表示不过滤。
    pub async fn list_feedback(filters: &Value) -> Result<Vec<Value>, PersistenceError> {
        let mut sql = "SELECT * FROM ozon_product_feedback WHERE 1=1".to_string();
        let mut params: Vec<Value> = vec![];
        if let Some(id) = filters.get("shop_id").and_then(|v| v.as_i64()) {
            if id > 0 {
                sql.push_str(" AND shop_id=?");
                params.push(json!(id));
            }
        }
        if let Some(offer) = filters.get("offer_id").and_then(|v| v.as_str()) {
            if !offer.is_empty() {
                sql.push_str(" AND offer_id=?");
                params.push(json!(offer));
            }
        }
        let limit = filters.get("limit").and_then(|v| v.as_i64()).unwrap_or(200);
        sql.push_str(" ORDER BY synced_at DESC LIMIT ?");
        params.push(json!(limit.clamp(1, 1000)));
        blocking::query_vals(sql, params).await
    }

    /// 需要回拉的已上架草稿。上限 500 防止一次同步打爆 Ozon 限流。
    /// `shop_id=0` 表示所有店铺。
    pub async fn list_sync_targets(shop_id: i64) -> Result<Vec<Value>, PersistenceError> {
        blocking::query_vals(
            "SELECT id AS draft_id, shop_id, offer_id, ozon_product_id, ozon_sku \
             FROM listing_drafts \
             WHERE status='success' AND offer_id<>'' AND (?=0 OR shop_id=?) \
             ORDER BY updated_at DESC LIMIT 500"
                .to_string(),
            vec![json!(shop_id), json!(shop_id)],
        )
        .await
    }

    /// 把 Ozon 返回的 product_id / sku 写回草稿，建立三码映射。
    pub async fn set_draft_ozon_ids(
        draft_id: i64,
        product_id: &str,
        sku: &str,
    ) -> Result<(), PersistenceError> {
        blocking::execute_vals_result(
            // 空值不覆盖：导入结果只拿到 product_id，定时同步才拿到 sku，
            // 若直接写空串会把已经建立的映射抹掉。
            "UPDATE listing_drafts SET \
             ozon_product_id=CASE WHEN ?<>'' THEN ? ELSE ozon_product_id END, \
             ozon_sku=CASE WHEN ?<>'' THEN ? ELSE ozon_sku END WHERE id=?"
                .to_string(),
            vec![
                json!(product_id),
                json!(product_id),
                json!(sku),
                json!(sku),
                json!(draft_id),
            ],
        )
        .await
        .map(|_| ())
    }

    pub async fn start_run(
        run_id: &str,
        shop_id: i64,
        scope: &str,
        total: usize,
    ) -> Result<(), PersistenceError> {
        blocking::execute_vals_result(
            "INSERT OR REPLACE INTO ozon_feedback_sync_runs \
             (run_id,shop_id,scope,status,total,started_at) VALUES (?,?,?,'running',?,?)"
                .to_string(),
            vec![
                json!(run_id),
                json!(shop_id),
                json!(scope),
                json!(total as i64),
                json!(chrono::Local::now().to_rfc3339()),
            ],
        )
        .await
        .map(|_| ())
    }

    pub async fn finish_run(
        run_id: &str,
        status: &str,
        succeeded: usize,
        failed: usize,
        skipped: usize,
        error: &str,
    ) -> Result<(), PersistenceError> {
        blocking::execute_vals_result(
            "UPDATE ozon_feedback_sync_runs SET status=?, succeeded=?, failed=?, \
             skipped=?, error=?, finished_at=? WHERE run_id=?"
                .to_string(),
            vec![
                json!(status),
                json!(succeeded as i64),
                json!(failed as i64),
                json!(skipped as i64),
                json!(error),
                json!(chrono::Local::now().to_rfc3339()),
                json!(run_id),
            ],
        )
        .await
        .map(|_| ())
    }

    pub async fn get_run(run_id: &str) -> Result<Option<Value>, PersistenceError> {
        blocking::get_one_vals(
            "SELECT * FROM ozon_feedback_sync_runs WHERE run_id=?".to_string(),
            vec![json!(run_id)],
        )
        .await
    }

    pub async fn list_runs(limit: i64) -> Result<Vec<Value>, PersistenceError> {
        blocking::query_vals(
            "SELECT * FROM ozon_feedback_sync_runs ORDER BY started_at DESC LIMIT ?".to_string(),
            vec![json!(limit.clamp(1, 100))],
        )
        .await
    }
}
