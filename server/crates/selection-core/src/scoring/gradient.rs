//! 连续梯度蓝海评分插件（`blue_ocean_gradient_v2`，零 I/O、零平台硬编码）。
//!
//! 特点：
//! - 使用连续平滑曲线（线性、对数、倒 U 甜点）替代阶梯断崖；
//! - 修复对数反比归一化 `+1` 边界偏移（保证 `x == good` 精确得 100 分）；
//! - 支持可解释 `ScorePenalty` 扣分明细与单维上限；仅作排序与分级，不做准入否决。

use platform_spi::{CompetitionSignal, Decimal, MetricValue};
use rust_decimal::prelude::ToPrimitive;

use super::{BlueOceanDimension, BlueOceanGrade, BlueOceanReport, ScoreInput, ScorePenalty};

/// 把 f64 安全转换并钳位到 `0..=100` 百分制 `Decimal`（保留 2 位小数）。
pub(crate) fn clamp_score_f64(val: f64) -> Decimal {
    if !val.is_finite() {
        return Decimal::ZERO;
    }
    let clamped = val.clamp(0.0, 100.0);
    Decimal::from_f64_retain(clamped)
        .unwrap_or(Decimal::ZERO)
        .round_dp(2)
}

/// 把 `Decimal` 钳位到 `0..=100`。
fn clamp100(val: Decimal) -> Decimal {
    val.max(Decimal::ZERO).min(Decimal::from(100))
}

/// 正向线性归一化：`[lo, hi]` 映射到 `[0, 100]`。
pub(crate) fn norm_linear(x: f64, lo: f64, hi: f64) -> Decimal {
    if hi <= lo || x <= lo {
        return Decimal::ZERO;
    }
    if x >= hi {
        return Decimal::from(100);
    }
    clamp_score_f64((x - lo) / (hi - lo) * 100.0)
}

/// 反向线性归一化：`<= good` 得 100 分，`>= bad` 得 0 分。
pub(crate) fn norm_inv_linear(x: f64, good: f64, bad: f64) -> Decimal {
    if bad <= good || x >= bad {
        return Decimal::ZERO;
    }
    if x <= good {
        return Decimal::from(100);
    }
    clamp_score_f64((bad - x) / (bad - good) * 100.0)
}

/// 对数反比归一化（已修正 `+1` 偏移）：当 `x == good` 时精确返回 100.00。
pub(crate) fn norm_inv_log(x: f64, good: f64, bad: f64) -> Decimal {
    if bad <= good || good < 0.0 || x >= bad {
        return Decimal::ZERO;
    }
    if x <= good {
        return Decimal::from(100);
    }
    let num = (bad + 1.0).ln() - (x + 1.0).ln();
    let den = (bad + 1.0).ln() - (good + 1.0).ln();
    if den <= 0.0 {
        return Decimal::ZERO;
    }
    clamp_score_f64(num / den * 100.0)
}

/// 倒 U 型中尾甜点曲线：`[sweet_lo, sweet_hi]` 满分，`<= min` 或 `>= max` 为 0。
pub(crate) fn score_inverted_u(
    x: f64,
    min_val: f64,
    sweet_lo: f64,
    sweet_hi: f64,
    max_val: f64,
) -> Decimal {
    if x <= min_val || x >= max_val {
        return Decimal::ZERO;
    }
    if x < sweet_lo {
        return norm_linear(x, min_val, sweet_lo);
    }
    if x <= sweet_hi {
        return Decimal::from(100);
    }
    norm_inv_linear(x, sweet_hi, max_val)
}

fn neutral(input: &ScoreInput<'_>) -> (u32, Decimal) {
    let raw = input.policy.scoring.missing_data_neutral_score.min(100);
    (raw, Decimal::from(raw))
}

fn metric_f64(input: &ScoreInput<'_>, key: &str) -> Option<f64> {
    match input.snapshot.metrics.get(key) {
        Some(MetricValue::Decimal(d)) => d.to_f64(),
        Some(MetricValue::Int(i)) => Some(*i as f64),
        _ => None,
    }
}

fn metric_i64(input: &ScoreInput<'_>, key: &str) -> Option<i64> {
    match input.snapshot.metrics.get(key) {
        Some(MetricValue::Int(i)) => Some(*i),
        _ => None,
    }
}

fn metric_bool(input: &ScoreInput<'_>, key: &str) -> bool {
    matches!(
        input.snapshot.metrics.get(key),
        Some(MetricValue::Bool(true))
    )
}

fn push_penalty(
    penalties: &mut Vec<ScorePenalty>,
    cap: Decimal,
    used: &mut Decimal,
    code: &str,
    dimension: &str,
    raw_points: Decimal,
    reason: String,
) -> Decimal {
    let avail = (cap - *used).max(Decimal::ZERO);
    let actual = raw_points.max(Decimal::ZERO).min(avail).round_dp(2);
    if actual <= Decimal::ZERO {
        return Decimal::ZERO;
    }
    *used += actual;
    penalties.push(ScorePenalty {
        code: code.to_string(),
        dimension: dimension.to_string(),
        points: actual,
        reason,
    });
    actual
}

fn score_demand_grad(
    input: &ScoreInput<'_>,
    penalties: &mut Vec<ScorePenalty>,
) -> (Decimal, String, bool) {
    let d = &input.snapshot.demand;
    if d.monthly_sales <= 0 && d.monthly_sales_revenue.is_none() && d.turnover_pct.is_none() {
        let (n, val) = neutral(input);
        return (val, format!("需求信号缺失，按中性 {n} 分占位"), true);
    }
    // 倒 U 型中尾甜点：月销 15~120 件满分，>450 件逐步递减防巨头垄断
    let mut score = score_inverted_u(d.monthly_sales as f64, 3.0, 15.0, 120.0, 450.0);
    let mut used = Decimal::ZERO;
    if let Some(turn) = d.turnover_pct.and_then(|v| v.to_f64()) {
        if turn > 0.0 {
            let bonus = norm_linear(turn, 0.05, 0.40) * Decimal::new(15, 2);
            score = clamp100(score + bonus);
        } else if turn < 0.0 {
            let pen = norm_linear(-turn, 0.0, 0.50) * Decimal::new(20, 2);
            let ded = push_penalty(
                penalties,
                Decimal::from(30),
                &mut used,
                "negative_turnover_trend",
                "demand",
                pen,
                format!("月周转动态 {:.1}% 为负，动销呈下滑趋势", turn * 100.0),
            );
            score = clamp100(score - ded);
        }
    }
    if d.monthly_sales > 250 {
        let pen = norm_linear(d.monthly_sales as f64, 250.0, 500.0) * Decimal::new(20, 2);
        let ded = push_penalty(
            penalties,
            Decimal::from(30),
            &mut used,
            "head_monopoly_risk",
            "demand",
            pen,
            format!(
                "月销 {} 件偏头部爆款区间，独立新品冷启动竞争阻力较高",
                d.monthly_sales
            ),
        );
        score = clamp100(score - ded);
    }
    (
        score.round_dp(2),
        format!(
            "月销 {} 件（倒 U 甜点连续评分，demand 扣减 {used} 分）",
            d.monthly_sales
        ),
        false,
    )
}

fn score_price_grad(
    input: &ScoreInput<'_>,
    penalties: &mut Vec<ScorePenalty>,
) -> (Decimal, String, bool) {
    let (n, val) = neutral(input);
    let (Some(deal), Some(be)) = (input.deal_price_cny, input.breakeven_price_cny) else {
        return (
            val,
            format!("缺少成交价或保本价，价格空间按中性 {n} 分占位"),
            true,
        );
    };
    if be.amount <= Decimal::ZERO {
        return (val, format!("保本价非正，价格空间按中性 {n} 分占位"), true);
    }
    let ratio = (deal.amount / be.amount).to_f64().unwrap_or(1.0);
    let mut score = norm_linear(ratio, 1.0, 2.2) * Decimal::new(70, 2);
    let margin_val = input
        .expected_margin
        .and_then(|m| m.to_f64())
        .unwrap_or(0.0);
    score += norm_linear(margin_val, 0.08, 0.38) * Decimal::new(30, 2);

    let mut used = Decimal::ZERO;
    if let Some(war_ratio) = metric_f64(input, "price_war_ratio") {
        if war_ratio < 0.85 {
            let pen = norm_inv_linear(war_ratio, 0.85, 0.65) * Decimal::new(25, 2);
            let ded = push_penalty(
                penalties,
                Decimal::from(25),
                &mut used,
                "price_war_near_boundary",
                "price_space",
                pen,
                format!(
                    "最低报价仅为成交价 {:.1}%，存在低价倾销挤压风险",
                    war_ratio * 100.0
                ),
            );
            score = clamp100(score - ded);
        }
    }
    let est = input.purchase_cost_missing;
    let prefix = if est { "搜前零采购估算：" } else { "" };
    (
        clamp100(score).round_dp(2),
        format!(
            "{prefix}成交/保本={ratio:.2}倍，预期净利率 {:.1}%",
            margin_val * 100.0
        ),
        est,
    )
}

fn score_comp_grad(
    input: &ScoreInput<'_>,
    penalties: &mut Vec<ScorePenalty>,
) -> (Decimal, String, bool) {
    let sellers = match &input.snapshot.competition {
        CompetitionSignal::FollowSell { seller_count, .. } => *seller_count,
        CompetitionSignal::CreatorContent {
            active_creators, ..
        } => *active_creators,
        CompetitionSignal::BuyBox {
            competitor_count, ..
        } => *competitor_count,
        CompetitionSignal::Direct => 1,
    };
    if sellers <= 0 && metric_f64(input, "local_seller_ratio").is_none() {
        let (n, val) = neutral(input);
        return (val, format!("竞争数据缺失，按中性 {n} 分占位"), true);
    }
    let mut score = norm_inv_log(sellers.max(1) as f64, 1.0, 80.0);
    let mut used = Decimal::ZERO;
    if let Some(local_ratio) = metric_f64(input, "local_seller_ratio") {
        if local_ratio > 0.35 {
            let pen = norm_linear(local_ratio, 0.35, 0.85) * Decimal::new(22, 2);
            let ded = push_penalty(
                penalties,
                Decimal::from(22),
                &mut used,
                "local_fulfillment_pressure",
                "competition",
                pen,
                format!(
                    "本土仓卖家占比 {:.0}%，跨境直邮配送时效处于劣势",
                    local_ratio * 100.0
                ),
            );
            score = clamp100(score - ded);
        }
    }
    (
        clamp100(score).round_dp(2),
        format!("竞品/卖家 {sellers} 位（对数平滑，本土压力扣减 {used} 分）"),
        false,
    )
}

fn score_ful_grad(
    input: &ScoreInput<'_>,
    penalties: &mut Vec<ScorePenalty>,
) -> (Decimal, String, bool) {
    let f = &input.snapshot.fulfillment;
    let Some(weight_g) = f.weight_g.filter(|&w| w > 0) else {
        let (n, val) = neutral(input);
        return (
            val,
            format!("缺少重量信息，履约维度按中性 {n} 分占位"),
            true,
        );
    };
    let mut score = norm_inv_log(weight_g as f64, 100.0, 4500.0);
    let mut used = Decimal::ZERO;
    let exempt = metric_i64(input, "volumetric_exempt_weight_g");
    let divisor = metric_i64(input, "volumetric_divisor").unwrap_or(6000);
    if exempt.is_none_or(|limit| weight_g > limit) {
        if let (Some(l), Some(w), Some(h)) = (f.length_mm, f.width_mm, f.height_mm) {
            if l > 0 && w > 0 && h > 0 && divisor > 0 {
                let vol_g = (l as f64) * (w as f64) * (h as f64) / (divisor as f64);
                let ratio = vol_g / (weight_g as f64);
                if ratio > 1.2 {
                    let pen = norm_linear(ratio, 1.2, 3.5) * Decimal::new(25, 2);
                    let ded = push_penalty(
                        penalties,
                        Decimal::from(25),
                        &mut used,
                        "volumetric_bulky_penalty",
                        "fulfillment",
                        pen,
                        format!("抛重/实重比 {ratio:.2}（除数 {divisor}），体积运费敏感"),
                    );
                    score = clamp100(score - ded);
                }
            }
        }
    }
    if metric_bool(input, "density_anomaly") {
        let ded = push_penalty(
            penalties,
            Decimal::from(30),
            &mut used,
            "density_anomaly",
            "fulfillment",
            Decimal::from(10),
            "表观密度超出正常区间，请核对重量或包装尺寸是否标错".to_string(),
        );
        score = clamp100(score - ded);
    }
    (
        clamp100(score).round_dp(2),
        format!("实重 {weight_g}g（对数连续评分，扣减 {used} 分）"),
        false,
    )
}

fn score_risk_grad(
    input: &ScoreInput<'_>,
    penalties: &mut Vec<ScorePenalty>,
) -> (Decimal, String, bool) {
    let r = &input.snapshot.risk;
    let Some(ret) = r.return_cancel_rate.and_then(|v| v.to_f64()) else {
        let (n, val) = neutral(input);
        return (
            val,
            format!("缺少退货取消率，售后健康按中性 {n} 分占位"),
            true,
        );
    };
    let mut score = norm_inv_linear(ret, 0.02, 0.16);
    let mut used = Decimal::ZERO;
    if let Some(ad) = r.ad_spend_ratio.and_then(|v| v.to_f64()) {
        if ad > 0.12 {
            let pen = norm_linear(ad, 0.12, 0.30) * Decimal::new(20, 2);
            let ded = push_penalty(
                penalties,
                Decimal::from(20),
                &mut used,
                "high_ad_dependency",
                "risk_health",
                pen,
                format!("广告费占比 {:.1}% 偏高，自然流量偏弱", ad * 100.0),
            );
            score = clamp100(score - ded);
        }
    }
    if metric_i64(input, "pack_qty").is_some_and(|q| q > 1) {
        let ded = push_penalty(
            penalties,
            Decimal::from(25),
            &mut used,
            "multi_pack_check",
            "risk_health",
            Decimal::from(5),
            "识别为多件装规格，请确认采购成本已按套数同步".to_string(),
        );
        score = clamp100(score - ded);
    }
    (
        clamp100(score).round_dp(2),
        format!(
            "退货取消率 {:.1}%（连续梯度评分，扣减 {used} 分）",
            ret * 100.0
        ),
        false,
    )
}

/// 连续梯度 5 维评分入口。
pub(super) fn score_gradient(input: &ScoreInput<'_>) -> BlueOceanReport {
    let weights = input.policy.normalized_weights();
    let mut dimensions = Vec::new();
    let mut penalties = Vec::new();
    let mut estimated_dims = Vec::new();
    let mut total = Decimal::ZERO;

    for spec in &input.policy.scoring.dimensions {
        if !spec.enabled {
            continue;
        }
        let weight = weights.get(&spec.key).copied().unwrap_or(Decimal::ZERO);
        let (score, reason, estimated) = match spec.key.as_str() {
            "demand" => score_demand_grad(input, &mut penalties),
            "price_space" => score_price_grad(input, &mut penalties),
            "competition" => score_comp_grad(input, &mut penalties),
            "fulfillment" => score_ful_grad(input, &mut penalties),
            "risk_health" => score_risk_grad(input, &mut penalties),
            _ => {
                let (n, val) = neutral(input);
                (val, format!("未知维度 {}，中性 {n} 分", spec.key), true)
            }
        };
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
        penalties,
    }
}
