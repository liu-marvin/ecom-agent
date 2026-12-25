//! 选品核心内置门禁插件：零采购成本底线、红海价格挤压、跨境可跟卖检查。

use std::sync::Arc;

use platform_spi::{CompetitionSignal, MetricValue};
use rust_decimal::Decimal;

use crate::policy::GateRuleSpec;

use super::expr::competition_count;
use super::{GateContext, GatePlugin, GateVerdict, PluginRegistry};

/// 注册 `selection-core` 内置的全部确定性领域插件。
pub(super) fn register_builtin_plugins(registry: &mut PluginRegistry) {
    registry.register(Arc::new(ZeroSourceBreakevenFloorPlugin));
    registry.register(Arc::new(RedOceanPriceSqueezePlugin));
    registry.register(Arc::new(CrossBorderFollowablePlugin));
}

/// 插件 1：搜货源前零采购保本线检查（即使采购价为 ¥0 仍亏损，直接拦掉以节省图搜额度）。
pub struct ZeroSourceBreakevenFloorPlugin;

impl GatePlugin for ZeroSourceBreakevenFloorPlugin {
    fn id(&self) -> &'static str {
        "zero_source_breakeven_floor"
    }

    fn evaluate(&self, rule: &GateRuleSpec, ctx: &GateContext<'_>) -> GateVerdict {
        let (Some(deal_cny), Some(zero_be)) = (ctx.deal_price_cny, ctx.zero_source_breakeven_cny)
        else {
            return GateVerdict::Pass;
        };
        if deal_cny.amount <= Decimal::ZERO || zero_be.amount <= Decimal::ZERO {
            return GateVerdict::Pass;
        }
        if deal_cny.currency == zero_be.currency && deal_cny.amount <= zero_be.amount {
            let reason = format!(
                "零采购成本保本线已达 ¥{}，真实成交价 ¥{} 无法覆盖固定运费与平台扣点",
                zero_be.amount.round_dp(2),
                deal_cny.amount.round_dp(2)
            );
            return GateVerdict::reject(rule, reason);
        }
        GateVerdict::Pass
    }
}

/// 插件 2：红海价格挤压检查（竞品卖家超阈值且真实成交价贴近盈亏平衡线）。
pub struct RedOceanPriceSqueezePlugin;

impl GatePlugin for RedOceanPriceSqueezePlugin {
    fn id(&self) -> &'static str {
        "red_ocean_price_squeeze"
    }

    fn evaluate(&self, rule: &GateRuleSpec, ctx: &GateContext<'_>) -> GateVerdict {
        let Some(post) = ctx.post_source else {
            return GateVerdict::Pass;
        };
        if !post.has_valid_source {
            return GateVerdict::Pass;
        }
        let min_sellers = param_i64(rule, "min_sellers").unwrap_or(40);
        let mult = param_decimal(rule, "breakeven_mult").unwrap_or_else(|| Decimal::new(120, 2));
        let sellers = competition_count(&ctx.snapshot.competition);
        if sellers <= min_sellers {
            return GateVerdict::Pass;
        }
        let threshold = (post.breakeven_price_cny.amount * mult).round_dp(2);
        if post.deal_price_cny.amount <= threshold {
            let reason = format!(
                "在售跟卖 {sellers} 家超过 {min_sellers} 家，且真实成交价 ¥{} ≤ 盈亏平衡价 ¥{} × {mult}（¥{threshold}），属于红海价格战",
                post.deal_price_cny.amount.round_dp(2),
                post.breakeven_price_cny.amount.round_dp(2),
            );
            return GateVerdict::reject(rule, reason);
        }
        GateVerdict::Pass
    }
}

/// 插件 3：货架跟卖模式下检查是否存在跨境直邮可跟卖资格。
pub struct CrossBorderFollowablePlugin;

impl GatePlugin for CrossBorderFollowablePlugin {
    fn id(&self) -> &'static str {
        "cross_border_followable_gate"
    }

    fn evaluate(&self, rule: &GateRuleSpec, ctx: &GateContext<'_>) -> GateVerdict {
        if let CompetitionSignal::FollowSell {
            cross_border_followable: false,
            ..
        } = ctx.snapshot.competition
        {
            let reason = if rule.reason_template.is_empty() {
                "非跨境直邮且无跨境跟卖卖家，无法跟卖".to_string()
            } else {
                rule.reason_template.clone()
            };
            return GateVerdict::reject(rule, reason);
        }
        GateVerdict::Pass
    }
}

fn param_i64(rule: &GateRuleSpec, key: &str) -> Option<i64> {
    match rule.params.get(key) {
        Some(MetricValue::Int(i)) => Some(*i),
        Some(MetricValue::Decimal(d)) => d.to_string().parse::<i64>().ok(),
        _ => None,
    }
}

fn param_decimal(rule: &GateRuleSpec, key: &str) -> Option<Decimal> {
    match rule.params.get(key) {
        Some(MetricValue::Decimal(d)) => Some(*d),
        Some(MetricValue::Int(i)) => Some(Decimal::from(*i)),
        _ => None,
    }
}
