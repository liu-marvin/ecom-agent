//! 任务用例服务：任务的增删查改与停止。
//! 原 `lib.rs` 的 `create_task`/`list_tasks`/`get_task`/`copy_task`/`delete_task`/`stop_task`。
//!
//! M1（Full）：5 个同步方法改为 async，28 个 Tier B `db::` 调用迁移到 M4 Repository /
//! `persistence::blocking`（经 spawn_blocking 隔离阻塞 I/O，闭环评审 D2）。行为等价：
//! SQL 文本与参数与 M1 前逐字节一致。
//!
//! 注：`create`/`copy` 的 22 列固定 INSERT 与 `TaskRepository::create`（按 `to_value()` 动态列集）
//! 不等价，故此处保留原 SQL 经 `persistence::blocking`（spawn_blocking）执行；`delete` 内
//! 取「某任务全部商品 id」的 SELECT 与原 `list_for_task(None)`（仅 pending/partial）不等价，
//! 亦保留原 SQL 经 `blocking`。其余点复用既有 Repository 方法。
//! 设计依据：docs/refactor_m1_design.md §0.4 / §8。
use crate::application::collection_orchestrator::CollectionOrchestrator;
use crate::application::{f, json_or_string, normalize_target_urls, now_str, s};
use crate::persistence::blocking;
use crate::persistence::repositories::{
    ProductRepository, RusqliteProductRepository, RusqliteSourceRepository, RusqliteTaskRepository,
    SourceRepository, TaskRepository,
};
use crate::rule_engine;
use serde_json::{json, Value};

pub struct TaskService;

impl TaskService {
    pub async fn create(p: &Value) -> Value {
        let provider = p
            .get("logistics_provider")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        let method = p
            .get("shipping_method")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        let custom_rules = if let Some(s) = p.get("custom_rules").and_then(|v| v.as_str()) {
            s.to_string()
        } else {
            p.get("custom_rules")
                .map(|v| v.to_string())
                .unwrap_or_default()
        };

        // 校验自定义规则 JSON 的合法性（类型、范围、枚举值等）。
        // 非法规则直接拒绝创建，避免后续任务运行时出现不可预期的过滤行为。
        let rules_value: Value = json_or_string(p, "custom_rules");
        let rule_errors = rule_engine::validate_custom_rules(&rules_value);
        if !rule_errors.is_empty() {
            return json!({
                "error": format!("自定义规则校验失败：{}", rule_errors.join("；"))
            });
        }

        let source_1688_config =
            if let Some(s) = p.get("source_1688_config").and_then(|v| v.as_str()) {
                s.to_string()
            } else {
                p.get("source_1688_config")
                    .map(|v| v.to_string())
                    .unwrap_or_default()
            };
        let sql = "INSERT INTO tasks \
            (name,target_urls,target_count,min_profit_margin,intl_logistics,domestic_logistics,other_fee,agent_fee,category_commission_rate,ad_fee_rate,price_basis,sort_by,filters,selection_type,custom_rules,source_1688_config,logistics_provider,shipping_method,package_weight,category_id,status,created_at) \
            VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)";
        // M1：经 persistence::blocking（spawn_blocking）隔离阻塞 I/O；SQL 与改造前逐字节一致。
        let id = blocking::execute_vals(
            sql.to_string(),
            vec![
                json!(p.get("name").and_then(|v| v.as_str()).unwrap_or("未命名")),
                json!(normalize_target_urls(
                    p.get("target_urls").unwrap_or(&Value::Null)
                )),
                json!(p.get("target_count").and_then(|v| v.as_i64()).unwrap_or(50)),
                json!(p
                    .get("min_profit_margin")
                    .and_then(|v| v.as_f64())
                    .unwrap_or(0.3)),
                json!(0.0), // intl_logistics 由采集时自动计算
                json!(p
                    .get("domestic_logistics")
                    .and_then(|v| v.as_f64())
                    .unwrap_or(0.0)),
                json!(p.get("other_fee").and_then(|v| v.as_f64()).unwrap_or(0.0)),
                json!(p.get("agent_fee").and_then(|v| v.as_f64()).unwrap_or(0.0)),
                json!(0.0), // category_commission_rate 由采集时按面板/本地费率表确定
                // 此前硬编码 0.0 抹掉了用户在任务里设置的广告费率与 tasks 表 DEFAULT 0.05。
                json!(p.get("ad_fee_rate").and_then(|v| v.as_f64()).unwrap_or(0.05)),
                json!(p
                    .get("price_basis")
                    .and_then(|v| v.as_str())
                    .unwrap_or("collection_price")),
                json!(p
                    .get("sort_by")
                    .and_then(|v| v.as_str())
                    .unwrap_or("default")),
                json!(p.get("filters").and_then(|v| v.as_str()).unwrap_or("")),
                json!(p
                    .get("selection_type")
                    .and_then(|v| v.as_str())
                    .unwrap_or("ai")),
                json!(custom_rules),
                json!(source_1688_config),
                json!(provider),
                json!(method),
                json!(0.0),
                json!(0),
                json!("idle"),
                json!(now_str()),
            ],
        )
        .await
        .unwrap_or(0);
        Self::get(id).await.unwrap_or(json!({}))
    }

    pub async fn list() -> Vec<Value> {
        // M1：经 TaskRepository::list（spawn_blocking）隔离阻塞 I/O；SQL 与原查询逐字节一致。
        match RusqliteTaskRepository::list().await {
            Ok(tasks) => tasks.into_iter().map(|t| t.to_value()).collect(),
            Err(e) => {
                log::warn!("[task_service] 读取任务列表失败: {}", e);
                Vec::new()
            }
        }
    }

    pub async fn get(id: i64) -> Option<Value> {
        // M1：经 TaskRepository::get（spawn_blocking）隔离阻塞 I/O；SQL 与原查询逐字节一致。
        match RusqliteTaskRepository::get(id).await {
            Ok(Some(t)) => Some(t.to_value()),
            Ok(None) => None,
            Err(e) => {
                log::warn!("[task_service] 读取任务 {} 失败: {}", id, e);
                None
            }
        }
    }

    pub async fn copy(id: i64) -> Value {
        let t = match Self::get(id).await {
            Some(t) => t,
            None => return json!({ "error": "task not found" }),
        };
        let sql = "INSERT INTO tasks \
            (name,target_urls,target_count,min_profit_margin,intl_logistics,domestic_logistics,other_fee,agent_fee,category_commission_rate,ad_fee_rate,price_basis,sort_by,filters,selection_type,custom_rules,source_1688_config,logistics_provider,shipping_method,package_weight,category_id,status,created_at) \
            VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)";
        // M1：经 persistence::blocking（spawn_blocking）隔离阻塞 I/O；SQL 与原查询逐字节一致。
        let new_id = blocking::execute_vals(
            sql.to_string(),
            vec![
                json!(format!(
                    "{} (副本)",
                    t.get("name").and_then(|v| v.as_str()).unwrap_or("")
                )),
                json!(t
                    .get("target_urls")
                    .cloned()
                    .unwrap_or(Value::String(String::new()))),
                json!(t.get("target_count").and_then(|v| v.as_i64()).unwrap_or(50)),
                json!(f(&t, "min_profit_margin")),
                json!(f(&t, "intl_logistics")),
                json!(f(&t, "domestic_logistics")),
                json!(f(&t, "other_fee")),
                json!(f(&t, "agent_fee")),
                json!(f(&t, "category_commission_rate")),
                json!(f(&t, "ad_fee_rate")),
                json!(t
                    .get("price_basis")
                    .and_then(|v| v.as_str())
                    .unwrap_or("collection_price")),
                json!(t
                    .get("sort_by")
                    .and_then(|v| v.as_str())
                    .unwrap_or("default")),
                json!(t.get("filters").and_then(|v| v.as_str()).unwrap_or("")),
                json!(t
                    .get("selection_type")
                    .and_then(|v| v.as_str())
                    .unwrap_or("ai")),
                json!(t
                    .get("custom_rules")
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string())
                    .unwrap_or_else(|| t["custom_rules"].to_string())),
                json!(t
                    .get("source_1688_config")
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string())
                    .unwrap_or_else(|| t["source_1688_config"].to_string())),
                json!(t
                    .get("logistics_provider")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")),
                json!(t
                    .get("shipping_method")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")),
                json!(f(&t, "package_weight")),
                json!(t.get("category_id").and_then(|v| v.as_i64()).unwrap_or(0)),
                json!("idle"),
                json!(now_str()),
            ],
        )
        .await
        .unwrap_or(0);
        Self::get(new_id).await.unwrap_or(json!({}))
    }

    pub async fn delete(id: i64) {
        // M1：经 TaskRepository::delete（spawn_blocking）隔离阻塞 I/O。
        let _ = RusqliteTaskRepository::delete(id).await;
        // 同时清理其采集箱商品与货源。
        // 取「某任务下全部商品 id」的 SELECT 与原 list_for_task(None)（仅 pending/partial）不等价，
        // 故保留原 SQL 经 persistence::blocking（spawn_blocking）执行，逐字节一致。
        let products = blocking::query_vals(
            "SELECT id FROM collected_products WHERE task_id=?".to_string(),
            vec![json!(id)],
        )
        .await
        .unwrap_or_default();
        for p in products {
            if let Some(pid) = p["id"].as_i64() {
                // M1：经 SourceRepository::delete_by_product（spawn_blocking）。
                let _ = RusqliteSourceRepository::delete_by_product(pid).await;
            }
        }
        // M1：经 ProductRepository::delete_by_task（spawn_blocking）。
        let _ = RusqliteProductRepository::delete_by_task(id).await;
    }

    /// 停止正在运行的任务。
    /// 将全局取消标志置位，并立即把数据库状态更新为 stopped，使前端能即时感知。
    pub async fn stop(id: i64) -> Value {
        let t = match Self::get(id).await {
            Some(t) => t,
            None => return json!({ "ok": false, "error": "task not found" }),
        };
        if s(&t, "status") != "running" {
            return json!({ "ok": false, "error": "只能停止运行中的任务" });
        }
        let flagged = CollectionOrchestrator::signal_cancel(id).await;
        if flagged {
            // M1：async 路径（stop 为 async fn），经 TaskRepository（spawn_blocking）隔离 D2。
            let now = now_str();
            let _ = RusqliteTaskRepository::mark_stopped(id, &now).await;
            log::info!("[stop_task] 任务 {} 已收到停止信号", id);
            json!({ "ok": true, "status": "stopped" })
        } else {
            json!({ "ok": false, "error": "任务未在运行或已结束" })
        }
    }
}
