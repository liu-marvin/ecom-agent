//! 商品 Repository：Tier A 异步路径（选品落库 / 货源回写 / 核价回写 / 上架标记）。
//!
//! 零开销 unit struct `RusqliteProductRepository`：复用 `db::db()` 静态连接。
//! 插入经 `raw` 兜底（collected_products 50+ 列），保证不丢字段（docs/refactor_m4_design.md §7.5）。
//!
//! M1（Full）新增 3 个方法：`count` / `list_filtered` / `recompute_pricing`，
//! SQL 与 `pricing_service` 原 `db::` 调用逐字节一致（见 docs/refactor_m1_design.md §0.4）。
//!
//! 设计依据：docs/refactor_m4_design.md §3.4 / §9.4 / §9.5 / §9.6 + docs/refactor_m1_design.md §1.4。
use crate::domain::Product;
use crate::persistence::blocking;
use crate::persistence::error::PersistenceError;
use async_trait::async_trait;
use serde_json::{json, Value};

#[async_trait]
pub trait ProductRepository: Send + Sync {
    async fn get(id: i64) -> Result<Option<Product>, PersistenceError>;
    /// 取某任务下的商品：`product_ids=Some(ids)` 按指定 ids 查询；
    /// `product_ids=None` 取 `source_status IN ('pending','partial')` 的商品（延迟补全场景）。
    async fn list_for_task(
        task_id: i64,
        product_ids: Option<Vec<i64>>,
    ) -> Result<Vec<Product>, PersistenceError>;
    /// 选品落库（sourcing_service::insert_product 经 raw 兜底）。
    async fn insert(p: &Product) -> Result<i64, PersistenceError>;
    async fn find_id_by_task_sku(task_id: i64, sku: i64) -> Result<Option<i64>, PersistenceError>;
    async fn count_for_task(task_id: i64) -> Result<i64, PersistenceError>;
    /// 货源回写（recompute_source_pricing）。
    async fn apply_source(id: i64, patch: &Product) -> Result<(), PersistenceError>;
    /// 核价回写（pricing_service::update）。
    async fn update_pricing(id: i64, patch: &Product) -> Result<(), PersistenceError>;
    /// 上架标记 listing_status='listed'。
    async fn mark_listed(id: i64) -> Result<(), PersistenceError>;
    async fn delete(id: i64) -> Result<(), PersistenceError>;
    async fn delete_by_task(task_id: i64) -> Result<(), PersistenceError>;
    /// 统计符合条件的商品总数（M1 新增）：`SELECT COUNT(*) as c FROM collected_products {where_sql}`。
    /// 与原 `pricing_service::list` 的 `COUNT(*)` 查询逐字节一致。
    async fn count(where_sql: String, params: Vec<Value>) -> Result<i64, PersistenceError>;
    /// 动态 WHERE + 排序 + 分页查询（M1 新增），等价于原 `list_products` 全量查询：
    /// `SELECT * FROM collected_products {where_sql} ORDER BY {order_by} LIMIT ? OFFSET ?`。
    /// 注意：区别于 `list_for_task`（仅固定 task_id + source_status 过滤），本方法保留原动态查询语义。
    async fn list_filtered(
        where_sql: String,
        params: Vec<Value>,
        order_by: String,
        limit: i64,
        offset: i64,
    ) -> Result<Vec<Product>, PersistenceError>;
    /// 仅回写核价三列（M1 新增）：`UPDATE collected_products SET source_price=?,my_price=?,profit_margin=? WHERE id=?`。
    /// 区别于 `update_pricing`（6 列：price_basis/pricing_scope/source_price/my_price/profit_margin/competitor_profit），
    /// 用于 `select_source` 的 recompute 场景（只重算 3 列，不覆盖 price_basis/competitor_profit）。
    async fn recompute_pricing(
        id: i64,
        source_price: f64,
        my_price: f64,
        profit_margin: f64,
        pricing_decision: &str,
        pricing_warnings: &str,
        breakeven_price: f64,
    ) -> Result<(), PersistenceError>;
}

pub struct RusqliteProductRepository;

#[async_trait]
impl ProductRepository for RusqliteProductRepository {
    async fn get(id: i64) -> Result<Option<Product>, PersistenceError> {
        let rows = blocking::query_vals(
            "SELECT * FROM collected_products WHERE id=?".to_string(),
            vec![json!(id)],
        )
        .await?;
        Ok(rows.into_iter().next().map(|v| Product::from_value(&v)))
    }

    async fn list_for_task(
        task_id: i64,
        product_ids: Option<Vec<i64>>,
    ) -> Result<Vec<Product>, PersistenceError> {
        let (sql, params) = match product_ids {
            Some(ids) if !ids.is_empty() => {
                let placeholders = ids.iter().map(|_| "?").collect::<Vec<_>>().join(",");
                let mut p = vec![json!(task_id)];
                for id in &ids {
                    p.push(json!(id));
                }
                (
                    format!(
                        "SELECT * FROM collected_products WHERE task_id=? AND id IN ({})",
                        placeholders
                    ),
                    p,
                )
            }
            _ => (
                "SELECT * FROM collected_products WHERE task_id=? AND source_status IN ('pending','partial')".to_string(),
                vec![json!(task_id)],
            ),
        };
        let rows = blocking::query_vals(sql, params).await?;
        Ok(rows.into_iter().map(|v| Product::from_value(&v)).collect())
    }

    async fn insert(p: &Product) -> Result<i64, PersistenceError> {
        let row = p.to_value();
        let obj = match &row {
            Value::Object(m) => m,
            _ => return Err(PersistenceError::Mapping("product 无法序列化为行".into())),
        };
        let cols: Vec<String> = obj.keys().cloned().collect();
        let placeholders = cols.iter().map(|_| "?").collect::<Vec<_>>().join(",");
        let params: Vec<Value> = obj.values().cloned().collect();
        let sql = format!(
            "INSERT INTO collected_products ({}) VALUES ({})",
            cols.join(","),
            placeholders
        );
        blocking::execute_vals_result(sql, params).await
    }

    async fn find_id_by_task_sku(task_id: i64, sku: i64) -> Result<Option<i64>, PersistenceError> {
        let row = blocking::get_one_vals(
            "SELECT id FROM collected_products WHERE task_id=? AND sku=? ORDER BY id LIMIT 1"
                .to_string(),
            vec![json!(task_id), json!(sku)],
        )
        .await?;
        Ok(row.and_then(|v| v.get("id").and_then(|id| id.as_i64())))
    }

    async fn count_for_task(task_id: i64) -> Result<i64, PersistenceError> {
        let row = blocking::get_one_vals(
            "SELECT COUNT(*) AS c FROM collected_products WHERE task_id=?".to_string(),
            vec![json!(task_id)],
        )
        .await?;
        Ok(row
            .and_then(|v| v.get("c").and_then(|c| c.as_i64()))
            .unwrap_or(0))
    }

    async fn apply_source(id: i64, patch: &Product) -> Result<(), PersistenceError> {
        let to_val = |v: Option<f64>| -> Value {
            match v {
                Some(x) => json!(x),
                None => Value::Null,
            }
        };
        let params = vec![
            json!(patch.source_price),
            to_val(patch.source_freight_price),
            to_val(patch.weight_kg),
            to_val(patch.length_cm),
            to_val(patch.width_cm),
            to_val(patch.height_cm),
            json!(patch.intl_logistics),
            json!(patch.tail_logistics),
            json!(patch.category_commission_rate),
            json!(patch.ad_fee_rate),
            json!(patch.my_price),
            json!(patch.profit_margin),
            json!(patch.competitor_profit),
            json!(patch.pricing_decision),
            json!(patch.pricing_warnings),
            json!(patch.breakeven_price),
            to_val(patch.hypothetical_price_cny),
            to_val(patch.hypothetical_profit_cny),
            to_val(patch.hypothetical_margin),
            json!(patch.description),
            json!(serde_json::to_string(&patch.images).unwrap_or_else(|_| "[]".to_string())),
            json!(serde_json::to_string(&patch.reference_image_urls)
                .unwrap_or_else(|_| "[]".to_string())),
            json!(patch.source_status),
            json!(id),
        ];
        blocking::execute_vals_result(
            "UPDATE collected_products SET price_basis='follow_lowest', source_price=?, source_freight_price=?, weight_kg=?, length_cm=?, width_cm=?, height_cm=?, intl_logistics=?, tail_logistics=?, category_commission_rate=?, ad_fee_rate=?, my_price=?, profit_margin=?, competitor_profit=?, pricing_decision=?, pricing_warnings=?, breakeven_price=?, hypothetical_price_cny=?, hypothetical_profit_cny=?, hypothetical_margin=?, description=?, images=?, reference_image_urls=?, source_status=? WHERE id=?".to_string(),
            params,
        )
        .await?;
        Ok(())
    }

    async fn update_pricing(id: i64, patch: &Product) -> Result<(), PersistenceError> {
        let to_val = |v: Option<f64>| -> Value {
            match v {
                Some(x) => json!(x),
                None => Value::Null,
            }
        };
        let params = vec![
            json!(patch.price_basis),
            json!(patch.pricing_scope),
            json!(patch.source_price),
            json!(patch.my_price),
            json!(patch.profit_margin),
            json!(patch.competitor_profit),
            json!(patch.pricing_decision),
            json!(patch.pricing_warnings),
            json!(patch.breakeven_price),
            to_val(patch.deal_price_rub),
            to_val(patch.deal_price_cny),
            json!(patch.deal_price_source),
            to_val(patch.hypothetical_price_cny),
            to_val(patch.hypothetical_profit_cny),
            to_val(patch.hypothetical_margin),
            json!(id),
        ];
        blocking::execute_vals_result(
            "UPDATE collected_products SET price_basis=?, pricing_scope=?, source_price=?, my_price=?, profit_margin=?, competitor_profit=?, pricing_decision=?, pricing_warnings=?, breakeven_price=?, deal_price_rub=?, deal_price_cny=?, deal_price_source=?, hypothetical_price_cny=?, hypothetical_profit_cny=?, hypothetical_margin=? WHERE id=?".to_string(),
            params,
        )
        .await?;
        Ok(())
    }

    async fn mark_listed(id: i64) -> Result<(), PersistenceError> {
        blocking::execute_vals_result(
            "UPDATE collected_products SET listing_status='listed' WHERE id=?".to_string(),
            vec![json!(id)],
        )
        .await?;
        Ok(())
    }

    async fn delete(id: i64) -> Result<(), PersistenceError> {
        blocking::execute_vals_result(
            "DELETE FROM collected_products WHERE id=?".to_string(),
            vec![json!(id)],
        )
        .await?;
        Ok(())
    }

    async fn delete_by_task(task_id: i64) -> Result<(), PersistenceError> {
        blocking::execute_vals_result(
            "DELETE FROM collected_products WHERE task_id=?".to_string(),
            vec![json!(task_id)],
        )
        .await?;
        Ok(())
    }

    async fn count(where_sql: String, params: Vec<Value>) -> Result<i64, PersistenceError> {
        let sql = format!("SELECT COUNT(*) as c FROM collected_products {}", where_sql);
        let row = blocking::get_one_vals(sql, params).await?;
        let c = row
            .and_then(|v| v.get("c").and_then(|x| x.as_i64()))
            .unwrap_or(0);
        Ok(c)
    }

    async fn list_filtered(
        where_sql: String,
        params: Vec<Value>,
        order_by: String,
        limit: i64,
        offset: i64,
    ) -> Result<Vec<Product>, PersistenceError> {
        let mut data_params = params;
        data_params.push(json!(limit));
        data_params.push(json!(offset));
        let sql = format!(
            "SELECT * FROM collected_products {} ORDER BY {} LIMIT ? OFFSET ?",
            where_sql, order_by
        );
        let rows = blocking::query_vals(sql, data_params).await?;
        Ok(rows.into_iter().map(|v| Product::from_value(&v)).collect())
    }

    async fn recompute_pricing(
        id: i64,
        source_price: f64,
        my_price: f64,
        profit_margin: f64,
        pricing_decision: &str,
        pricing_warnings: &str,
        breakeven_price: f64,
    ) -> Result<(), PersistenceError> {
        blocking::execute_vals_result(
            "UPDATE collected_products SET source_price=?, my_price=?, profit_margin=?, pricing_decision=?, pricing_warnings=?, breakeven_price=? WHERE id=?"
                .to_string(),
            vec![
                json!(source_price),
                json!(my_price),
                json!(profit_margin),
                json!(pricing_decision),
                json!(pricing_warnings),
                json!(breakeven_price),
                json!(id),
            ],
        )
        .await?;
        Ok(())
    }
}
