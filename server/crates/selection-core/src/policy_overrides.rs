//! 任务级策略覆盖配置与不可变合并逻辑（从模板派生任务专属快照而不污染原模板）。

use std::collections::BTreeMap;

use platform_spi::MetricValue;
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};

use crate::policy::{GateOp, GateRuleSpec, GateStage, PolicyValidationError, SelectionPolicy};

/// 任务级可选硬覆盖项（对应新建任务高级设置中的 5~6 项核心覆盖）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PolicyOverrides {
    pub min_profit_margin: Option<Decimal>,
    pub max_competition_count: Option<i64>,
    pub max_return_cancel_rate: Option<Decimal>,
    pub min_monthly_sales: Option<i64>,
    pub min_deal_price_cny: Option<Decimal>,
    pub max_deal_price_cny: Option<Decimal>,
    pub max_weight_g: Option<i64>,
    pub require_cross_border_followable: Option<bool>,
}

struct RuleUpsertSpec {
    id: &'static str,
    stage: GateStage,
    metric: &'static str,
    op: GateOp,
    value: MetricValue,
    reject_code: &'static str,
    reason_template: &'static str,
}

fn upsert_metric_rule(gates: &mut Vec<GateRuleSpec>, spec: RuleUpsertSpec) {
    if let Some(existing) = gates.iter_mut().find(|g| {
        g.id == spec.id || (g.metric.as_deref() == Some(spec.metric) && g.op == Some(spec.op))
    }) {
        existing.value = Some(spec.value);
        existing.enabled = true;
        return;
    }
    gates.push(GateRuleSpec {
        id: spec.id.to_string(),
        stage: spec.stage,
        enabled: true,
        metric: Some(spec.metric.to_string()),
        op: Some(spec.op),
        value: Some(spec.value),
        plugin: None,
        params: BTreeMap::new(),
        reject_code: spec.reject_code.to_string(),
        reason_template: spec.reason_template.to_string(),
    });
}

fn update_metric_threshold(gates: &mut [GateRuleSpec], metric: &str, value: MetricValue) -> bool {
    let mut updated = false;
    for gate in gates.iter_mut() {
        if gate.metric.as_deref() == Some(metric) {
            gate.value = Some(value.clone());
            gate.enabled = true;
            updated = true;
        }
    }
    updated
}

fn apply_competition_override(gates: &mut Vec<GateRuleSpec>, max_comp: i64) {
    if !update_metric_threshold(gates, "competition.count", MetricValue::Int(max_comp)) {
        upsert_metric_rule(
            gates,
            RuleUpsertSpec {
                id: "red_ocean_sellers",
                stage: GateStage::PreSource,
                metric: "competition.count",
                op: GateOp::Lt,
                value: MetricValue::Int(max_comp),
                reject_code: "red_ocean_sellers",
                reason_template: "在售卖家过多，竞争过热",
            },
        );
    }
}

fn apply_core_threshold_overrides(gates: &mut Vec<GateRuleSpec>, overrides: &PolicyOverrides) {
    if let Some(margin) = overrides.min_profit_margin {
        upsert_metric_rule(
            gates,
            RuleUpsertSpec {
                id: "min_expected_margin",
                stage: GateStage::PostSource,
                metric: "post.expected_margin",
                op: GateOp::Gte,
                value: MetricValue::Decimal(margin),
                reject_code: "margin_below_target",
                reason_template: "成交价口径预期利润率低于目标门槛",
            },
        );
    }
    if let Some(max_comp) = overrides.max_competition_count {
        apply_competition_override(gates, max_comp);
    }
    if let Some(max_ret) = overrides.max_return_cancel_rate {
        upsert_metric_rule(
            gates,
            RuleUpsertSpec {
                id: "high_return_rate",
                stage: GateStage::PreSource,
                metric: "risk.return_cancel_rate",
                op: GateOp::Lte,
                value: MetricValue::Decimal(max_ret),
                reject_code: "high_return_rate",
                reason_template: "退货取消率过高",
            },
        );
    }
    if let Some(min_sales) = overrides.min_monthly_sales {
        upsert_metric_rule(
            gates,
            RuleUpsertSpec {
                id: "min_sales",
                stage: GateStage::PreSource,
                metric: "demand.monthly_sales",
                op: GateOp::Gte,
                value: MetricValue::Int(min_sales),
                reject_code: "low_monthly_sales",
                reason_template: "月销量低于策略下限",
            },
        );
    }
}

impl SelectionPolicy {
    /// 将任务级覆盖参数合并到策略副本中，生成任务专属的不可变策略快照并重新校验。
    pub fn with_overrides(
        &self,
        overrides: &PolicyOverrides,
    ) -> Result<Self, PolicyValidationError> {
        let mut cloned = self.clone();
        apply_core_threshold_overrides(&mut cloned.gates, overrides);
        apply_bound_overrides(&mut cloned.gates, overrides);
        apply_followable_override(&mut cloned.gates, overrides.require_cross_border_followable);
        cloned.validate()?;
        Ok(cloned)
    }
}

fn apply_bound_overrides(gates: &mut Vec<GateRuleSpec>, overrides: &PolicyOverrides) {
    if let Some(min_cny) = overrides.min_deal_price_cny {
        upsert_metric_rule(
            gates,
            RuleUpsertSpec {
                id: "min_deal_price_cny",
                stage: GateStage::PreSource,
                metric: "deal.price_cny",
                op: GateOp::Gte,
                value: MetricValue::Decimal(min_cny),
                reject_code: "deal_price_below_min",
                reason_template: "成交价低于设定下限",
            },
        );
    }
    if let Some(max_cny) = overrides.max_deal_price_cny {
        upsert_metric_rule(
            gates,
            RuleUpsertSpec {
                id: "max_deal_price_cny",
                stage: GateStage::PreSource,
                metric: "deal.price_cny",
                op: GateOp::Lte,
                value: MetricValue::Decimal(max_cny),
                reject_code: "deal_price_above_max",
                reason_template: "成交价超过设定上限",
            },
        );
    }
    if let Some(max_w) = overrides.max_weight_g {
        upsert_metric_rule(
            gates,
            RuleUpsertSpec {
                id: "max_weight_g",
                stage: GateStage::PreSource,
                metric: "fulfillment.weight_g",
                op: GateOp::Lte,
                value: MetricValue::Int(max_w),
                reject_code: "weight_exceeds_limit",
                reason_template: "商品重量超过限制",
            },
        );
    }
}

fn apply_followable_override(gates: &mut Vec<GateRuleSpec>, require_cb: Option<bool>) {
    let Some(req_cb) = require_cb else {
        return;
    };
    if let Some(gate) = gates.iter_mut().find(|g| {
        g.plugin.as_deref() == Some("cross_border_followable_gate")
            || g.metric.as_deref() == Some("competition.cross_border_followable")
    }) {
        gate.enabled = req_cb;
    } else if req_cb {
        gates.push(GateRuleSpec {
            id: "cross_border_followable".to_string(),
            stage: GateStage::PreSource,
            enabled: true,
            metric: None,
            op: None,
            value: None,
            plugin: Some("cross_border_followable_gate".to_string()),
            params: BTreeMap::new(),
            reject_code: "not_cross_border_followable".to_string(),
            reason_template: "非跨境可跟卖商品".to_string(),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_policy() -> SelectionPolicy {
        let raw = r#"{
          "schema_version": "1.0",
          "policy_id": "balanced-v1",
          "name": "均衡模板",
          "platform": "ozon",
          "builtin": true,
          "pricing_basis_chain": ["deal_price", "cross_border_p25", "listing_price"],
          "gates": [
            {
              "id": "red_ocean_sellers",
              "stage": "pre_source",
              "enabled": true,
              "metric": "competition.count",
              "op": "lt",
              "value": { "type": "int", "value": 80 },
              "reject_code": "red_ocean_sellers",
              "reason_template": "跟卖过多"
            },
            {
              "id": "min_expected_margin",
              "stage": "post_source",
              "enabled": true,
              "metric": "post.expected_margin",
              "op": "gte",
              "value": { "type": "decimal", "value": "0.25" },
              "reject_code": "margin_below_target",
              "reason_template": "利润率不足"
            }
          ],
          "scoring": {
            "plugin": "blue_ocean_v1",
            "missing_data_neutral_score": 50,
            "grade_thresholds": { "s": 80, "a": 65, "b": 50 },
            "dimensions": [
              { "key": "demand", "weight": 25, "enabled": true }
            ]
          }
        }"#;
        SelectionPolicy::from_json_str(raw).expect("fixture policy json should parse")
    }

    #[test]
    fn test_with_overrides_updates_and_preserves_original() {
        let base = sample_policy();
        let overrides = PolicyOverrides {
            min_profit_margin: Some(Decimal::new(30, 2)),
            max_competition_count: Some(50),
            max_weight_g: Some(3000),
            min_deal_price_cny: Some(Decimal::from(40)),
            require_cross_border_followable: Some(true),
            ..Default::default()
        };
        let derived = base.with_overrides(&overrides);
        assert!(derived.is_ok());
        if let Ok(p) = derived {
            assert_eq!(
                p.gates
                    .iter()
                    .find(|g| g.id == "red_ocean_sellers")
                    .and_then(|g| g.value.clone()),
                Some(MetricValue::Int(50))
            );
            assert_eq!(
                p.gates
                    .iter()
                    .find(|g| g.id == "min_expected_margin")
                    .and_then(|g| g.value.clone()),
                Some(MetricValue::Decimal(Decimal::new(30, 2)))
            );
            assert!(p.gates.iter().any(|g| g.id == "max_weight_g" && g.enabled));
            assert!(p
                .gates
                .iter()
                .any(|g| g.id == "min_deal_price_cny" && g.enabled));
            assert!(p
                .gates
                .iter()
                .any(|g| g.plugin.as_deref() == Some("cross_border_followable_gate")));
        }
        // 原模板未被修改
        assert_eq!(
            base.gates
                .iter()
                .find(|g| g.id == "red_ocean_sellers")
                .and_then(|g| g.value.clone()),
            Some(MetricValue::Int(80))
        );
        assert_eq!(base.gates.len(), 2);
    }

    #[test]
    fn test_validate_with_plugins_rejects_unknown() {
        let mut policy = sample_policy();
        policy.gates.push(GateRuleSpec {
            id: "bad".to_string(),
            stage: GateStage::PreSource,
            enabled: true,
            metric: None,
            op: None,
            value: None,
            plugin: Some("non_existent_plugin".to_string()),
            params: BTreeMap::new(),
            reject_code: "bad".to_string(),
            reason_template: String::new(),
        });
        assert!(matches!(
            policy.validate_with_plugins(&["zero_source_breakeven_floor"]),
            Err(PolicyValidationError::InvalidGate { .. })
        ));
    }
}
