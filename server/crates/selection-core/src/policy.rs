//! 可插拔、可导入导出的声明式选品策略结构与强类型校验。

use std::collections::BTreeMap;

use platform_spi::{MetricValue, PlatformId};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use thiserror::Error;

pub use crate::policy_overrides::PolicyOverrides;

/// 当前支持的策略包 Schema 版本号。
pub const POLICY_SCHEMA_VERSION: &str = "1.0";

/// 门禁触发阶段。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GateStage {
    PreSource,
    PostSource,
}

/// 声明式规则支持的确定性比较算子。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GateOp {
    Gt,
    Gte,
    Lt,
    Lte,
    Eq,
    Neq,
    Between,
    In,
    Exists,
}

/// 单条门禁规则声明（支持声明式算子模式与命名插件模式）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GateRuleSpec {
    pub id: String,
    pub stage: GateStage,
    pub enabled: bool,
    pub metric: Option<String>,
    pub op: Option<GateOp>,
    pub value: Option<MetricValue>,
    pub plugin: Option<String>,
    #[serde(default)]
    pub params: BTreeMap<String, MetricValue>,
    pub reject_code: String,
    #[serde(default)]
    pub reason_template: String,
}

/// 评分维度权重项。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DimensionWeight {
    pub key: String,
    pub weight: u32,
    pub enabled: bool,
}

/// 评分分级阈值（百分制 0~100）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GradeThresholds {
    pub s: u32,
    pub a: u32,
    pub b: u32,
}

/// 评分模型声明。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScoringSpec {
    pub plugin: String,
    pub missing_data_neutral_score: u32,
    pub grade_thresholds: GradeThresholds,
    pub dimensions: Vec<DimensionWeight>,
}

/// 声明式选品策略定义。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SelectionPolicy {
    pub schema_version: String,
    pub policy_id: String,
    pub name: String,
    pub platform: PlatformId,
    pub builtin: bool,
    #[serde(default)]
    pub description: String,
    pub pricing_basis_chain: Vec<String>,
    pub gates: Vec<GateRuleSpec>,
    pub scoring: ScoringSpec,
}

/// 策略包导入与校验错误。
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum PolicyValidationError {
    #[error("不支持的策略 schema_version：{0}（期望 {POLICY_SCHEMA_VERSION}）")]
    UnsupportedSchemaVersion(String),
    #[error("不支持的平台：{0}")]
    UnsupportedPlatform(String),
    #[error("策略字段缺失或为空：{0}")]
    EmptyField(&'static str),
    #[error("门禁规则[{index}]配置无效：{reason}")]
    InvalidGate { index: usize, reason: String },
    #[error("评分维度启用权重总和必须大于 0")]
    ZeroTotalWeight,
    #[error("评分分级阈值必须满足 S > A > B > 0")]
    InvalidGradeThresholds,
    #[error("JSON 解析失败：{0}")]
    InvalidJson(String),
}

impl SelectionPolicy {
    /// 从标准 JSON 字符串反序列化并执行全量强类型校验。
    pub fn from_json_str(raw: &str) -> Result<Self, PolicyValidationError> {
        let policy: Self = serde_json::from_str(raw)
            .map_err(|e| PolicyValidationError::InvalidJson(e.to_string()))?;
        policy.validate()?;
        Ok(policy)
    }

    /// 导出为格式化 JSON 字符串，供导入导出与快照固化使用。
    pub fn to_json_pretty(&self) -> Result<String, PolicyValidationError> {
        serde_json::to_string_pretty(self)
            .map_err(|e| PolicyValidationError::InvalidJson(e.to_string()))
    }

    /// 校验策略包合法性（版本号、标识、降级链、门禁配置、权重与阈值）。
    pub fn validate(&self) -> Result<(), PolicyValidationError> {
        if self.schema_version != POLICY_SCHEMA_VERSION {
            return Err(PolicyValidationError::UnsupportedSchemaVersion(
                self.schema_version.clone(),
            ));
        }
        if let PlatformId::Custom(name) = &self.platform {
            return Err(PolicyValidationError::UnsupportedPlatform(name.clone()));
        }
        if self.policy_id.trim().is_empty() {
            return Err(PolicyValidationError::EmptyField("policy_id"));
        }
        if self.name.trim().is_empty() {
            return Err(PolicyValidationError::EmptyField("name"));
        }
        if self.pricing_basis_chain.is_empty() {
            return Err(PolicyValidationError::EmptyField("pricing_basis_chain"));
        }
        self.validate_gates()?;
        self.validate_scoring()?;
        Ok(())
    }

    /// 收集全部校验错误（逐字段中文清单，供导入接口一次性返回）。
    #[must_use]
    pub fn validation_errors(&self, known_plugins: &[&str]) -> Vec<String> {
        let mut errors = Vec::new();
        if self.schema_version != POLICY_SCHEMA_VERSION {
            errors.push(format!(
                "不支持的策略 schema_version：{}（期望 {POLICY_SCHEMA_VERSION}）",
                self.schema_version
            ));
        }
        if self.policy_id.trim().is_empty() {
            errors.push("策略字段缺失或为空：policy_id".to_string());
        }
        if self.name.trim().is_empty() {
            errors.push("策略字段缺失或为空：name".to_string());
        }
        if let PlatformId::Custom(name) = &self.platform {
            errors.push(format!("不支持的平台：{name}"));
        }
        if self.pricing_basis_chain.is_empty() {
            errors.push("策略字段缺失或为空：pricing_basis_chain".to_string());
        }
        for (index, gate) in self.gates.iter().enumerate() {
            if gate.id.trim().is_empty() || gate.reject_code.trim().is_empty() {
                errors.push(format!(
                    "门禁规则[{index}]配置无效：id 或 reject_code 不能为空"
                ));
            }
            let has_expr = gate.metric.is_some() && gate.op.is_some();
            let has_plugin = gate.plugin.as_deref().is_some_and(|p| !p.trim().is_empty());
            if !has_expr && !has_plugin {
                errors.push(format!(
                    "门禁规则[{index}]配置无效：必须指定 metric+op 表达式或 plugin 插件名"
                ));
            }
            if let Some(plugin) = gate
                .plugin
                .as_deref()
                .map(str::trim)
                .filter(|p| !p.is_empty())
            {
                if !known_plugins.contains(&plugin) {
                    errors.push(format!(
                        "门禁规则[{index}]配置无效：未注册的门禁插件：{plugin}"
                    ));
                }
            }
        }
        let active_sum: u32 = self
            .scoring
            .dimensions
            .iter()
            .filter(|d| d.enabled)
            .map(|d| d.weight)
            .sum();
        if active_sum == 0 {
            errors.push("评分维度启用权重总和必须大于 0".to_string());
        }
        let t = &self.scoring.grade_thresholds;
        if !(t.s > t.a && t.a > t.b && t.b > 0) {
            errors.push("评分分级阈值必须满足 S > A > B > 0".to_string());
        }
        errors
    }

    /// 校验策略包并确认所有门禁插件均已在 `known_plugins` 注册表中登记。
    pub fn validate_with_plugins(
        &self,
        known_plugins: &[&str],
    ) -> Result<(), PolicyValidationError> {
        self.validate()?;
        for (index, gate) in self.gates.iter().enumerate() {
            if let Some(plugin) = gate
                .plugin
                .as_deref()
                .map(str::trim)
                .filter(|p| !p.is_empty())
            {
                if !known_plugins.contains(&plugin) {
                    return Err(PolicyValidationError::InvalidGate {
                        index,
                        reason: format!("未注册的门禁插件：{plugin}"),
                    });
                }
            }
        }
        Ok(())
    }

    fn validate_gates(&self) -> Result<(), PolicyValidationError> {
        for (index, gate) in self.gates.iter().enumerate() {
            if gate.id.trim().is_empty() || gate.reject_code.trim().is_empty() {
                return Err(PolicyValidationError::InvalidGate {
                    index,
                    reason: "id 或 reject_code 不能为空".to_string(),
                });
            }
            let has_expr = gate.metric.is_some() && gate.op.is_some();
            let has_plugin = gate.plugin.as_deref().is_some_and(|p| !p.trim().is_empty());
            if !has_expr && !has_plugin {
                return Err(PolicyValidationError::InvalidGate {
                    index,
                    reason: "必须指定 metric+op 表达式或 plugin 插件名".to_string(),
                });
            }
        }
        Ok(())
    }

    fn validate_scoring(&self) -> Result<(), PolicyValidationError> {
        let active_sum: u32 = self
            .scoring
            .dimensions
            .iter()
            .filter(|d| d.enabled)
            .map(|d| d.weight)
            .sum();
        if active_sum == 0 {
            return Err(PolicyValidationError::ZeroTotalWeight);
        }
        let t = &self.scoring.grade_thresholds;
        if !(t.s > t.a && t.a > t.b && t.b > 0) {
            return Err(PolicyValidationError::InvalidGradeThresholds);
        }
        Ok(())
    }

    /// 将当前启用的评分维度权重归一化为小数集合，保证总和等于 1.0。
    #[must_use]
    pub fn normalized_weights(&self) -> BTreeMap<String, Decimal> {
        let sum: u32 = self
            .scoring
            .dimensions
            .iter()
            .filter(|d| d.enabled)
            .map(|d| d.weight)
            .sum();
        if sum == 0 {
            return BTreeMap::new();
        }
        let denom = Decimal::from(sum);
        self.scoring
            .dimensions
            .iter()
            .filter(|d| d.enabled)
            .map(|d| (d.key.clone(), Decimal::from(d.weight) / denom))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_policy_json() -> &'static str {
        r#"{
          "schema_version": "1.0",
          "policy_id": "balanced-v1",
          "name": "均衡选品策略",
          "platform": "ozon",
          "builtin": true,
          "description": "标准均衡模板",
          "pricing_basis_chain": ["deal_price", "cross_border_p25", "listing_price"],
          "gates": [
            {
              "id": "min_sales",
              "stage": "pre_source",
              "enabled": true,
              "metric": "demand.monthly_sales",
              "op": "gte",
              "value": { "type": "int", "value": 20 },
              "reject_code": "low_monthly_sales",
              "reason_template": "月销量不足"
            }
          ],
          "scoring": {
            "plugin": "blue_ocean_v1",
            "missing_data_neutral_score": 50,
            "grade_thresholds": { "s": 80, "a": 65, "b": 50 },
            "dimensions": [
              { "key": "demand", "weight": 25, "enabled": true },
              { "key": "price_space", "weight": 30, "enabled": true },
              { "key": "competition", "weight": 25, "enabled": true },
              { "key": "fulfillment", "weight": 10, "enabled": true },
              { "key": "risk_health", "weight": 10, "enabled": true }
            ]
          }
        }"#
    }

    #[test]
    fn test_policy_roundtrip_and_weights() {
        let policy = SelectionPolicy::from_json_str(sample_policy_json());
        assert!(policy.is_ok());
        if let Ok(p) = policy {
            let weights = p.normalized_weights();
            assert_eq!(weights.get("demand").copied(), Some(Decimal::new(25, 2)));
            assert!(p.to_json_pretty().is_ok());
        }
    }

    #[test]
    fn test_invalid_schema_version_and_zero_weights_rejected() {
        let bad_ver = sample_policy_json().replace("\"1.0\"", "\"2.0\"");
        assert!(matches!(
            SelectionPolicy::from_json_str(&bad_ver),
            Err(PolicyValidationError::UnsupportedSchemaVersion(_))
        ));

        let bad_weight = sample_policy_json().replace("\"enabled\": true", "\"enabled\": false");
        assert_eq!(
            SelectionPolicy::from_json_str(&bad_weight),
            Err(PolicyValidationError::ZeroTotalWeight)
        );
    }

    #[test]
    fn test_unknown_custom_platform_rejected() {
        if let Ok(mut policy) = SelectionPolicy::from_json_str(sample_policy_json()) {
            policy.platform = PlatformId::Custom("unknown_market".to_string());
            assert!(matches!(
                policy.validate(),
                Err(PolicyValidationError::UnsupportedPlatform(_))
            ));
            assert!(policy
                .validation_errors(&[])
                .iter()
                .any(|e| e.contains("不支持的平台")));
        }
    }
}
