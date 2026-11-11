//! 任务领域实体：`tasks` 表行映射。
//!
//! `raw: Value` 兜底策略（docs/refactor_m4_design.md §3.1 / §7.5）：
//! - `from_value(v)` 解析已建模字段，并把整行作为 `raw` 保存；
//! - `to_value()` 直接返回 `raw`，保证 30+ 列 round-trip 不丢字段（宽表演进期安全）。
//!   插入场景由调用方构造完整 `raw`（含全部列），因此 `to_value` 即为完整行。
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Task {
    pub id: i64,
    pub name: String,
    pub target_urls: Vec<String>,
    pub target_count: i64,
    pub min_profit_margin: f64,
    pub intl_logistics: f64,
    pub domestic_logistics: f64,
    pub other_fee: f64,
    pub agent_fee: f64,
    pub category_commission_rate: f64,
    pub ad_fee_rate: f64,
    pub price_basis: String,
    pub sort_by: String,
    pub filters: Value,
    pub selection_type: String,
    pub custom_rules: Value,
    pub source_1688_config: Value,
    pub logistics_provider: String,
    pub shipping_method: String,
    pub package_weight: f64,
    pub category_id: i64,
    pub status: String,
    pub progress: f64,
    pub processed: i64,
    pub total: i64,
    pub log: String,
    pub error_msg: String,
    pub started_at: Option<String>,
    pub finished_at: Option<String>,
    pub created_at: Option<String>,
    /// 未建模列的兜底（M4 过渡期）：写入时以 raw 为基底，保证 round-trip 不丢字段。
    pub raw: Value,
}

impl Task {
    pub fn from_value(v: &Value) -> Self {
        let obj = v.as_object();
        let get_str = |k: &str| -> String {
            obj.and_then(|m| m.get(k))
                .and_then(|x| x.as_str())
                .unwrap_or("")
                .to_string()
        };
        let get_i64 = |k: &str| -> i64 {
            obj.and_then(|m| m.get(k))
                .and_then(|x| x.as_i64())
                .unwrap_or(0)
        };
        let get_f64 = |k: &str| -> f64 {
            obj.and_then(|m| m.get(k))
                .and_then(|x| x.as_f64())
                .unwrap_or(0.0)
        };
        let get_opt_str = |k: &str| -> Option<String> {
            obj.and_then(|m| m.get(k))
                .and_then(|x| x.as_str())
                .map(|s| s.to_string())
        };
        let get_val =
            |k: &str| -> Value { obj.and_then(|m| m.get(k)).cloned().unwrap_or(Value::Null) };
        Task {
            id: get_i64("id"),
            name: get_str("name"),
            target_urls: obj
                .and_then(|m| m.get("target_urls"))
                .and_then(|x| x.as_str())
                .and_then(|s| serde_json::from_str::<Vec<String>>(s).ok())
                .unwrap_or_default(),
            target_count: get_i64("target_count"),
            min_profit_margin: get_f64("min_profit_margin"),
            intl_logistics: get_f64("intl_logistics"),
            domestic_logistics: get_f64("domestic_logistics"),
            other_fee: get_f64("other_fee"),
            agent_fee: get_f64("agent_fee"),
            category_commission_rate: get_f64("category_commission_rate"),
            ad_fee_rate: get_f64("ad_fee_rate"),
            price_basis: get_str("price_basis"),
            sort_by: get_str("sort_by"),
            filters: get_val("filters"),
            selection_type: get_str("selection_type"),
            custom_rules: get_val("custom_rules"),
            source_1688_config: get_val("source_1688_config"),
            logistics_provider: get_str("logistics_provider"),
            shipping_method: get_str("shipping_method"),
            package_weight: get_f64("package_weight"),
            category_id: get_i64("category_id"),
            status: get_str("status"),
            progress: get_f64("progress"),
            processed: get_i64("processed"),
            total: get_i64("total"),
            log: get_str("log"),
            error_msg: get_str("error_msg"),
            started_at: get_opt_str("started_at"),
            finished_at: get_opt_str("finished_at"),
            created_at: get_opt_str("created_at"),
            raw: v.clone(),
        }
    }

    /// 返回完整行：`raw` 即原始 `SELECT *` 行（含全部列），M4 阶段直接复用，不丢字段。
    pub fn to_value(&self) -> Value {
        self.raw.clone()
    }
}
