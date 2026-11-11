//! 卖点图草稿的持久化（SQLite 生产实现 + 行映射工具）。

use async_trait::async_trait;
use serde_json::{json, Value};

use super::selling_point_models::SellingPointDraft;

/// 草稿存储抽象。
///
/// 抽 trait 的唯一目的是**让三段链可以在没有 SQLite 的情况下被单测覆盖**
/// （见 [`MemoryDraftStore`]）。生产实现是 [`SqliteDraftStore`]。
#[async_trait]
pub trait DraftStore: Send + Sync {
    /// 写入/覆盖草稿头（trace_id + 请求快照，三段状态置 pending）。
    async fn create(&self, draft: &SellingPointDraft) -> Result<(), String>;
    /// 落第 ① 段结果。
    async fn save_vision(
        &self,
        trace_id: &str,
        status: &str,
        payload: &Value,
        error: &str,
    ) -> Result<(), String>;
    /// 落第 ② 段结果。
    async fn save_reason(
        &self,
        trace_id: &str,
        status: &str,
        payload: &Value,
        error: &str,
    ) -> Result<(), String>;
    /// 落第 ③ 段结果。
    async fn save_image(
        &self,
        trace_id: &str,
        status: &str,
        urls: &[String],
        error: &str,
    ) -> Result<(), String>;
    /// 按 trace_id 读回草稿。
    async fn load(&self, trace_id: &str) -> Result<Option<SellingPointDraft>, String>;
}

/// 生产实现：写 `ai_selling_point_drafts` 表。
pub struct SqliteDraftStore;

#[async_trait]
impl DraftStore for SqliteDraftStore {
    async fn create(&self, draft: &SellingPointDraft) -> Result<(), String> {
        let now = crate::application::now_str();
        let sql = "INSERT OR REPLACE INTO ai_selling_point_drafts \
             (trace_id, product_id, product_name, category, notes, source_image_urls, \
              vision_status, vision_json, vision_error, \
              reason_status, reason_json, reason_error, \
              image_status, image_urls, image_error, created_at, updated_at) \
             VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)";
        let params = vec![
            json!(draft.trace_id),
            json!(draft.product_id),
            json!(draft.product_name),
            json!(draft.category),
            json!(draft.notes),
            json!(to_json_text(&json!(draft.source_image_urls))),
            json!(draft.vision_status),
            json!(to_json_text(&draft.vision_json)),
            json!(draft.vision_error),
            json!(draft.reason_status),
            json!(to_json_text(&draft.reason_json)),
            json!(draft.reason_error),
            json!(draft.image_status),
            json!(to_json_text(&json!(draft.image_urls))),
            json!(draft.image_error),
            json!(now),
            json!(now),
        ];
        crate::persistence::blocking::execute_vals_result(sql.to_string(), params)
            .await
            .map(|_| ())
            .map_err(|e| e.to_string())
    }

    async fn save_vision(
        &self,
        trace_id: &str,
        status: &str,
        payload: &Value,
        error: &str,
    ) -> Result<(), String> {
        update_stage(
            "vision_status = ?, vision_json = ?, vision_error = ?",
            trace_id,
            status,
            to_json_text(payload),
            error,
        )
        .await
    }

    async fn save_reason(
        &self,
        trace_id: &str,
        status: &str,
        payload: &Value,
        error: &str,
    ) -> Result<(), String> {
        update_stage(
            "reason_status = ?, reason_json = ?, reason_error = ?",
            trace_id,
            status,
            to_json_text(payload),
            error,
        )
        .await
    }

    async fn save_image(
        &self,
        trace_id: &str,
        status: &str,
        urls: &[String],
        error: &str,
    ) -> Result<(), String> {
        update_stage(
            "image_status = ?, image_urls = ?, image_error = ?",
            trace_id,
            status,
            to_json_text(&json!(urls)),
            error,
        )
        .await
    }

    async fn load(&self, trace_id: &str) -> Result<Option<SellingPointDraft>, String> {
        let row = crate::persistence::blocking::get_one_vals(
            "SELECT * FROM ai_selling_point_drafts WHERE trace_id = ?".to_string(),
            vec![json!(trace_id)],
        )
        .await
        .map_err(|e| e.to_string())?;
        Ok(row.as_ref().map(row_to_draft))
    }
}

/// 三段共用的一句 UPDATE（列名由调用方给定，值绑定顺序固定）。
async fn update_stage(
    set_clause: &str,
    trace_id: &str,
    status: &str,
    payload_text: String,
    error: &str,
) -> Result<(), String> {
    let sql = format!(
        "UPDATE ai_selling_point_drafts SET {}, updated_at = ? WHERE trace_id = ?",
        set_clause
    );
    let params = vec![
        json!(status),
        json!(payload_text),
        json!(error),
        json!(crate::application::now_str()),
        json!(trace_id),
    ];
    crate::persistence::blocking::execute_vals_result(sql, params)
        .await
        .map(|_| ())
        .map_err(|e| e.to_string())
}

/// 序列化为 TEXT 列内容（失败时退化成空对象，绝不让落库因序列化炸掉）。
fn to_json_text(v: &Value) -> String {
    serde_json::to_string(v).unwrap_or_else(|_| "{}".to_string())
}

/// `db::to_json` 可能把以 `{` / `[` 开头的 TEXT 列解析成 JSON，也可能留作字符串，
/// 两种形态都要能读回来。
fn column_json(row: &Value, key: &str) -> Value {
    match row.get(key) {
        Some(Value::String(s)) => serde_json::from_str(s).unwrap_or(json!({})),
        Some(other) => other.clone(),
        None => json!({}),
    }
}

/// 读回字符串数组列。
fn column_str_array(row: &Value, key: &str) -> Vec<String> {
    let v = column_json(row, key);
    v.as_array()
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str().map(|s| s.to_string()))
                .collect()
        })
        .unwrap_or_default()
}

/// 读回文本列。
fn column_text(row: &Value, key: &str) -> String {
    row.get(key)
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string()
}

/// DB 行 → 草稿。
pub fn row_to_draft(row: &Value) -> SellingPointDraft {
    SellingPointDraft {
        trace_id: column_text(row, "trace_id"),
        product_id: row.get("product_id").and_then(|v| v.as_i64()).unwrap_or(0),
        product_name: column_text(row, "product_name"),
        category: column_text(row, "category"),
        notes: column_text(row, "notes"),
        source_image_urls: column_str_array(row, "source_image_urls"),
        vision_status: column_text(row, "vision_status"),
        vision_json: column_json(row, "vision_json"),
        vision_error: column_text(row, "vision_error"),
        reason_status: column_text(row, "reason_status"),
        reason_json: column_json(row, "reason_json"),
        reason_error: column_text(row, "reason_error"),
        image_status: column_text(row, "image_status"),
        image_urls: column_str_array(row, "image_urls"),
        image_error: column_text(row, "image_error"),
    }
}
