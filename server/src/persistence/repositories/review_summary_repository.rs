//! 评论洞察摘要持久化：按 product_id 缓存 AI 总结结果，避免每次请求都调 LLM。
//!
//! 缓存命中规则：
//! - 同一 product_id 下，若缓存存在且 `job_id` 与最新 enrichment job 一致，则直接返回；
//! - 否则重新计算并覆盖写入。
use serde_json::{json, Value};

use crate::application::{now_str, s};
use crate::persistence::blocking;

/// 单例 Repository（与 EnrichmentRepository 同构，零开销 unit struct）。
pub struct ReviewSummaryRepository;

impl ReviewSummaryRepository {
    /// 读取某商品的缓存摘要；无缓存或解析失败返回 None。
    pub async fn get_by_product(product_id: i64) -> Option<Value> {
        let row = blocking::get_one_vals(
            "SELECT * FROM review_summaries WHERE product_id=? LIMIT 1".to_string(),
            vec![json!(product_id)],
        )
        .await
        .ok()
        .flatten()?;

        let pros = Self::parse_json_array(&row, "pros_json");
        let cons = Self::parse_json_array(&row, "cons_json");

        Some(json!({
            "ok": true,
            "product_id": product_id,
            "job_id": row.get("job_id").and_then(|x| x.as_i64()).unwrap_or(0),
            "good_count": row.get("good_count").and_then(|x| x.as_i64()).unwrap_or(0),
            "bad_count": row.get("bad_count").and_then(|x| x.as_i64()).unwrap_or(0),
            "bad_rate": row.get("bad_rate").and_then(|x| x.as_f64()).unwrap_or(0.0),
            "total": row.get("total").and_then(|x| x.as_i64()).unwrap_or(0),
            "pros": pros,
            "cons": cons,
            "updated_at": s(&row, "updated_at"),
        }))
    }

    /// 保存/覆盖某商品的摘要缓存。
    pub async fn save(
        product_id: i64,
        job_id: i64,
        good_count: i64,
        bad_count: i64,
        bad_rate: f64,
        total: i64,
        pros: &[String],
        cons: &[String],
    ) -> i64 {
        let now = now_str();
        let pros_json = serde_json::to_string(pros).unwrap_or_else(|_| "[]".to_string());
        let cons_json = serde_json::to_string(cons).unwrap_or_else(|_| "[]".to_string());

        // SQLite 3.24+ 支持 UPSERT；若版本不支持则回退到 INSERT OR REPLACE。
        let sql = r#"
            INSERT INTO review_summaries
              (product_id, job_id, good_count, bad_count, bad_rate, total, pros_json, cons_json, created_at, updated_at)
            VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
            ON CONFLICT(product_id) DO UPDATE SET
              job_id=excluded.job_id,
              good_count=excluded.good_count,
              bad_count=excluded.bad_count,
              bad_rate=excluded.bad_rate,
              total=excluded.total,
              pros_json=excluded.pros_json,
              cons_json=excluded.cons_json,
              updated_at=excluded.updated_at
        "#
        .to_string();

        blocking::execute_vals(
            sql,
            vec![
                json!(product_id),
                json!(job_id),
                json!(good_count),
                json!(bad_count),
                json!(bad_rate),
                json!(total),
                json!(pros_json),
                json!(cons_json),
                json!(now),
                json!(now),
            ],
        )
        .await
        .unwrap_or(0)
    }

    /// 安全解析 JSON 文本数组字段，兼容 Value::Array / JSON 字符串 / 缺失。
    fn parse_json_array(row: &Value, key: &str) -> Vec<Value> {
        match row.get(key) {
            Some(Value::Array(a)) => a.clone(),
            Some(Value::String(s)) => serde_json::from_str(s).unwrap_or_default(),
            _ => vec![],
        }
    }
}
