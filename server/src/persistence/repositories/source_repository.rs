//! 货源 Repository：Tier A 异步路径（货源回写 / 选品落库 / 去重查询 / 货源选择与维护）。
//!
//! 零开销 unit struct `RusqliteSourceRepository`：复用 `db::db()` 静态连接。
//! `create`/`delete`/`delete_by_product`/`set_selected` 为 Tier B 兼容预留
//!（shop_service / pricing_service 的同步方法暂留 db::*，待 M1 迁移）。
//!
//! M1（Full）新增 1 个方法：`get`（按 id 读取单条货源），SQL 与 `pricing_service::select_source`
//! 原 `db::get_one_vals` 逐字节一致（docs/refactor_m1_design.md §0.4）。
//!
//! 设计依据：docs/refactor_m4_design.md §3.4 / §9.4 / §9.6 + docs/refactor_m1_design.md §1.4。
use crate::domain::Source;
use crate::persistence::blocking;
use crate::persistence::error::PersistenceError;
use async_trait::async_trait;
use serde_json::{json, Value};

#[async_trait]
pub trait SourceRepository: Send + Sync {
    /// 写入一条货源记录（product_sources 全列），返回 last_insert_rowid。
    async fn insert(s: &Source) -> Result<i64, PersistenceError>;
    /// 读取某商品下的全部货源（按价格升序）。
    async fn list_for_product(product_id: i64) -> Result<Vec<Source>, PersistenceError>;
    /// 按 (product_id, link) 去重查询（add_source 异步路径，手工添加货源用）。
    async fn find_by_link(product_id: i64, link: &str) -> Result<Option<Source>, PersistenceError>;
    /// 按 (product_id, platform, link) 去重查询；link 为空时退化为按平台去重，
    /// 防止无详情链接的拼多多货源被每次补齐反复写新行。
    async fn find_by_platform_link(
        product_id: i64,
        platform: &str,
        link: &str,
    ) -> Result<Option<Source>, PersistenceError>;
    /// 该商品是否已有被选中的货源（selected=1）。用于避免两个平台各写一条 selected=1。
    async fn has_selected(product_id: i64) -> Result<bool, PersistenceError>;
    /// 选中货源：先将该商品下全部货源 selected 置 0，再置指定货源为 1（Tier B 兼容预留）。
    async fn set_selected(product_id: i64, source_id: i64) -> Result<(), PersistenceError>;
    /// 删除单条货源（Tier B 兼容预留）。
    async fn delete(product_id: i64, source_id: i64) -> Result<(), PersistenceError>;
    /// 删除某商品下的全部货源（Tier B 兼容预留）。
    async fn delete_by_product(product_id: i64) -> Result<(), PersistenceError>;
    /// 按 id 读取单条货源（M1 新增）：`SELECT * FROM product_sources WHERE id=?`。
    /// 与原 `pricing_service::select_source` 的 `get_one_vals` 查询逐字节一致。
    async fn get(id: i64) -> Result<Option<Source>, PersistenceError>;
}

/// 构造货源去重查询：以 `(product_id, platform, link)` 为键。
///
/// - `link` 非空：三列精确匹配，不同平台不会互相吞掉同一条链接。
/// - `link` 为空：退化为 `(product_id, platform)`，避免无链接货源每次补齐都新增重复行。
/// - 兼容 `platform` 为空的历史行（按口径不回填）：它们来源不明，按同商品/同链接
///   视为同一货源，否则新一轮采集会在这些行旁边再插一条重复记录。
///
/// 抽成纯函数便于单测 SQL 形态与参数，不依赖 DB 连接。
pub(crate) fn source_dedup_query(
    product_id: i64,
    platform: &str,
    link: &str,
) -> (String, Vec<Value>) {
    const PLATFORM_MATCH: &str = "(platform=? OR platform='' OR platform IS NULL)";
    if link.trim().is_empty() {
        (
            format!(
                "SELECT * FROM product_sources WHERE product_id=? AND {} AND (link='' OR link IS NULL) LIMIT 1",
                PLATFORM_MATCH
            ),
            vec![json!(product_id), json!(platform)],
        )
    } else {
        (
            format!(
                "SELECT * FROM product_sources WHERE product_id=? AND {} AND link=? LIMIT 1",
                PLATFORM_MATCH
            ),
            vec![json!(product_id), json!(platform), json!(link)],
        )
    }
}

pub struct RusqliteSourceRepository;

#[async_trait]
impl SourceRepository for RusqliteSourceRepository {
    async fn insert(s: &Source) -> Result<i64, PersistenceError> {
        // 由领域实体字段构造 16 列 INSERT，缺失值（freight/weight/dims）以 NULL 兜底。
        let to_val = |v: Option<f64>| -> Value {
            match v {
                Some(x) => json!(x),
                None => Value::Null,
            }
        };
        let params: Vec<Value> = vec![
            json!(s.product_id),
            json!(&s.image),
            json!(&s.description),
            json!(&s.images),
            json!(&s.product_name),
            json!(&s.spec),
            json!(s.monthly_sales),
            json!(s.price),
            json!(s.stock),
            json!(s.moq),
            json!(&s.link),
            json!(s.selected),
            to_val(s.freight_price),
            to_val(s.weight_kg),
            to_val(s.length_cm),
            to_val(s.width_cm),
            to_val(s.height_cm),
            json!(&s.shipping_time),
            json!(&s.reference_images),
            json!(serde_json::to_string(&s.skus).unwrap_or_else(|_| "[]".to_string())),
            json!(&s.platform),
        ];
        blocking::execute_vals_result(
            "INSERT INTO product_sources (product_id,image,description,images,product_name,spec,monthly_sales,price,stock,moq,link,selected,freight_price,weight_kg,length_cm,width_cm,height_cm,shipping_time,reference_images,sku_prices,platform) VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)".to_string(),
            params,
        )
        .await
    }

    async fn list_for_product(product_id: i64) -> Result<Vec<Source>, PersistenceError> {
        let rows = blocking::query_vals(
            "SELECT * FROM product_sources WHERE product_id=? ORDER BY price ASC".to_string(),
            vec![json!(product_id)],
        )
        .await?;
        Ok(rows.into_iter().map(|v| Source::from_value(&v)).collect())
    }

    async fn find_by_link(product_id: i64, link: &str) -> Result<Option<Source>, PersistenceError> {
        let rows = blocking::query_vals(
            "SELECT * FROM product_sources WHERE product_id=? AND link=?".to_string(),
            vec![json!(product_id), json!(link)],
        )
        .await?;
        Ok(rows.into_iter().next().map(|v| Source::from_value(&v)))
    }

    async fn find_by_platform_link(
        product_id: i64,
        platform: &str,
        link: &str,
    ) -> Result<Option<Source>, PersistenceError> {
        let (sql, params) = source_dedup_query(product_id, platform, link);
        let rows = blocking::query_vals(sql, params).await?;
        Ok(rows.into_iter().next().map(|v| Source::from_value(&v)))
    }

    async fn has_selected(product_id: i64) -> Result<bool, PersistenceError> {
        let rows = blocking::query_vals(
            "SELECT 1 FROM product_sources WHERE product_id=? AND selected=1 LIMIT 1".to_string(),
            vec![json!(product_id)],
        )
        .await?;
        Ok(!rows.is_empty())
    }

    async fn set_selected(product_id: i64, source_id: i64) -> Result<(), PersistenceError> {
        // 与 select_source 既有两阶段写等价：先全置 0，再置目标为 1。
        blocking::execute_vals_result(
            "UPDATE product_sources SET selected=0 WHERE product_id=?".to_string(),
            vec![json!(product_id)],
        )
        .await?;
        blocking::execute_vals_result(
            "UPDATE product_sources SET selected=1 WHERE id=?".to_string(),
            vec![json!(source_id)],
        )
        .await?;
        Ok(())
    }

    async fn delete(product_id: i64, source_id: i64) -> Result<(), PersistenceError> {
        blocking::execute_vals_result(
            "DELETE FROM product_sources WHERE id=? AND product_id=?".to_string(),
            vec![json!(source_id), json!(product_id)],
        )
        .await?;
        Ok(())
    }

    async fn delete_by_product(product_id: i64) -> Result<(), PersistenceError> {
        blocking::execute_vals_result(
            "DELETE FROM product_sources WHERE product_id=?".to_string(),
            vec![json!(product_id)],
        )
        .await?;
        Ok(())
    }

    async fn get(id: i64) -> Result<Option<Source>, PersistenceError> {
        let rows = blocking::get_one_vals(
            "SELECT * FROM product_sources WHERE id=?".to_string(),
            vec![json!(id)],
        )
        .await?;
        Ok(rows.map(|v| Source::from_value(&v)))
    }
}
