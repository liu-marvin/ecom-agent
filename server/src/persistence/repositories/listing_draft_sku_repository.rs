//! 上架草稿 SKU Repository。
//!
//! 每个上架草稿（listing_drafts）可关联多条 SKU 记录，用于 Ozon 多规格/多颜色变体上架。
//! 读写均通过 `persistence::blocking` 委托 `db::*`，保持与既有 Repository 一致的异步阻塞风格。
use async_trait::async_trait;
use serde_json::{json, Value};

use crate::persistence::blocking;
use crate::persistence::error::PersistenceError;

#[async_trait]
pub trait ListingDraftSkuRepository: Send + Sync {
    /// 批量替换某 draft 的全部 SKU（先删除旧记录，再按数组顺序插入新记录）。
    /// 前端将 variants 作为整体数组编辑/保存，后端采用 replace 语义避免逐行同步的复杂度。
    async fn replace_for_draft(draft_id: i64, skus: &[Value]) -> Result<(), PersistenceError>;

    /// 读取某 draft 的全部 SKU（按 sort_order, id 排序）。
    async fn list_for_draft(draft_id: i64) -> Result<Vec<Value>, PersistenceError>;

    /// 删除某 draft 的全部 SKU。
    async fn delete_for_draft(draft_id: i64) -> Result<(), PersistenceError>;
}

pub struct RusqliteListingDraftSkuRepository;

#[async_trait]
impl ListingDraftSkuRepository for RusqliteListingDraftSkuRepository {
    async fn replace_for_draft(draft_id: i64, skus: &[Value]) -> Result<(), PersistenceError> {
        let now = chrono::Local::now().to_rfc3339();
        let draft_id_v = json!(draft_id);

        // 1. 删除旧 SKU
        blocking::execute_vals_result(
            "DELETE FROM listing_draft_skus WHERE draft_id=?".to_string(),
            vec![draft_id_v.clone()],
        )
        .await?;

        // 2. 批量插入新 SKU
        for (idx, sku) in skus.iter().enumerate() {
            let params = vec![
                draft_id_v.clone(),
                sku.get("sku_name").cloned().unwrap_or(json!("")),
                sku.get("offer_id").cloned().unwrap_or(json!("")),
                sku.get("barcode").cloned().unwrap_or(json!("")),
                sku.get("image").cloned().unwrap_or(json!("")),
                sku.get("images").cloned().unwrap_or(json!([])),
                sku.get("purchase_price").cloned().unwrap_or(json!(0.0)),
                sku.get("price").cloned().unwrap_or(json!(0.0)),
                sku.get("old_price").cloned().unwrap_or(json!(0.0)),
                sku.get("color_name").cloned().unwrap_or(json!("")),
                sku.get("color").cloned().unwrap_or(json!("")),
                sku.get("size").cloned().unwrap_or(json!("")),
                sku.get("weight_g").cloned().unwrap_or(json!(0.0)),
                sku.get("length_mm").cloned().unwrap_or(json!(0.0)),
                sku.get("width_mm").cloned().unwrap_or(json!(0.0)),
                sku.get("height_mm").cloned().unwrap_or(json!(0.0)),
                sku.get("attributes").cloned().unwrap_or(json!([])),
                json!(idx as i64),
                json!(now.clone()),
                json!(now.clone()),
            ];
            blocking::execute_vals_result(
                "INSERT INTO listing_draft_skus (
                    draft_id, sku_name, offer_id, barcode, image, images,
                    purchase_price, price, old_price, color_name, color, size,
                    weight_g, length_mm, width_mm, height_mm, attributes,
                    sort_order, created_at, updated_at
                ) VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)"
                    .to_string(),
                params,
            )
            .await?;
        }

        Ok(())
    }

    async fn list_for_draft(draft_id: i64) -> Result<Vec<Value>, PersistenceError> {
        Ok(blocking::query_vals(
            "SELECT * FROM listing_draft_skus WHERE draft_id=? ORDER BY sort_order ASC, id ASC"
                .to_string(),
            vec![json!(draft_id)],
        )
        .await?)
    }

    async fn delete_for_draft(draft_id: i64) -> Result<(), PersistenceError> {
        blocking::execute_vals_result(
            "DELETE FROM listing_draft_skus WHERE draft_id=?".to_string(),
            vec![json!(draft_id)],
        )
        .await?;
        Ok(())
    }
}
