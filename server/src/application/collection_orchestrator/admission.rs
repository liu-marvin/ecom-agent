//! 最终准入信号：门禁软标签 + 利润核算决策合成。
//!
//! 软标签模式下，门禁阶段不再直接拦截商品，而是打上 Warn/Block 标签。
//! 最终准入由 `AdmissionSignal::finalize` 合成：
//! - `BelowBreakeven`：真实成交价低于盈亏平衡价，盈利性硬门槛直接拒入；
//! - `NoCeilingNeedsReview`：缺失市场天花板，硬拒入；
//! - 存在 Block 标签且利润未达保护线：拒入；
//! - 其余情况均准入，Warn 标签仅做记录与前端展示。

use crate::profit::{DecisionType, PricingDecision};
use selection_core::{GateLabel, LabelSeverity};

/// 最终准入裁决。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AdmissionVerdict {
    /// 准入：允许进入货源搜索与入库链路。
    Admit,
    /// 拒入：携带拒绝代码与原因。
    Reject { code: String, reason: String },
}

/// 准入信号聚合：门禁标签 + 利润决策 + 蓝海评分。
#[derive(Debug, Clone)]
pub struct AdmissionSignal {
    pub labels: Vec<GateLabel>,
    pub profit_decision: PricingDecision,
    pub blue_ocean_score: Option<u32>,
    pub verdict: AdmissionVerdict,
}

impl AdmissionSignal {
    /// 由门禁软标签与利润核算决策合成最终准入 verdict。
    ///
    /// 拒入规则（任一即拒）：
    /// 1. 利润决策为 `BelowBreakeven`：真实成交价低于盈亏平衡价，盈利性硬门槛直接拒入；
    /// 2. 利润决策为 `NoCeilingNeedsReview`：无市场天花板，需人工核价，暂不自动入库；
    /// 3. 存在 `Block` 标签且利润决策非 `MarketCeiling`：Block 标签未被利润覆盖。
    ///
    /// 准入规则：
    /// - `Warn` 标签不单独导致拒入，仅记录；
    /// - `Block` 标签但利润为 `MarketCeiling`：利润覆盖，准入；
    /// - `Block` 标签但利润为 `MarketCeilingBelowTarget`：利润达保护线但低于目标，准入并预警。
    ///
    /// `pre_source_labels` 为搜前门禁阶段产生的软标签，与搜后标签合并后共同参与
    /// Block 标签的覆盖性判定，确保搜前的物理/法规红线不会被搜后利润核算绕过。
    pub fn finalize(
        labels: Vec<GateLabel>,
        pre_source_labels: Vec<GateLabel>,
        profit: PricingDecision,
        blue_ocean_score: Option<u32>,
    ) -> Self {
        let all_labels: Vec<GateLabel> = pre_source_labels
            .into_iter()
            .chain(labels.into_iter())
            .collect();
        let has_block = all_labels
            .iter()
            .any(|l| matches!(l.severity, LabelSeverity::Block));

        let verdict = match profit.decision {
            DecisionType::BelowBreakeven => AdmissionVerdict::Reject {
                code: "below_breakeven".to_string(),
                reason: "利润核算：真实成交价低于盈亏平衡价，亏损商品禁止入库".to_string(),
            },
            DecisionType::NoCeilingNeedsReview => AdmissionVerdict::Reject {
                code: "no_ceiling_needs_review".to_string(),
                reason: "利润核算：缺失市场天花板价，需人工核价后方可入库".to_string(),
            },
            _ => {
                if has_block && !matches!(profit.decision, DecisionType::MarketCeiling) {
                    let first_block = all_labels
                        .iter()
                        .find(|l| matches!(l.severity, LabelSeverity::Block))
                        .map(|l| l.reject_code.clone())
                        .unwrap_or_else(|| "block_label".to_string());
                    AdmissionVerdict::Reject {
                        code: first_block.clone(),
                        reason: format!(
                            "门禁 Block 标签 {} 未被利润核算覆盖，拒绝入库",
                            first_block
                        ),
                    }
                } else {
                    AdmissionVerdict::Admit
                }
            }
        };

        Self {
            labels: all_labels,
            profit_decision: profit,
            blue_ocean_score,
            verdict,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::profit::DecisionType;

    fn make_profit(decision: DecisionType) -> PricingDecision {
        PricingDecision {
            my_price: 100.0,
            actual_margin: 0.25,
            qualifies: true,
            decision,
            ceiling_price: Some(100.0),
            breakeven_price: 80.0,
            warnings: vec![],
        }
    }

    fn block_label(code: &str) -> GateLabel {
        GateLabel {
            rule_id: "r".to_string(),
            stage: selection_core::GateStage::PreSource,
            severity: LabelSeverity::Block,
            passed: false,
            reject_code: code.to_string(),
            reason: "test block".to_string(),
        }
    }

    fn warn_label(code: &str) -> GateLabel {
        GateLabel {
            rule_id: "r".to_string(),
            stage: selection_core::GateStage::PreSource,
            severity: LabelSeverity::Warn,
            passed: false,
            reject_code: code.to_string(),
            reason: "test warn".to_string(),
        }
    }

    #[test]
    fn below_breakeven_rejects() {
        let sig = AdmissionSignal::finalize(
            vec![],
            vec![],
            make_profit(DecisionType::BelowBreakeven),
            None,
        );
        assert!(matches!(
            sig.verdict,
            AdmissionVerdict::Reject { ref code, .. } if code == "below_breakeven"
        ));
    }

    #[test]
    fn below_breakeven_rejects_even_with_block_labels() {
        let sig = AdmissionSignal::finalize(
            vec![block_label("overweight_item")],
            vec![block_label("oversize_side")],
            make_profit(DecisionType::BelowBreakeven),
            None,
        );
        assert!(matches!(
            sig.verdict,
            AdmissionVerdict::Reject { ref code, .. } if code == "below_breakeven"
        ));
    }

    #[test]
    fn market_ceiling_overrides_block_label() {
        let sig = AdmissionSignal::finalize(
            vec![block_label("red_ocean_sellers")],
            vec![],
            make_profit(DecisionType::MarketCeiling),
            None,
        );
        assert!(matches!(sig.verdict, AdmissionVerdict::Admit));
    }

    #[test]
    fn block_label_without_profit_cover_rejects() {
        let sig = AdmissionSignal::finalize(
            vec![block_label("overweight_item")],
            vec![],
            make_profit(DecisionType::MarketCeilingBelowTarget),
            None,
        );
        assert!(matches!(sig.verdict, AdmissionVerdict::Reject { .. }));
    }

    #[test]
    fn pre_source_block_label_participates_in_reject() {
        let sig = AdmissionSignal::finalize(
            vec![],
            vec![block_label("risk_keyword_blocked")],
            make_profit(DecisionType::MarketCeilingBelowTarget),
            None,
        );
        assert!(matches!(sig.verdict, AdmissionVerdict::Reject { .. }));
    }

    #[test]
    fn warn_labels_never_reject() {
        let sig = AdmissionSignal::finalize(
            vec![warn_label("low_sales"), warn_label("high_competition")],
            vec![],
            make_profit(DecisionType::MarketCeilingBelowTarget),
            None,
        );
        assert!(matches!(sig.verdict, AdmissionVerdict::Admit));
    }

    #[test]
    fn no_ceiling_needs_review_rejects() {
        let sig = AdmissionSignal::finalize(
            vec![],
            vec![],
            make_profit(DecisionType::NoCeilingNeedsReview),
            None,
        );
        assert!(matches!(sig.verdict, AdmissionVerdict::Reject { .. }));
    }
}
