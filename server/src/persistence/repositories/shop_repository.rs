//! 店铺 Repository：Tier A 异步路径（上架读取店铺）。
//!
//! 零开销 unit struct `RusqliteShopRepository`：复用 `db::db()` 静态连接。
//! `create`/`delete` 为 Tier B 兼容预留（shop_service 同步方法暂留 db::*，待 M1 迁移）。
//!
//! 设计依据：docs/refactor_m4_design.md §3.4 / §9.2 / §9.3。
use crate::domain::Shop;
use crate::persistence::blocking;
use crate::persistence::error::PersistenceError;
use async_trait::async_trait;
use serde_json::json;

#[async_trait]
pub trait ShopRepository: Send + Sync {
    /// 列出全部店铺（按 id 降序）。
    async fn list() -> Result<Vec<Shop>, PersistenceError>;
    /// 按 id 读取单个店铺。
    async fn get(id: i64) -> Result<Option<Shop>, PersistenceError>;
    /// 新建店铺（Tier B 兼容预留，与 shop_service::create 语义一致）。
    async fn create(s: &Shop) -> Result<i64, PersistenceError>;
    /// 删除店铺，返回受影响行数（0 = 记录不存在）。
    async fn delete(id: i64) -> Result<usize, PersistenceError>;
}

pub struct RusqliteShopRepository;

#[async_trait]
impl ShopRepository for RusqliteShopRepository {
    async fn list() -> Result<Vec<Shop>, PersistenceError> {
        let rows = blocking::query_vals("SELECT * FROM shops ORDER BY id DESC".to_string(), vec![])
            .await?;
        Ok(rows.into_iter().map(|v| Shop::from_value(&v)).collect())
    }

    async fn get(id: i64) -> Result<Option<Shop>, PersistenceError> {
        let rows = blocking::query_vals(
            "SELECT * FROM shops WHERE id=?".to_string(),
            vec![json!(id)],
        )
        .await?;
        Ok(rows.into_iter().next().map(|v| Shop::from_value(&v)))
    }

    async fn create(s: &Shop) -> Result<i64, PersistenceError> {
        blocking::execute_vals_result(
            "INSERT INTO shops (name, client_id, api_key) VALUES (?,?,?)".to_string(),
            vec![json!(&s.name), json!(&s.client_id), json!(&s.api_key)],
        )
        .await
    }

    async fn delete(id: i64) -> Result<usize, PersistenceError> {
        let changed = blocking::execute_vals_result(
            "DELETE FROM shops WHERE id=?".to_string(),
            vec![json!(id)],
        )
        .await?;
        // SQLite 的 changes() 恒为非负；`max(0)` 防御驱动层异常返回值。
        Ok(changed.max(0) as usize)
    }
}
