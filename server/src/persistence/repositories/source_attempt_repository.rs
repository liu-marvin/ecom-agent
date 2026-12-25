//! 货源采集终态 Repository：按 `(product_id, platform)` 记录通道结果，供补齐筛选。
//!
//! 一个商品可以只有 1688、只有 pdd 或两者都有；「没有某平台货源」本身是合法结果
//! （`no_result`），只有通道失败（`failed`，如未登录 / 滑块 / 频控 / 页面异常）才需要重采。

use crate::persistence::blocking;
use crate::persistence::error::PersistenceError;
use serde_json::{json, Value};

/// 一次通道采集的落库形态。`status` 取值：`found` / `no_result` / `failed`。
pub struct SourceAttemptRow {
    pub product_id: i64,
    pub task_id: i64,
    pub platform: String,
    pub status: String,
    pub found_count: i64,
    pub reason: String,
}

pub struct RusqliteSourceAttemptRepository;

impl RusqliteSourceAttemptRepository {
    /// 写入或覆盖该商品在该平台的终态；同一商品同一平台只保留一行。
    pub async fn upsert(row: &SourceAttemptRow) -> Result<(), PersistenceError> {
        blocking::execute_vals_result(
            "INSERT INTO product_source_attempts \
               (product_id, platform, status, found_count, reason, task_id, updated_at) \
             VALUES (?, ?, ?, ?, ?, ?, datetime('now')) \
             ON CONFLICT(product_id, platform) DO UPDATE SET \
               status=excluded.status, found_count=excluded.found_count, \
               reason=excluded.reason, task_id=excluded.task_id, updated_at=excluded.updated_at"
                .to_string(),
            vec![
                json!(row.product_id),
                json!(&row.platform),
                json!(&row.status),
                json!(row.found_count),
                json!(&row.reason),
                json!(row.task_id),
            ],
        )
        .await
        .map(|_| ())
    }

    /// 找出该任务下「此平台尚未成功采集、也没有合法无同款记录」的商品。
    /// 即：从未尝试过，或上次通道失败。`source_status` 不参与筛选——complete 只表示
    /// 主表定价字段齐全，不代表所有平台都采过。
    pub async fn product_ids_needing_platform(
        task_id: i64,
        platform: &str,
    ) -> Result<Vec<i64>, PersistenceError> {
        let rows = blocking::query_vals(
            "SELECT p.id FROM collected_products p \
             WHERE p.task_id=? \
               AND NOT EXISTS ( \
                 SELECT 1 FROM product_source_attempts a \
                  WHERE a.product_id=p.id AND a.platform=? \
                    AND a.status IN ('found','no_result'))"
                .to_string(),
            vec![json!(task_id), json!(platform)],
        )
        .await?;
        Ok(rows
            .into_iter()
            .filter_map(|v: Value| v.get("id").and_then(|x| x.as_i64()))
            .collect())
    }
}
