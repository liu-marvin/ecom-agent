use async_trait::async_trait;
use serde_json::{json, Map, Value};

use crate::persistence::blocking;
use crate::persistence::error::PersistenceError;

#[async_trait]
pub trait ListingDraftRepository: Send + Sync {
    async fn insert(draft: &Value) -> Result<i64, PersistenceError>;
    async fn update(id: i64, draft: &Value) -> Result<(), PersistenceError>;
    async fn get(id: i64) -> Result<Option<Value>, PersistenceError>;
    /// 按 id 列表批量取草稿（一次查询），供导出等批量场景使用。
    async fn get_by_ids(ids: &[i64]) -> Result<Vec<Value>, PersistenceError>;
    async fn list(filters: &Value) -> Result<Vec<Value>, PersistenceError>;
    async fn update_status(
        id: i64,
        status: &str,
        error: &str,
        task_id: &str,
    ) -> Result<(), PersistenceError>;

    /// 批量删除草稿主表及其 SKU 子表，返回实际删除的草稿行数。
    async fn delete_many(ids: &[i64]) -> Result<usize, PersistenceError>;
}

pub struct RusqliteListingDraftRepository;

/// listing_drafts 表中的核心字段：由独立列保存，不会进入 extra_data。
const CORE_FIELDS: &[&str] = &[
    "id",
    "product_id",
    "shop_id",
    "offer_id",
    "name",
    "description",
    "bullets",
    "description_category_id",
    "type_id",
    "price",
    "old_price",
    "currency_code",
    "vat",
    "barcode",
    "images",
    "primary_image",
    "attributes",
    "complex_attributes",
    "dimensions",
    "status",
    "error_message",
    "ozon_task_id",
    "ozon_product_id",
    "ozon_sku",
    "extra_data",
    "created_at",
    "updated_at",
    // variants 由 listing_draft_sku 子表单独维护，不属于核心列但已单独处理，
    // 不放入 extra_data 以避免重复保存/嵌套膨胀。
    "variants",
];

/// 将 draft 中除核心字段外的所有字段收集到一个 JSON 对象，用于保存到 extra_data 列。
/// 这样前端新增表单字段时，无需每次都修改数据库表结构。
fn collect_extra_data(draft: &Value) -> Value {
    let mut map = Map::new();
    if let Some(obj) = draft.as_object() {
        for (k, v) in obj {
            if !CORE_FIELDS.contains(&k.as_str()) {
                map.insert(k.clone(), v.clone());
            }
        }
    }
    json!(map)
}

/// REAL 列落库归一化（防 TEXT 脏数据）：
/// - 有限数字 → 原值（0.0 是合法的 0% 税率/划线价）；
/// - 数字字符串（如 "20"）→ 转数值；
/// - 空串 / null / 非数字 / 字段缺失 → NULL（语义「未填」，发布校验据此判缺）。
///
/// 背景：前端数值字段未填时保存 `''`，SQLite REAL 列会把 `''` 存成 TEXT，
/// 读回后 `as_f64()` 失败 —— 校验器当缺失、构建器当 0，前后端行为分裂。
fn real_param(v: Option<&Value>) -> Value {
    let v = match v {
        Some(v) => v,
        None => return Value::Null,
    };
    if let Some(n) = v.as_f64() {
        return json!(n);
    }
    if let Some(s) = v.as_str() {
        let t = s.trim();
        if t.is_empty() {
            return Value::Null;
        }
        if let Ok(n) = t.parse::<f64>() {
            return json!(n);
        }
    }
    Value::Null
}

/// 同 [`real_param`]，但字段缺失/无效时回落到给定默认值（用于 insert 的历史默认）。
fn real_param_or(v: Option<&Value>, default: f64) -> Value {
    match real_param(v) {
        Value::Null => json!(default),
        x => x,
    }
}

/// 把数据库中的 extra_data 合并到 draft 顶层对象。
/// 核心字段不会被 extra_data 覆盖（避免状态/ID 等被意外改写）。
fn merge_extra_data(draft: &mut Value, extra: &Value) {
    if let (Some(obj), Some(extra_obj)) = (draft.as_object_mut(), extra.as_object()) {
        for (k, v) in extra_obj {
            if !CORE_FIELDS.contains(&k.as_str()) {
                obj.insert(k.clone(), v.clone());
            }
        }
    }
}

#[async_trait]
impl ListingDraftRepository for RusqliteListingDraftRepository {
    async fn insert(draft: &Value) -> Result<i64, PersistenceError> {
        let now = chrono::Local::now().to_rfc3339();
        let extra_data = collect_extra_data(draft);
        let params = vec![
            draft.get("product_id").cloned().unwrap_or(json!(0)),
            draft.get("shop_id").cloned().unwrap_or(json!(0)),
            draft.get("offer_id").cloned().unwrap_or(json!("")),
            draft.get("name").cloned().unwrap_or(json!("")),
            draft.get("description").cloned().unwrap_or(json!("")),
            draft.get("bullets").cloned().unwrap_or(json!([])),
            draft
                .get("description_category_id")
                .cloned()
                .unwrap_or(json!(0)),
            draft.get("type_id").cloned().unwrap_or(json!(0)),
            draft.get("price").cloned().unwrap_or(json!(0.0)),
            draft.get("old_price").cloned().unwrap_or(json!(0.0)),
            draft.get("currency_code").cloned().unwrap_or(json!("RUB")),
            // 与 update 一致：未填（''/null/非数字）→ NULL，不静默默认 0。
            real_param(draft.get("vat")),
            draft.get("barcode").cloned().unwrap_or(json!("")),
            draft.get("images").cloned().unwrap_or(json!([])),
            draft.get("primary_image").cloned().unwrap_or(json!("")),
            draft.get("attributes").cloned().unwrap_or(json!([])),
            draft
                .get("complex_attributes")
                .cloned()
                .unwrap_or(json!([])),
            draft.get("dimensions").cloned().unwrap_or(json!({})),
            json!("pending"),
            json!(""),
            json!(""),
            extra_data,
            json!(now.clone()),
            json!(now),
        ];
        blocking::execute_vals_result(
            "INSERT INTO listing_drafts (product_id,shop_id,offer_id,name,description,bullets,description_category_id,type_id,price,old_price,currency_code,vat,barcode,images,primary_image,attributes,complex_attributes,dimensions,status,error_message,ozon_task_id,extra_data,created_at,updated_at) VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)".to_string(),
            params,
        ).await
    }

    async fn update(id: i64, draft: &Value) -> Result<(), PersistenceError> {
        let now = chrono::Local::now().to_rfc3339();
        let extra_data = collect_extra_data(draft);
        let params = vec![
            draft.get("shop_id").cloned().unwrap_or(json!(0)),
            draft.get("offer_id").cloned().unwrap_or(json!("")),
            draft.get("name").cloned().unwrap_or(json!("")),
            draft.get("description").cloned().unwrap_or(json!("")),
            draft.get("bullets").cloned().unwrap_or(json!([])),
            draft
                .get("description_category_id")
                .cloned()
                .unwrap_or(json!(0)),
            draft.get("type_id").cloned().unwrap_or(json!(0)),
            real_param_or(draft.get("price"), 0.0),
            real_param_or(draft.get("old_price"), 0.0),
            draft.get("currency_code").cloned().unwrap_or(json!("RUB")),
            // 未填（''/null/非数字）→ NULL；不再把 '' 写进 REAL 列造成 TEXT 脏数据。
            real_param(draft.get("vat")),
            draft.get("barcode").cloned().unwrap_or(json!("")),
            draft.get("images").cloned().unwrap_or(json!([])),
            draft.get("primary_image").cloned().unwrap_or(json!("")),
            draft.get("attributes").cloned().unwrap_or(json!([])),
            draft
                .get("complex_attributes")
                .cloned()
                .unwrap_or(json!([])),
            draft.get("dimensions").cloned().unwrap_or(json!({})),
            extra_data,
            json!(now),
            json!(id),
        ];
        blocking::execute_vals_result(
            "UPDATE listing_drafts SET shop_id=?,offer_id=?,name=?,description=?,bullets=?,description_category_id=?,type_id=?,price=?,old_price=?,currency_code=?,vat=?,barcode=?,images=?,primary_image=?,attributes=?,complex_attributes=?,dimensions=?,extra_data=?,updated_at=? WHERE id=?".to_string(),
            params,
        ).await?;
        Ok(())
    }

    async fn get(id: i64) -> Result<Option<Value>, PersistenceError> {
        let mut v = match blocking::get_one_vals(
            "SELECT * FROM listing_drafts WHERE id=?".to_string(),
            vec![json!(id)],
        )
        .await?
        {
            Some(v) => v,
            None => return Ok(None),
        };
        // 将 extra_data 中的扩展字段合并到顶层，供前端表单直接使用。
        let extra = v.get("extra_data").cloned().unwrap_or(json!({}));
        merge_extra_data(&mut v, &extra);
        Ok(Some(v))
    }

    async fn get_by_ids(ids: &[i64]) -> Result<Vec<Value>, PersistenceError> {
        let ids: Vec<i64> = ids.iter().copied().filter(|id| *id > 0).collect();
        if ids.is_empty() {
            return Ok(vec![]);
        }
        let marks = vec!["?"; ids.len()].join(",");
        let params: Vec<Value> = ids.iter().map(|id| json!(*id)).collect();
        let mut rows = blocking::query_vals(
            format!(
                "SELECT * FROM listing_drafts WHERE id IN ({}) ORDER BY id",
                marks
            ),
            params,
        )
        .await?;
        for row in &mut rows {
            let extra = row.get("extra_data").cloned().unwrap_or(json!({}));
            merge_extra_data(row, &extra);
        }
        Ok(rows)
    }

    async fn list(filters: &Value) -> Result<Vec<Value>, PersistenceError> {
        let mut sql = "SELECT * FROM listing_drafts WHERE 1=1".to_string();
        let mut params: Vec<Value> = vec![];
        if let Some(shop_id) = filters.get("shop_id").and_then(|v| v.as_i64()) {
            sql.push_str(" AND shop_id=?");
            params.push(json!(shop_id));
        }
        if let Some(status) = filters.get("status").and_then(|v| v.as_str()) {
            sql.push_str(" AND status=?");
            params.push(json!(status));
        }
        sql.push_str(" ORDER BY updated_at DESC");
        let mut rows = blocking::query_vals(sql, params).await?;
        for row in &mut rows {
            let extra = row.get("extra_data").cloned().unwrap_or(json!({}));
            merge_extra_data(row, &extra);
        }
        Ok(rows)
    }

    async fn update_status(
        id: i64,
        status: &str,
        error: &str,
        task_id: &str,
    ) -> Result<(), PersistenceError> {
        let now = chrono::Local::now().to_rfc3339();
        blocking::execute_vals_result(
            "UPDATE listing_drafts SET status=?, error_message=?, ozon_task_id=?, updated_at=? WHERE id=?".to_string(),
            vec![
                json!(status),
                json!(error),
                json!(task_id),
                json!(now),
                json!(id),
            ],
        ).await?;
        Ok(())
    }

    async fn delete_many(ids: &[i64]) -> Result<usize, PersistenceError> {
        let ids: Vec<i64> = ids.iter().copied().filter(|id| *id > 0).collect();
        if ids.is_empty() {
            return Ok(0);
        }
        let marks = vec!["?"; ids.len()].join(",");
        let params: Vec<Value> = ids.iter().map(|id| json!(id)).collect();
        let existing = blocking::get_one_vals(
            format!(
                "SELECT COUNT(*) AS n FROM listing_drafts WHERE id IN ({})",
                marks
            ),
            params.clone(),
        )
        .await?
        .and_then(|row| row["n"].as_i64())
        .unwrap_or(0);
        let deleted = usize::try_from(existing).unwrap_or(0);
        if deleted == 0 {
            return Ok(0);
        }
        // SQLite 连接未开启 PRAGMA foreign_keys，ON DELETE CASCADE 不会触发，
        // 必须显式删 SKU 子表，否则草稿变体会变成孤儿数据。
        blocking::execute_vals_result(
            format!(
                "DELETE FROM listing_draft_skus WHERE draft_id IN ({})",
                marks
            ),
            params.clone(),
        )
        .await?;
        blocking::execute_vals_result(
            format!("DELETE FROM listing_drafts WHERE id IN ({})", marks),
            params,
        )
        .await?;
        Ok(deleted)
    }
}

#[cfg(test)]
#[path = "tests_listing_draft_roundtrip.rs"]
mod tests_listing_draft_roundtrip;
