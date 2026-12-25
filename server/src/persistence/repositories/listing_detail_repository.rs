//! 商品详情扩展 Repository（R3 详情补全改造）。
//!
//! 平台相关详情（Ozon / TK / Noon 的品牌、类目、属性、图文、视频等）按
//! `(product_id, platform)` 挂接，不再往 `collected_products` 宽表加列。
//! `data` 存结构化字段，`raw` 兜底未建模字段（与 `ListingDetail` 值对象对应）。
use async_trait::async_trait;
use serde_json::json;

use crate::domain::ListingDetail;
use crate::persistence::blocking;
use crate::persistence::error::PersistenceError;

#[async_trait]
pub trait ListingDetailRepository: Send + Sync {
    /// 写入 / 更新某商品在某平台的详情（按 (product_id, platform) 唯一，存在即覆盖）。
    async fn upsert(detail: &ListingDetail) -> Result<(), PersistenceError>;

    /// 读取某商品在某平台的详情。
    async fn get(
        product_id: i64,
        platform: &str,
    ) -> Result<Option<ListingDetail>, PersistenceError>;

    /// 读取某商品全部平台的详情。
    async fn list_for_product(product_id: i64) -> Result<Vec<ListingDetail>, PersistenceError>;
}

pub struct RusqliteListingDetailRepository;

#[async_trait]
impl ListingDetailRepository for RusqliteListingDetailRepository {
    async fn upsert(detail: &ListingDetail) -> Result<(), PersistenceError> {
        let now = chrono::Local::now().to_rfc3339();
        let data_str = serde_json::to_string(&detail.data).unwrap_or_else(|_| "{}".to_string());
        let raw_str = serde_json::to_string(&detail.raw).unwrap_or_else(|_| "{}".to_string());
        let params = vec![
            json!(detail.product_id),
            json!(detail.platform.clone()),
            json!(data_str),
            json!(raw_str),
            json!(now.clone()),
            json!(now.clone()),
        ];
        blocking::execute_vals_result(
            "INSERT INTO listing_details (product_id, platform, data, raw, created_at, updated_at)
             VALUES (?,?,?,?,?,?)
             ON CONFLICT(product_id, platform) DO UPDATE SET
               data=excluded.data, raw=excluded.raw, updated_at=excluded.updated_at"
                .to_string(),
            params,
        )
        .await?;
        Ok(())
    }

    async fn get(
        product_id: i64,
        platform: &str,
    ) -> Result<Option<ListingDetail>, PersistenceError> {
        let row = blocking::get_one_vals(
            "SELECT * FROM listing_details WHERE product_id=? AND platform=?".to_string(),
            vec![json!(product_id), json!(platform)],
        )
        .await?;
        Ok(row.map(|v| ListingDetail::from_value(&v)))
    }

    async fn list_for_product(product_id: i64) -> Result<Vec<ListingDetail>, PersistenceError> {
        let rows = blocking::query_vals(
            "SELECT * FROM listing_details WHERE product_id=? ORDER BY id ASC".to_string(),
            vec![json!(product_id)],
        )
        .await?;
        Ok(rows
            .into_iter()
            .map(|v| ListingDetail::from_value(&v))
            .collect())
    }
}
