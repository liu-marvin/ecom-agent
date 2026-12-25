//! 声明式指标解析与确定性比较算子引擎（纯函数、无动态字典）。

use platform_spi::{CompetitionSignal, MetricValue};
use rust_decimal::Decimal;

use crate::policy::{GateOp, GateRuleSpec};

use super::{GateContext, GateVerdict};

/// 提取标准化竞争对手数量（供规则与内置插件共享）。
pub(super) fn competition_count(comp: &CompetitionSignal) -> i64 {
    match comp {
        CompetitionSignal::FollowSell { seller_count, .. } => *seller_count,
        CompetitionSignal::CreatorContent {
            active_creators, ..
        } => *active_creators,
        CompetitionSignal::BuyBox {
            competitor_count, ..
        } => *competitor_count,
        CompetitionSignal::Direct => 0,
    }
}

/// 解析履约尺寸与重量指标。
fn resolve_fulfillment_metric(path: &str, ctx: &GateContext<'_>) -> Option<MetricValue> {
    let f = &ctx.snapshot.fulfillment;
    match path {
        "fulfillment.weight_g" => f.weight_g.filter(|&w| w > 0).map(MetricValue::Int),
        "fulfillment.max_side_mm" => [f.length_mm, f.width_mm, f.height_mm]
            .into_iter()
            .flatten()
            .filter(|&v| v > 0)
            .max()
            .map(MetricValue::Int),
        "fulfillment.sum_sides_mm" => match (f.length_mm, f.width_mm, f.height_mm) {
            (Some(l), Some(w), Some(h)) if l > 0 && w > 0 && h > 0 => {
                Some(MetricValue::Int(l + w + h))
            }
            _ => None,
        },
        "fulfillment.delivery_scope" => {
            let s = f.delivery_scope.trim();
            (!s.is_empty()).then(|| MetricValue::Text(s.to_string()))
        }
        _ => None,
    }
}

/// 解析搜后盈利与压力测试指标（未压线时不返回 `next_shipping_tier_margin`，防止误杀）。
fn resolve_post_metric(path: &str, ctx: &GateContext<'_>) -> Option<MetricValue> {
    let post = ctx.post_source?;
    match path {
        "post.has_valid_source" => Some(MetricValue::Bool(post.has_valid_source)),
        "post.above_breakeven" => Some(MetricValue::Bool(
            post.deal_price_cny.amount >= post.breakeven_price_cny.amount,
        )),
        "post.expected_margin" => Some(MetricValue::Decimal(post.expected_margin)),
        "post.expected_profit_cny" => Some(MetricValue::Decimal(post.expected_profit_cny.amount)),
        "post.price_drop_8pct_margin" => post.price_drop_8pct_margin.map(MetricValue::Decimal),
        "post.next_shipping_tier_margin" => post
            .near_shipping_tier_boundary
            .then_some(post.next_shipping_tier_margin)
            .flatten()
            .map(MetricValue::Decimal),
        _ => None,
    }
}

/// 从强类型 `GateContext` 与 `MarketSnapshot` 解析指标值，缺失返回 `None`。
pub(super) fn resolve_metric(path: &str, ctx: &GateContext<'_>) -> Option<MetricValue> {
    if path.starts_with("fulfillment.") {
        return resolve_fulfillment_metric(path, ctx);
    }
    if path.starts_with("post.") {
        return resolve_post_metric(path, ctx);
    }
    match path {
        "demand.monthly_sales" => Some(MetricValue::Int(ctx.snapshot.demand.monthly_sales)),
        "demand.turnover_pct" => ctx.snapshot.demand.turnover_pct.map(MetricValue::Decimal),
        "demand.shelf_days" => ctx.snapshot.demand.shelf_days.map(MetricValue::Int),
        "competition.count" => Some(MetricValue::Int(competition_count(
            &ctx.snapshot.competition,
        ))),
        "competition.cross_border_followable" => match ctx.snapshot.competition {
            CompetitionSignal::FollowSell {
                cross_border_followable,
                ..
            } => Some(MetricValue::Bool(cross_border_followable)),
            _ => None,
        },
        "risk.return_cancel_rate" => ctx
            .snapshot
            .risk
            .return_cancel_rate
            .map(MetricValue::Decimal),
        "risk.ad_spend_ratio" => ctx.snapshot.risk.ad_spend_ratio.map(MetricValue::Decimal),
        "risk.review_count" => ctx.snapshot.risk.review_count.map(MetricValue::Int),
        "risk.rating" => ctx.snapshot.risk.rating.map(MetricValue::Decimal),
        "deal.price_cny" => ctx
            .deal_price_cny
            .filter(|m| m.amount > Decimal::ZERO)
            .map(|m| MetricValue::Decimal(m.amount)),
        other => ctx.snapshot.metrics.get(other).cloned(),
    }
}

fn as_decimal(val: &MetricValue) -> Option<Decimal> {
    match val {
        MetricValue::Int(i) => Some(Decimal::from(*i)),
        MetricValue::Decimal(d) => Some(*d),
        _ => None,
    }
}

fn eval_op(actual: &MetricValue, op: GateOp, expected: Option<&MetricValue>) -> bool {
    let Some(exp) = expected else {
        return op == GateOp::Exists;
    };
    match op {
        GateOp::Exists => true,
        GateOp::Gt => as_decimal(actual)
            .zip(as_decimal(exp))
            .is_none_or(|(a, e)| a > e),
        GateOp::Gte => as_decimal(actual)
            .zip(as_decimal(exp))
            .is_none_or(|(a, e)| a >= e),
        GateOp::Lt => as_decimal(actual)
            .zip(as_decimal(exp))
            .is_none_or(|(a, e)| a < e),
        GateOp::Lte => as_decimal(actual)
            .zip(as_decimal(exp))
            .is_none_or(|(a, e)| a <= e),
        GateOp::Eq => values_equal(actual, exp),
        GateOp::Neq => !values_equal(actual, exp),
        GateOp::Between => match (as_decimal(actual), exp) {
            (Some(a), MetricValue::DecimalRange { min, max }) => a >= *min && a <= *max,
            _ => true,
        },
        GateOp::In => match (actual, exp) {
            (MetricValue::Text(t), MetricValue::StringList(list)) => list.iter().any(|x| x == t),
            _ => true,
        },
    }
}

fn values_equal(a: &MetricValue, b: &MetricValue) -> bool {
    if let (Some(da), Some(db)) = (as_decimal(a), as_decimal(b)) {
        return da == db;
    }
    match (a, b) {
        (MetricValue::Bool(x), MetricValue::Bool(y)) => x == y,
        (MetricValue::Text(x), MetricValue::Text(y)) => x == y,
        _ => a == b,
    }
}

/// 评估单条声明式表达式规则；指标缺失时除 `Exists` 外默认跳过放行以防误杀可选字段。
pub(super) fn evaluate_expr_rule(rule: &GateRuleSpec, ctx: &GateContext<'_>) -> GateVerdict {
    let (Some(metric), Some(op)) = (rule.metric.as_deref(), rule.op) else {
        return GateVerdict::Pass;
    };
    let actual = resolve_metric(metric, ctx);
    if op == GateOp::Exists {
        return if actual.is_some() {
            GateVerdict::Pass
        } else {
            GateVerdict::reject(
                rule,
                format!("{}（缺少指标 {metric}）", rule.reason_template),
            )
        };
    }
    let Some(act) = actual else {
        return GateVerdict::Pass;
    };
    if eval_op(&act, op, rule.value.as_ref()) {
        GateVerdict::Pass
    } else {
        let reason = if rule.reason_template.is_empty() {
            format!("指标 {metric} 未满足门禁要求（实际={act:?}）")
        } else {
            format!("{}（实际={}）", rule.reason_template, format_metric(&act))
        };
        GateVerdict::reject(rule, reason)
    }
}

fn format_metric(v: &MetricValue) -> String {
    match v {
        MetricValue::Bool(b) => b.to_string(),
        MetricValue::Int(i) => i.to_string(),
        MetricValue::Decimal(d) => d.round_dp(4).to_string(),
        MetricValue::Text(s) => s.clone(),
        MetricValue::StringList(list) => list.join(","),
        MetricValue::DecimalRange { min, max } => format!("{min}..{max}"),
    }
}
