//! 5 维可解释蓝海评分（FCIS 纯内核）。
//!
//! 只做排序与分级，不做准入一票否决；零 I/O、零平台硬编码、零 `serde_json::Value`、
//! 零 `.unwrap()` / `.expect()` / `panic!()`。详见技术方案 §3.4。

mod dimensions;
mod gradient;

use platform_spi::{Decimal, MarketSnapshot, Money};
use serde::{Deserialize, Serialize};

use crate::policy::SelectionPolicy;

/// 评分输入：平台无关快照 + 策略包 + 来自费用引擎的可选 CNY 成本指标。
#[derive(Debug, Clone)]
pub struct ScoreInput<'a> {
    pub snapshot: &'a MarketSnapshot,
    pub policy: &'a SelectionPolicy,
    pub deal_price_cny: Option<Money>,
    pub breakeven_price_cny: Option<Money>,
    pub expected_margin: Option<Decimal>,
    /// 估算国际运费（CNY），用于履约友好维度的「运费占成交价比例」修正。
    pub intl_shipping_cny: Option<Money>,
    /// 搜前缺真实采购价（仅以零采购保本线占位），`price_space` 必须标 `estimated: true`。
    pub purchase_cost_missing: bool,
}

/// 单维度评分明细（中文理由 + 是否估算占位）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BlueOceanDimension {
    pub name: String,
    /// 归一化后权重（0~1），总和为 1。
    pub weight: Decimal,
    /// 该维度得分（0~100）。
    pub score: Decimal,
    pub reason: String,
    pub estimated: bool,
}

/// 蓝海分级（仅用于排序与展示，不做准入否决）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum BlueOceanGrade {
    S,
    A,
    B,
    C,
}

/// 连续梯度扣分明细（供前端诊断面板直接展示，不做准入否决）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScorePenalty {
    pub code: String,
    pub dimension: String,
    pub points: Decimal,
    pub reason: String,
}

/// 可解释评分报告：`score` 为归一化加权总分，`dimensions` 逐维拆解。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BlueOceanReport {
    pub score: Decimal,
    pub grade: BlueOceanGrade,
    pub dimensions: Vec<BlueOceanDimension>,
    pub estimated_dims: Vec<String>,
    #[serde(default)]
    pub penalties: Vec<ScorePenalty>,
}

/// 蓝海评分器（纯函数入口，无状态）。
pub struct BlueOceanScorer;

impl BlueOceanScorer {
    /// 对快照执行 5 维评分；缺失维度取策略配置的中性分并附明文理由。
    #[must_use]
    pub fn score(input: &ScoreInput<'_>) -> BlueOceanReport {
        if input.policy.scoring.plugin.trim() == "blue_ocean_gradient_v2" {
            return gradient::score_gradient(input);
        }
        let weights = input.policy.normalized_weights();
        let mut dimensions = Vec::new();
        let mut total = Decimal::ZERO;
        let mut estimated_dims = Vec::new();

        for spec in &input.policy.scoring.dimensions {
            if !spec.enabled {
                continue;
            }
            let weight = weights.get(&spec.key).copied().unwrap_or(Decimal::ZERO);
            let (score, reason, estimated) = score_dimension(&spec.key, input);
            total += score * weight;
            if estimated {
                estimated_dims.push(spec.key.clone());
            }
            dimensions.push(BlueOceanDimension {
                name: spec.key.clone(),
                weight,
                score,
                reason,
                estimated,
            });
        }

        let score = total.round_dp(2);
        let thresholds = &input.policy.scoring.grade_thresholds;
        let grade = if score >= Decimal::from(thresholds.s) {
            BlueOceanGrade::S
        } else if score >= Decimal::from(thresholds.a) {
            BlueOceanGrade::A
        } else if score >= Decimal::from(thresholds.b) {
            BlueOceanGrade::B
        } else {
            BlueOceanGrade::C
        };

        BlueOceanReport {
            score,
            grade,
            dimensions,
            estimated_dims,
            penalties: Vec::new(),
        }
    }
}

/// 按维度键分派；未知维度按策略中性分占位，避免静默丢弃权重。
fn score_dimension(key: &str, input: &ScoreInput<'_>) -> (Decimal, String, bool) {
    match key {
        "demand" => dimensions::demand(input),
        "price_space" => dimensions::price_space(input),
        "competition" => dimensions::competition(input),
        "fulfillment" => dimensions::fulfillment(input),
        "risk_health" => dimensions::risk_health(input),
        other => {
            let neutral = input.policy.scoring.missing_data_neutral_score.min(100);
            (
                Decimal::from(neutral),
                format!("未知评分维度 {other}，按中性 {neutral} 分占位"),
                true,
            )
        }
    }
}

#[cfg(test)]
#[path = "tests_scoring.rs"]
mod tests_scoring;
