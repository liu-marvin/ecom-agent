//! 选品双阶段硬门禁引擎与命名插件注册表（零 I/O、零平台硬编码）。

mod expr;
mod plugins;
#[cfg(test)]
mod tests_gate;

use std::collections::BTreeMap;
use std::sync::Arc;

use platform_spi::{MarketSnapshot, Money};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};

use crate::deal_price::DealPriceResolution;
use crate::policy::{GateRuleSpec, GateStage, SelectionPolicy};

/// 搜货源后门禁所需的完整成本、预期盈利与压力测试指标。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PostSourceMetrics {
    pub has_valid_source: bool,
    pub deal_price_cny: Money,
    pub breakeven_price_cny: Money,
    pub expected_profit_cny: Money,
    pub expected_margin: Decimal,
    #[serde(default)]
    pub floor_price_5pct_cny: Option<Money>,
    #[serde(default)]
    pub price_drop_8pct_margin: Option<Decimal>,
    #[serde(default)]
    pub next_shipping_tier_margin: Option<Decimal>,
    #[serde(default)]
    pub near_shipping_tier_boundary: bool,
}

/// 门禁引擎只读评估上下文。
#[derive(Debug, Clone)]
pub struct GateContext<'a> {
    pub snapshot: &'a MarketSnapshot,
    pub deal: &'a DealPriceResolution,
    pub deal_price_cny: Option<Money>,
    pub zero_source_breakeven_cny: Option<Money>,
    pub post_source: Option<&'a PostSourceMetrics>,
}

/// 门禁执行判决。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum GateVerdict {
    Pass,
    Reject {
        rule_id: String,
        stage: GateStage,
        reject_code: String,
        reason: String,
    },
}

impl GateVerdict {
    /// 是否通过门禁检查。
    #[must_use]
    pub const fn is_pass(&self) -> bool {
        matches!(self, Self::Pass)
    }

    pub(crate) fn reject(rule: &GateRuleSpec, reason: impl Into<String>) -> Self {
        let msg = reason.into();
        let final_reason = if msg.is_empty() {
            rule.reason_template.clone()
        } else {
            msg
        };
        Self::Reject {
            rule_id: rule.id.clone(),
            stage: rule.stage,
            reject_code: rule.reject_code.clone(),
            reason: final_reason,
        }
    }
}

/// 可插拔命名门禁插件端口。
pub trait GatePlugin: Send + Sync {
    fn id(&self) -> &'static str;
    fn evaluate(&self, rule: &GateRuleSpec, ctx: &GateContext<'_>) -> GateVerdict;
}

/// 命名门禁插件注册表（依赖注入，严禁全局单例）。
#[derive(Default, Clone)]
pub struct PluginRegistry {
    plugins: BTreeMap<String, Arc<dyn GatePlugin>>,
}

impl PluginRegistry {
    /// 构造并注册全量内置领域插件的注册表。
    #[must_use]
    pub fn with_builtins() -> Self {
        let mut reg = Self::default();
        plugins::register_builtin_plugins(&mut reg);
        reg
    }

    /// 注册或覆盖指定 ID 的门禁插件。
    pub fn register(&mut self, plugin: Arc<dyn GatePlugin>) {
        self.plugins.insert(plugin.id().to_string(), plugin);
    }

    /// 按插件 ID 查找。
    #[must_use]
    pub fn get(&self, id: &str) -> Option<&dyn GatePlugin> {
        self.plugins.get(id).map(Arc::as_ref)
    }

    /// 返回当前已注册的全部插件 ID，供策略包导入校验。
    #[must_use]
    pub fn known_ids(&self) -> Vec<&str> {
        self.plugins.keys().map(String::as_str).collect()
    }
}

/// 两段门禁确定性执行引擎。
#[derive(Clone, Default)]
pub struct GateEngine {
    registry: PluginRegistry,
}

impl GateEngine {
    /// 使用全量内置插件构造门禁引擎。
    #[must_use]
    pub fn with_builtins() -> Self {
        Self {
            registry: PluginRegistry::with_builtins(),
        }
    }

    /// 从自定义插件注册表构造门禁引擎。
    #[must_use]
    pub const fn new(registry: PluginRegistry) -> Self {
        Self { registry }
    }

    /// 访问底层插件注册表。
    #[must_use]
    pub const fn registry(&self) -> &PluginRegistry {
        &self.registry
    }

    /// 按策略声明顺序执行指定阶段的启用门禁，遇到首条拒绝即短回路返回。
    #[must_use]
    pub fn evaluate_stage(
        &self,
        stage: GateStage,
        policy: &SelectionPolicy,
        ctx: &GateContext<'_>,
    ) -> GateVerdict {
        for rule in policy
            .gates
            .iter()
            .filter(|g| g.enabled && g.stage == stage)
        {
            let verdict = self.evaluate_rule(rule, ctx);
            if !verdict.is_pass() {
                return verdict;
            }
        }
        GateVerdict::Pass
    }

    /// 在搜货源补齐重量/尺寸后复核 `PreSource` 阶段的 `fulfillment.*` 门禁，
    /// 防止列表页缺尺寸重量导致超重/超大件绕过搜前拦截；触发拒绝时归类到 `PostSource` 阶段。
    #[must_use]
    pub fn evaluate_fulfillment_recheck(
        &self,
        policy: &SelectionPolicy,
        ctx: &GateContext<'_>,
    ) -> GateVerdict {
        for rule in policy.gates.iter().filter(|g| {
            g.enabled
                && g.stage == GateStage::PreSource
                && g.metric
                    .as_deref()
                    .is_some_and(|m| m.starts_with("fulfillment."))
        }) {
            if let GateVerdict::Reject {
                rule_id,
                reject_code,
                reason,
                ..
            } = self.evaluate_rule(rule, ctx)
            {
                return GateVerdict::Reject {
                    rule_id,
                    stage: GateStage::PostSource,
                    reject_code,
                    reason,
                };
            }
        }
        GateVerdict::Pass
    }

    fn evaluate_rule(&self, rule: &GateRuleSpec, ctx: &GateContext<'_>) -> GateVerdict {
        if let Some(plugin_id) = rule
            .plugin
            .as_deref()
            .map(str::trim)
            .filter(|p| !p.is_empty())
        {
            return match self.registry.get(plugin_id) {
                Some(plugin) => plugin.evaluate(rule, ctx),
                None => GateVerdict::Reject {
                    rule_id: rule.id.clone(),
                    stage: rule.stage,
                    reject_code: "unknown_gate_plugin".to_string(),
                    reason: format!("策略引用了未注册门禁插件：{plugin_id}"),
                },
            };
        }
        expr::evaluate_expr_rule(rule, ctx)
    }
}
