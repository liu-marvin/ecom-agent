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
//!
//! T3-2 扩展：新建任务时固化策略快照与全局成本快照，确保后续修改 Settings 绝不影响历史任务。
use crate::adapters::ozon_russia::builtin_policy_by_id;
use crate::application::collection_orchestrator::CollectionOrchestrator;
use crate::application::selection_policy_service::SelectionPolicyService;
use crate::application::{f, json_or_string, normalize_target_urls, now_str, s};
use crate::config;
use crate::persistence::blocking;
use crate::persistence::repositories::{
    ProductRepository, RusqliteProductRepository, RusqliteSourceRepository, RusqliteTaskRepository,
    SourceRepository, TaskRepository,
};
use crate::rule_engine;
use selection_core::PolicyOverrides;
use serde_json::{json, Value};

/// 解析任务级策略覆盖：兼容 JSON 字符串与对象两种形态。
/// 解析失败直接返回中文错误，绝不静默丢弃非法覆盖。
fn parse_overrides(raw: &Value) -> Result<PolicyOverrides, String> {
    match raw {
        Value::Null => Ok(PolicyOverrides::default()),
        Value::String(s) => {
            let trimmed = s.trim();
            if trimmed.is_empty() || trimmed == "{}" {
                Ok(PolicyOverrides::default())
            } else {
                serde_json::from_str::<PolicyOverrides>(trimmed)
                    .map_err(|e| format!("策略覆盖 strategy_overrides 解析失败：{e}"))
            }
        }
        Value::Object(_) => serde_json::from_value::<PolicyOverrides>(raw.clone())
            .map_err(|e| format!("策略覆盖 strategy_overrides 解析失败：{e}")),
        _ => Err("策略覆盖 strategy_overrides 必须为 JSON 对象".to_string()),
    }
}

/// 将 `Value`（String / Object / Array / Null）规整为数据库存储用 JSON 字符串。
fn json_field_to_str(val: Option<&Value>, fallback: &str) -> String {
    match val {
        Some(Value::String(s)) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                fallback.to_string()
            } else {
                s.clone()
            }
        }
        Some(v @ Value::Object(_)) | Some(v @ Value::Array(_)) => {
            serde_json::to_string(v).unwrap_or_else(|_| fallback.to_string())
        }
        _ => fallback.to_string(),
    }
}

pub struct TaskService;

impl TaskService {
    /// 创建任务（T3-2 扩展：固化策略快照与全局成本快照）。
    ///
    /// 新字段（均可选，兼容旧格式请求）：
    /// - platform: 平台标识，默认 "ozon"
    /// - policy_id: 策略包 ID，默认 "ozon-balanced-v1"
    /// - strategy_overrides: 策略覆盖参数（最低成交利润率、最大跟卖人数等）
    ///
    /// 逻辑：
    /// 1. 校验并加载策略包 + 应用 overrides，生成不可变 policy_snapshot_json 写入 tasks 行
    /// 2. 请求体未传成本/费率/物流商时，自动读取全局 config::load()["pricing"] 固化写入 tasks 行
    /// 3. 确保后续修改 Settings 绝不影响历史任务
    pub async fn create(p: &Value) -> Value {
        // --- 1. 基础字段提取与兼容旧格式 ---
        let name = p.get("name").and_then(|v| v.as_str()).unwrap_or("未命名");
        let target_urls = normalize_target_urls(p.get("target_urls").unwrap_or(&Value::Null));
        let target_count = p.get("target_count").and_then(|v| v.as_i64()).unwrap_or(50);
        let min_profit_margin = p
            .get("min_profit_margin")
            .and_then(|v| v.as_f64())
            .unwrap_or_else(config::default_target_margin);

        // 物流相关（请求体优先，其次全局配置兜底）
        let domestic_logistics = p
            .get("domestic_logistics")
            .and_then(|v| v.as_f64())
            .unwrap_or_else(config::default_domestic_logistics);
        let other_fee = p
            .get("other_fee")
            .and_then(|v| v.as_f64())
            .unwrap_or_else(config::default_other_fee);
        let agent_fee = p
            .get("agent_fee")
            .and_then(|v| v.as_f64())
            .unwrap_or_else(config::default_agent_fee);
        let ad_fee_rate = p
            .get("ad_fee_rate")
            .and_then(|v| v.as_f64())
            .unwrap_or_else(config::default_ad_fee_rate);

        // 新增成本字段（请求体优先，其次全局配置兜底）
        let return_reserve_rate = p
            .get("return_reserve_rate")
            .and_then(|v| v.as_f64())
            .unwrap_or_else(config::default_return_reserve_rate);
        let fx_buffer_rate = p
            .get("fx_buffer_rate")
            .and_then(|v| v.as_f64())
            .unwrap_or_else(config::default_fx_buffer_rate);
        let packaging_fee = p
            .get("packaging_fee")
            .and_then(|v| v.as_f64())
            .unwrap_or_else(config::default_packaging_fee);
        let vat_rate = p
            .get("vat_rate")
            .and_then(|v| v.as_f64())
            .unwrap_or_else(config::vat_rate);

        // 物流商与运输方式（请求体优先，其次全局配置兜底）
        let default_logistics_provider = config::default_logistics_provider();
        let default_shipping_method = config::default_shipping_method();
        let logistics_provider = p
            .get("logistics_provider")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| default_logistics_provider.as_str());
        let shipping_method = p
            .get("shipping_method")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| default_shipping_method.as_str());

        // 定价基准与排序
        // 旧口径「运行（enable_ai=false）」仍以 collection_price 为默认基准；
        // AI采集（enable_ai=true）的 @deal_price 口径完全由策略包 pricing_basis_chain 决定。
        // 不能把默认值改成 deal_price，否则旧链路的 resolve_basis_for 会把未识别的
        // deal_price 落到 P25，破坏「运行作为原口径回退通道」的约定。
        let price_basis = p
            .get("price_basis")
            .and_then(|v| v.as_str())
            .unwrap_or("collection_price");
        let sort_by = p
            .get("sort_by")
            .and_then(|v| v.as_str())
            .unwrap_or("default");

        // 筛选与选品类型
        let filters = p.get("filters").and_then(|v| v.as_str()).unwrap_or("");
        let selection_type = p
            .get("selection_type")
            .and_then(|v| v.as_str())
            .unwrap_or("ai");

        // 自定义规则（兼容字符串与对象）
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

        // 1688 货源配置
        let source_1688_config =
            if let Some(s) = p.get("source_1688_config").and_then(|v| v.as_str()) {
                s.to_string()
            } else {
                p.get("source_1688_config")
                    .map(|v| v.to_string())
                    .unwrap_or_default()
            };

        // --- 2. 策略包快照生成 ---
        let platform = p.get("platform").and_then(|v| v.as_str()).unwrap_or("ozon");
        let policy_id = p
            .get("policy_id")
            .and_then(|v| v.as_str())
            .unwrap_or("ozon-balanced-v1");
        let strategy_overrides = p
            .get("strategy_overrides")
            .cloned()
            .unwrap_or_else(|| json!({}));
        let strategy_overrides_json = json_field_to_str(Some(&strategy_overrides), "{}");

        // 加载策略包并应用覆盖；策略不存在或覆盖非法必须直接拒绝建单，禁止静默换策略。
        let policy_snapshot_json =
            match Self::build_policy_snapshot(platform, policy_id, &strategy_overrides).await {
                Ok(snapshot) => snapshot,
                Err(e) => return json!({ "error": e }),
            };

        // --- 3. 执行插入（包含所有新列）---
        let sql = "INSERT INTO tasks \
            (name,target_urls,target_count,min_profit_margin,intl_logistics,domestic_logistics,other_fee,agent_fee,category_commission_rate,ad_fee_rate,price_basis,sort_by,filters,selection_type,custom_rules,source_1688_config,logistics_provider,shipping_method,package_weight,category_id,status,created_at,platform,policy_id,policy_snapshot_json,strategy_overrides,funnel_stats_json,return_reserve_rate,fx_buffer_rate,packaging_fee,vat_rate) \
            VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)";
        // M1：经 persistence::blocking（spawn_blocking）隔离阻塞 I/O；SQL 与改造前逐字节一致。
        let id = blocking::execute_vals(
            sql.to_string(),
            vec![
                json!(name),
                json!(target_urls),
                json!(target_count),
                json!(min_profit_margin),
                json!(0.0), // intl_logistics 由采集时自动计算
                json!(domestic_logistics),
                json!(other_fee),
                json!(agent_fee),
                json!(0.0), // category_commission_rate 由采集时按面板/本地费率表确定
                json!(ad_fee_rate),
                json!(price_basis),
                json!(sort_by),
                json!(filters),
                json!(selection_type),
                json!(custom_rules),
                json!(source_1688_config),
                json!(logistics_provider),
                json!(shipping_method),
                json!(0.0), // package_weight
                json!(0),   // category_id
                json!("idle"),
                json!(now_str()),
                // T3-2 新增列
                json!(platform),
                json!(policy_id),
                json!(policy_snapshot_json),
                json!(strategy_overrides_json),
                json!("{}"), // funnel_stats_json
                json!(return_reserve_rate),
                json!(fx_buffer_rate),
                json!(packaging_fee),
                json!(vat_rate),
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
        // T3-2：复制新列（不复制 funnel_stats_json，重新开始统计）
        let sql = "INSERT INTO tasks \
            (name,target_urls,target_count,min_profit_margin,intl_logistics,domestic_logistics,other_fee,agent_fee,category_commission_rate,ad_fee_rate,price_basis,sort_by,filters,selection_type,custom_rules,source_1688_config,logistics_provider,shipping_method,package_weight,category_id,status,created_at,platform,policy_id,policy_snapshot_json,strategy_overrides,funnel_stats_json,return_reserve_rate,fx_buffer_rate,packaging_fee,vat_rate) \
            VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)";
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
                // T3-2 新增列（复制策略与成本快照，funnel 归零）
                json!(t.get("platform").and_then(|v| v.as_str()).unwrap_or("ozon")),
                json!(t
                    .get("policy_id")
                    .and_then(|v| v.as_str())
                    .unwrap_or("ozon-balanced-v1")),
                json!(json_field_to_str(t.get("policy_snapshot_json"), "{}")),
                json!(json_field_to_str(t.get("strategy_overrides"), "{}")),
                json!("{}"), // funnel_stats_json 重新开始
                json!(f(&t, "return_reserve_rate")),
                json!(f(&t, "fx_buffer_rate")),
                json!(f(&t, "packaging_fee")),
                json!(f(&t, "vat_rate")),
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
        // 选品 v2：同步清理该任务的拦截池记录，避免残留孤儿行。
        if let Err(e) = blocking::execute_vals(
            "DELETE FROM selection_rejections WHERE task_id=?".to_string(),
            vec![json!(id)],
        )
        .await
        {
            log::warn!("[task_service] 清理任务 {} 拦截记录失败: {}", id, e);
        }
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

    /// 构建策略快照 JSON：加载策略包 + 应用 overrides。
    /// 策略不存在 / 数据库失败 / 覆盖非法均返回中文错误，绝不静默兜底成默认策略。
    async fn build_policy_snapshot(
        platform: &str,
        policy_id: &str,
        overrides: &Value,
    ) -> Result<String, String> {
        // 首先尝试从内置策略获取（避免测试时的数据库连接问题）
        let mut policy = if platform == "ozon" {
            builtin_policy_by_id(policy_id)
        } else {
            None
        };

        // 如果不是内置策略或平台不是 ozon，尝试从数据库加载自定义策略
        if policy.is_none() {
            let service =
                SelectionPolicyService::instance().map_err(|e| format!("加载策略服务失败：{e}"))?;
            let ctx = platform_spi::ExecutionContext::local_default();
            let policies = service
                .list(&ctx, Some(platform))
                .await
                .map_err(|e| format!("加载策略包列表失败：{e}"))?;
            policy = policies
                .into_iter()
                .find(|p| p.policy.policy_id == policy_id)
                .map(|p| p.policy);
        }

        let policy =
            policy.ok_or_else(|| format!("策略包 {policy_id} 不存在或不属于平台 {platform}"))?;

        // 应用任务级覆盖：必须走 selection-core 的 with_overrides 语义，
        // 把覆盖项写入对应门禁规则（而不是把覆盖键平铺到策略顶层，那样不会生效）。
        let typed_overrides = parse_overrides(overrides)?;
        let derived = policy
            .with_overrides(&typed_overrides)
            .map_err(|e| format!("策略覆盖参数无效：{e}"))?;
        serde_json::to_string(&derived).map_err(|e| format!("序列化策略快照失败：{e}"))
    }
}
