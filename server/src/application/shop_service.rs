//! 店铺用例服务：店铺的增删查。
//! 原 `lib.rs` 的 `list_shops`/`create_shop`/`delete_shop`。
//!
//! M1（Full）：3 个同步方法改为 async，Tier B `db::` 调用迁移到 M4 Repository /
//! `persistence::blocking`（经 spawn_blocking 隔离阻塞 I/O，闭环评审 D2）。行为等价：
//! SQL 与响应形态与 M1 前逐字节一致。
//!
//! 注：`list` 仅 SELECT `id,name,client_id,created_at`（避免经 `ShopRepository::list` 的
//! `SELECT *` 泄漏 api_key）；`create` 仍写入 `created_at`（区别于 `ShopRepository::create`
//! 省略 created_at）。此二处保留原 SQL 经 `persistence::blocking` 执行，逐字节一致。
//! 设计依据：docs/refactor_m1_design.md §0.4 / §8。
use crate::application::now_str;
use crate::persistence::blocking;
use crate::persistence::repositories::{RusqliteShopRepository, ShopRepository};
use serde_json::{json, Value};

pub struct ShopService;

impl ShopService {
    pub async fn list() -> Vec<Value> {
        // M1：经 persistence::blocking（spawn_blocking）隔离阻塞 I/O；
        // 仍仅 SELECT id,name,client_id,created_at（与改造前一致，避免泄漏 api_key）。
        let rows = blocking::query_vals(
            "SELECT id,name,client_id,created_at,default_warehouse_id,default_initial_stock FROM shops ORDER BY id DESC".to_string(),
            vec![],
        )
        .await
        .unwrap_or_default();
        rows.into_iter()
            .map(|mut r| {
                let has = r
                    .get("client_id")
                    .and_then(|v| v.as_str())
                    .map(|s| !s.is_empty())
                    .unwrap_or(false);
                r["has_key"] = json!(has);
                r
            })
            .collect()
    }

    /// 更新店铺的「上架成功自动下发库存」配置：默认仓库 ID 与初始库存数。
    /// `initial_stock=0` 表示关闭自动下发。仅更新这两列，不动凭据。
    pub async fn update_stock_config(id: i64, warehouse_id: i64, initial_stock: i64) -> Value {
        let result = blocking::execute_vals_result(
            "UPDATE shops SET default_warehouse_id=?, default_initial_stock=? WHERE id=?"
                .to_string(),
            vec![json!(warehouse_id), json!(initial_stock), json!(id)],
        )
        .await;
        match result {
            Ok(_) => json!({
                "ok": true,
                "id": id,
                "default_warehouse_id": warehouse_id,
                "default_initial_stock": initial_stock,
            }),
            Err(e) => json!({ "ok": false, "error": e.to_string() }),
        }
    }

    pub async fn create(name: &str, client_id: &str, api_key: &str) -> Value {
        let now = now_str();
        // M1：经 persistence::blocking（spawn_blocking）隔离阻塞 I/O；
        // 仍写入 created_at（与改造前一致；ShopRepository::create 不写 created_at，故走 blocking）。
        let id = blocking::execute_vals(
            "INSERT INTO shops (name,client_id,api_key,created_at) VALUES (?,?,?,?)".to_string(),
            vec![json!(name), json!(client_id), json!(api_key), json!(now)],
        )
        .await
        .unwrap_or(0);
        json!({
            "id": id,
            "name": name,
            "client_id": client_id,
            "has_key": !api_key.is_empty(),
            "created_at": now
        })
    }

    /// 删除店铺并返回受影响行数（0 = 记录不存在）。
    ///
    /// 不再吞掉仓储错误：删除失败必须让上层拿到原因，否则前端只能看到
    /// 「点了一下没反应 / 提示已删除但列表还在」。
    pub async fn delete(id: i64) -> Result<usize, String> {
        RusqliteShopRepository::delete(id)
            .await
            .map_err(|e| format!("删除店铺失败: {}", e))
    }
}
