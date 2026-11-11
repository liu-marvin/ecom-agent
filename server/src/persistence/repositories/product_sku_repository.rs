//! 采集商品 SKU Repository（R3 多 SKU 改造）。
//!
//! 每个采集商品（`collected_products`）可关联多条 SKU 记录，对应 Ozon 多规格 / 多颜色变体，
//! 以及未来 TK / Noon 等平台的 SKU 结构。代替把变体塞进 `collected_products` 宽表或 JSON 列。
//!
//! 读写风格与 `listing_draft_sku_repository.rs` 一致：批量 replace 语义（先删后插），
//! 经 `persistence::blocking` 委托 `db::*`。
use async_trait::async_trait;
use serde_json::{json, Value};

use crate::domain::Sku;
use crate::persistence::blocking;
use crate::persistence::error::PersistenceError;

#[async_trait]
pub trait ProductSkuRepository: Send + Sync {
    /// 批量替换某商品全部 SKU（先删旧记录，再按数组顺序插入）。
    async fn replace_for_product(product_id: i64, skus: &[Sku]) -> Result<(), PersistenceError>;

    /// 读取某商品全部 SKU（按 sort_order, id 排序）。
    async fn list_for_product(product_id: i64) -> Result<Vec<Sku>, PersistenceError>;

    /// 删除某商品全部 SKU。
    async fn delete_for_product(product_id: i64) -> Result<(), PersistenceError>;
}

pub struct RusqliteProductSkuRepository;

#[async_trait]
impl ProductSkuRepository for RusqliteProductSkuRepository {
    async fn replace_for_product(product_id: i64, skus: &[Sku]) -> Result<(), PersistenceError> {
        let now = chrono::Local::now().to_rfc3339();
        let product_id_v = json!(product_id);

        blocking::execute_vals_result(
            "DELETE FROM product_skus WHERE product_id=?".to_string(),
            vec![product_id_v.clone()],
        )
        .await?;

        for (idx, sku) in skus.iter().enumerate() {
            let row = sku.to_value();
            let obj = match &row {
                Value::Object(m) => m,
                _ => continue,
            };
            let get = |k: &str| -> Value { obj.get(k).cloned().unwrap_or(Value::Null) };
            let params = vec![
                product_id_v.clone(),
                get("sku_id"),
                get("sku_name"),
                get("barcode"),
                get("image"),
                get("images"),
                get("purchase_price"),
                get("price"),
                get("old_price"),
                get("color_name"),
                get("color"),
                get("size"),
                get("weight_g"),
                get("length_mm"),
                get("width_mm"),
                get("height_mm"),
                get("stock"),
                get("attributes"),
                json!(idx as i64),
                json!(now.clone()),
                json!(now.clone()),
            ];
            blocking::execute_vals_result(
                "INSERT INTO product_skus (
                    product_id, sku_id, sku_name, barcode, image, images,
                    purchase_price, price, old_price, color_name, color, size,
                    weight_g, length_mm, width_mm, height_mm, stock, attributes,
                    sort_order, created_at, updated_at
                ) VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)"
                    .to_string(),
                params,
            )
            .await?;
        }

        Ok(())
    }

    async fn list_for_product(product_id: i64) -> Result<Vec<Sku>, PersistenceError> {
        let rows = blocking::query_vals(
            "SELECT * FROM product_skus WHERE product_id=? ORDER BY sort_order ASC, id ASC"
                .to_string(),
            vec![json!(product_id)],
        )
        .await?;
        Ok(rows.into_iter().map(|v| Sku::from_value(&v)).collect())
    }

    async fn delete_for_product(product_id: i64) -> Result<(), PersistenceError> {
        blocking::execute_vals_result(
            "DELETE FROM product_skus WHERE product_id=?".to_string(),
            vec![json!(product_id)],
        )
        .await?;
        Ok(())
    }
}
