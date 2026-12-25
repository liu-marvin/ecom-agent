//! Ozon 官方预置选品策略加载、插件校验与任务快照解析。

use rust_decimal::prelude::FromPrimitive;
use rust_decimal::Decimal;
use selection_core::{GateEngine, PolicyOverrides, PolicyValidationError, SelectionPolicy};
use serde_json::Value;

/// 默认均衡策略模板 ID。
pub const BUILTIN_BALANCED_POLICY_ID: &str = "ozon-balanced-v1";

const POLICY_CONSERVATIVE_JSON: &str = include_str!("policies/ozon-conservative-v1.json");
const POLICY_BALANCED_JSON: &str = include_str!("policies/ozon-balanced-v1.json");
const POLICY_AGGRESSIVE_JSON: &str = include_str!("policies/ozon-aggressive-v1.json");
const POLICY_INDEPENDENT_BLUE_OCEAN_JSON: &str =
    include_str!("policies/ozon-independent-blue-ocean-v1.json");

/// 加载并全量校验内置的 4 份 Ozon 官方选品策略模板（含内置插件白名单检查）。
pub fn builtin_policies() -> Result<Vec<SelectionPolicy>, PolicyValidationError> {
    let engine = GateEngine::with_builtins();
    let known_plugins = engine.registry().known_ids();
    let raws = [
        POLICY_CONSERVATIVE_JSON,
        POLICY_BALANCED_JSON,
        POLICY_AGGRESSIVE_JSON,
        POLICY_INDEPENDENT_BLUE_OCEAN_JSON,
    ];
    let mut out = Vec::with_capacity(raws.len());
    for raw in raws {
        let policy = SelectionPolicy::from_json_str(raw)?;
        policy.validate_with_plugins(&known_plugins)?;
        out.push(policy);
    }
    Ok(out)
}

/// 按策略 ID 获取官方内置模板。
pub fn builtin_policy_by_id(id: &str) -> Option<SelectionPolicy> {
    builtin_policies()
        .ok()?
        .into_iter()
        .find(|p| p.policy_id == id)
}

/// 获取默认「均衡」策略（内置模板已在编译期内嵌并经单测守护）。
pub fn default_balanced_policy() -> SelectionPolicy {
    match builtin_policy_by_id(BUILTIN_BALANCED_POLICY_ID) {
        Some(p) => p,
        None => SelectionPolicy::from_json_str(POLICY_BALANCED_JSON)
            .unwrap_or_else(|e| unreachable!("内置均衡策略 JSON 损坏：{e}")),
    }
}

/// 解析任务生效的 `SelectionPolicy`（快照优先 → 内置模板 + 显式覆盖 → 兼容旧规则）。
pub fn resolve_task_policy(task: &Value) -> SelectionPolicy {
    // 快照有两种形态：内存构造时为 JSON 字符串；经数据库往返后，db::to_json 会把
    // 以 '{' 开头的 TEXT 自动解析为 JSON 对象。两种都必须识别，否则快照会被静默忽略。
    let snapshot = match task.get("policy_snapshot_json") {
        Some(Value::String(s)) => serde_json::from_str::<Value>(s.trim()).ok(),
        Some(v @ Value::Object(_)) => Some(v.clone()),
        _ => None,
    };
    if let Some(snap) = snapshot {
        if snap.as_object().is_some_and(|o| !o.is_empty()) {
            if let Ok(policy) = serde_json::from_value::<SelectionPolicy>(snap) {
                if policy.validate().is_ok() {
                    return policy;
                }
            }
        }
    }

    let policy_id = task
        .get("policy_id")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(BUILTIN_BALANCED_POLICY_ID);
    let base = builtin_policy_by_id(policy_id).unwrap_or_else(default_balanced_policy);

    let mut overrides = parse_strategy_overrides(task);
    apply_legacy_custom_rule_overrides(task, &mut overrides);
    base.with_overrides(&overrides).unwrap_or(base)
}

fn parse_strategy_overrides(task: &Value) -> PolicyOverrides {
    let Some(raw_val) = task.get("strategy_overrides") else {
        return PolicyOverrides::default();
    };
    match raw_val {
        Value::String(s) => {
            let trimmed = s.trim();
            if trimmed.is_empty() || trimmed == "{}" {
                PolicyOverrides::default()
            } else {
                serde_json::from_str::<PolicyOverrides>(trimmed).unwrap_or_default()
            }
        }
        Value::Object(_) => {
            serde_json::from_value::<PolicyOverrides>(raw_val.clone()).unwrap_or_default()
        }
        _ => PolicyOverrides::default(),
    }
}

fn apply_legacy_custom_rule_overrides(task: &Value, overrides: &mut PolicyOverrides) {
    if overrides.require_cross_border_followable.is_some() {
        return;
    }
    let rules_val = match task.get("custom_rules") {
        Some(Value::String(s)) => serde_json::from_str::<Value>(s).unwrap_or(Value::Null),
        Some(v) => v.clone(),
        None => Value::Null,
    };
    if rules_val
        .get("require_cross_border_followable")
        .and_then(|v| v.as_bool())
        == Some(true)
    {
        overrides.require_cross_border_followable = Some(true);
    }

    // 兼容按「自定义策略」创建的老任务：若策略未自带覆盖且任务是 custom 模式，继承有效门槛。
    let is_custom_task = task
        .get("selection_type")
        .and_then(|v| v.as_str())
        .is_some_and(|s| s == "custom");
    if is_custom_task && overrides.min_profit_margin.is_none() {
        if let Some(m) = task
            .get("min_profit_margin")
            .and_then(|v| v.as_f64())
            .filter(|&v| v > 0.0 && v < 1.0)
        {
            if let Some(dec) = Decimal::from_f64(m) {
                overrides.min_profit_margin = Some(dec.round_dp(4));
            }
        }
    }
}
