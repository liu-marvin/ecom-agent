//! 5 维蓝海评分的纯函数实现（零 I/O、零平台硬编码、零动态字典）。
//!
//! 每个维度返回 `(0~100 分数, 中文拆解理由, 是否估算占位)`；
//! 缺失输入一律以中性 50 分 + 明文理由兜底，绝不做准入否决。

use platform_spi::{CompetitionSignal, Decimal, FulfillmentSignal, MetricValue};
use std::collections::BTreeMap;

use super::ScoreInput;

/// 读取策略配置的中性占位分（收敛到 0~100）。
fn neutral_score(input: &ScoreInput<'_>) -> (u32, Decimal) {
    let raw = input.policy.scoring.missing_data_neutral_score.min(100);
    (raw, Decimal::from(raw))
}

/// 把分数收敛到 0~100。
fn clamp100(value: Decimal) -> Decimal {
    value.max(Decimal::ZERO).min(Decimal::from(100))
}

/// 递增维度分段线性插值：`points` 为升序的 `(输入, 分数)` 锚点（从 `(0, 0)` 起步）。
fn i64_tier_asc(value: i64, points: &[(i64, i64)]) -> Decimal {
    let value = value.max(0);
    let mut previous = (0_i64, 0_i64);
    for &(point, score) in points {
        if value <= point {
            if point <= previous.0 {
                return Decimal::from(score);
            }
            let ratio = Decimal::from(value - previous.0) / Decimal::from(point - previous.0);
            return Decimal::from(previous.1) + Decimal::from(score - previous.1) * ratio;
        }
        previous = (point, score);
    }
    Decimal::from(points.last().map(|item| item.1).unwrap_or(0))
}

/// 递减维度分段线性插值（越小越好）：`value <= points[0].0` 直接给首锚点最高分。
fn i64_tier_desc(value: i64, points: &[(i64, i64)]) -> Decimal {
    let value = value.max(0);
    let Some(&(first_x, first_y)) = points.first() else {
        return Decimal::ZERO;
    };
    if value <= first_x {
        return Decimal::from(first_y);
    }
    for pair in points.windows(2) {
        let (x0, y0) = pair[0];
        let (x1, y1) = pair[1];
        if value <= x1 {
            if x1 <= x0 {
                return Decimal::from(y1);
            }
            let ratio = Decimal::from(value - x0) / Decimal::from(x1 - x0);
            return Decimal::from(y0) + Decimal::from(y1 - y0) * ratio;
        }
    }
    Decimal::from(points.last().map(|item| item.1).unwrap_or(0))
}

/// 小数分段线性插值：`points` 为升序的 `(输入, 分数)` 锚点。
fn decimal_tier(value: Decimal, points: &[(Decimal, Decimal)], fallback: Decimal) -> Decimal {
    let mut previous = (Decimal::ZERO, Decimal::ZERO);
    for &(point, score) in points {
        if value <= point {
            if point <= previous.0 {
                return score;
            }
            let ratio = (value - previous.0) / (point - previous.0);
            return previous.1 + (score - previous.1) * ratio;
        }
        previous = (point, score);
    }
    points.last().map(|item| item.1).unwrap_or(fallback)
}

/// 需求热度：月销主锚 + 月销额/周转/浏览/上架天数次级融合。
pub(super) fn demand(input: &ScoreInput<'_>) -> (Decimal, String, bool) {
    let signal = &input.snapshot.demand;
    let has_any_signal = signal.monthly_sales > 0
        || signal.monthly_sales_revenue.is_some()
        || signal.turnover_pct.is_some()
        || signal.card_views.is_some_and(|v| v > 0)
        || signal.search_views.is_some_and(|v| v > 0)
        || signal.shelf_days.is_some();
    if !has_any_signal {
        let (n, neutral) = neutral_score(input);
        return (
            neutral,
            format!("月销量与成交额均缺失，需求热度按中性 {n} 分占位"),
            true,
        );
    }
    let mut score = i64_tier_asc(signal.monthly_sales, &[(10, 40), (30, 70), (100, 100)]);
    let mut boosts: Vec<&str> = Vec::new();
    if signal
        .monthly_sales_revenue
        .as_ref()
        .is_some_and(|r| r.amount > Decimal::ZERO)
    {
        score += Decimal::from(10);
        boosts.push("月销额");
    }
    if signal.turnover_pct.is_some_and(|v| v > Decimal::ZERO) {
        score += Decimal::from(10);
        boosts.push("周转");
    }
    if signal.card_views.is_some_and(|v| v > 0) || signal.search_views.is_some_and(|v| v > 0) {
        score += Decimal::from(10);
        boosts.push("浏览");
    }
    if signal.shelf_days.is_some_and(|d| d > 0 && d <= 90) {
        score += Decimal::from(5);
        boosts.push("上架天数短");
    }
    let boost_text = if boosts.is_empty() {
        "无可叠加次级信号".to_string()
    } else {
        format!("叠加{}次级信号", boosts.join("/"))
    };
    (
        clamp100(score),
        format!("月销量 {} 件；{boost_text}", signal.monthly_sales),
        false,
    )
}

/// 价格空间：成交价相对盈亏平衡价的倍数 + 预期利润率 + 挂牌折扣深度；搜前无采购价时估算占位。
pub(super) fn price_space(input: &ScoreInput<'_>) -> (Decimal, String, bool) {
    let (n, neutral) = neutral_score(input);
    let (Some(deal), Some(breakeven)) = (input.deal_price_cny, input.breakeven_price_cny) else {
        return (
            neutral,
            format!("搜前缺少成交价或盈亏平衡价，按零采购成本空间占位（估算 {n} 分）"),
            true,
        );
    };
    if breakeven.amount <= Decimal::ZERO {
        return (
            neutral,
            format!("盈亏平衡价非正，价格空间按中性 {n} 分占位"),
            true,
        );
    }
    let ratio = deal.amount / breakeven.amount;
    let mut score = decimal_tier(
        ratio,
        &[
            (Decimal::ONE, Decimal::from(20)),
            (Decimal::new(12, 1), Decimal::from(50)),
            (Decimal::new(15, 1), Decimal::from(80)),
            (Decimal::from(2), Decimal::from(100)),
        ],
        neutral,
    );
    if let Some(margin) = input.expected_margin {
        if margin >= Decimal::new(3, 1) {
            score += Decimal::from(10);
        } else if margin >= Decimal::new(2, 1) {
            score += Decimal::from(5);
        }
    }
    let mut discount_note = String::new();
    if let Some(depth) = input.snapshot.pricing_signals.discount_depth_pct {
        let depth = depth.max(Decimal::ZERO).min(Decimal::ONE);
        // 挂牌折扣深度作为次级因子：折扣越深说明挂牌锚点相对成交价留出的价格空间越大，最多加 15 分。
        let bonus = clamp100(depth * Decimal::from(30)).min(Decimal::from(15));
        score += bonus;
        discount_note = format!("，叠加挂牌折扣深度 {:.0}%", depth * Decimal::from(100));
    }
    let estimated = input.purchase_cost_missing;
    let reason = if estimated {
        format!(
            "搜前缺采购价，按零采购保本线估算：成交价/盈亏平衡价 = {ratio:.2} 倍{discount_note}"
        )
    } else {
        format!("成交价/盈亏平衡价 = {ratio:.2} 倍，叠加预期利润率与挂牌折扣修正{discount_note}")
    };
    (clamp100(score), reason, estimated)
}

/// 货架跟卖范式的竞争健康：人数越少得分越高 + 跨境可跟卖 + 报价离散度。
fn follow_sell_score(
    input: &ScoreInput<'_>,
    seller_count: i64,
    cross_border_ratio: Option<Decimal>,
    cross_border_followable: bool,
) -> (Decimal, String, bool) {
    if seller_count <= 0 && cross_border_ratio.is_none() {
        let (n, neutral) = neutral_score(input);
        return (
            neutral,
            format!("跟卖人数与跨境占比均缺失，竞争健康度按中性 {n} 分占位"),
            true,
        );
    }
    let mut score = i64_tier_desc(seller_count, &[(10, 100), (50, 85), (100, 55), (200, 25)]);
    if cross_border_followable {
        score += Decimal::from(10);
    }
    if let Some(ratio) = cross_border_ratio {
        score += clamp100(ratio * Decimal::from(20));
    }
    if let (Some(p50), Some(lowest)) = (
        input.snapshot.pricing_signals.follow_p50,
        input.snapshot.pricing_signals.follow_lowest,
    ) {
        if lowest.amount > Decimal::ZERO {
            let dispersion = p50.amount / lowest.amount;
            score += clamp100((dispersion - Decimal::ONE) * Decimal::from(40));
        }
    }
    (
        clamp100(score),
        format!("跟卖 {seller_count} 人，跨境可跟卖={cross_border_followable}，叠加报价离散度"),
        false,
    )
}

/// 竞争健康：按竞争范式分派，不做具体平台硬编码。
pub(super) fn competition(input: &ScoreInput<'_>) -> (Decimal, String, bool) {
    match &input.snapshot.competition {
        CompetitionSignal::FollowSell {
            seller_count,
            cross_border_ratio,
            cross_border_followable,
        } => follow_sell_score(
            input,
            *seller_count,
            *cross_border_ratio,
            *cross_border_followable,
        ),
        CompetitionSignal::CreatorContent {
            active_creators, ..
        } => {
            let score = i64_tier_desc(
                *active_creators,
                &[(10, 100), (50, 80), (200, 50), (500, 20)],
            );
            (
                score,
                format!("达人竞争范式，活跃达人 {active_creators} 位"),
                false,
            )
        }
        CompetitionSignal::BuyBox {
            competitor_count, ..
        } => {
            let score = i64_tier_desc(
                *competitor_count,
                &[(5, 100), (20, 75), (50, 45), (100, 20)],
            );
            (
                score,
                format!("BuyBox 竞争范式，竞品 {competitor_count} 个"),
                false,
            )
        }
        CompetitionSignal::Direct => (
            Decimal::from(90),
            "单店直营/无公开同款竞争，竞争健康度高".to_string(),
            false,
        ),
    }
}

/// 履约友好：越轻得分越高 + 体积抛重惩罚 + 国际运费占成交价比例修正。
pub(super) fn fulfillment(input: &ScoreInput<'_>) -> (Decimal, String, bool) {
    let signal = &input.snapshot.fulfillment;
    let intl_ratio = match (input.intl_shipping_cny, input.deal_price_cny) {
        (Some(ship), Some(deal)) if deal.amount > Decimal::ZERO && ship.amount > Decimal::ZERO => {
            Some(ship.amount / deal.amount)
        }
        _ => None,
    };
    let Some(weight) = signal.weight_g else {
        if let Some(ratio) = intl_ratio {
            let mut score = clamp100(Decimal::from(80) - ratio * Decimal::from(60));
            let (n, _) = neutral_score(input);
            if score > Decimal::from(n) {
                score = Decimal::from(n);
            }
            return (
                score,
                format!("缺少重量信息；按国际运费占成交价 {ratio:.2} 倍估算（权重上限 {n} 分）"),
                true,
            );
        }
        let (n, neutral) = neutral_score(input);
        return (
            neutral,
            format!("缺少重量与体积信息，履约友好度按中性 {n} 分占位"),
            true,
        );
    };
    let mut score = i64_tier_desc(weight, &[(500, 100), (1000, 80), (2000, 55), (5000, 15)]);
    apply_volumetric_penalty(signal, weight, &input.snapshot.metrics, &mut score);
    let mut extra = String::new();
    if let Some(ratio) = intl_ratio {
        if ratio > Decimal::new(15, 2) {
            score -= clamp100((ratio - Decimal::new(15, 2)) * Decimal::from(100));
        }
        extra = format!("，国际运费占成交价 {ratio:.2} 倍");
    }
    let mode_extra = fulfillment_mode_adjust(&signal.fulfillment_mode, &mut score);
    (
        clamp100(score),
        format!("实重 {weight}g，已按体积抛重比{extra}修正{mode_extra}"),
        false,
    )
}

/// 按策略注入的抛重除数与免抛重上限修正履约分；轻量小件免扣抛重分。
fn apply_volumetric_penalty(
    signal: &FulfillmentSignal,
    weight: i64,
    metrics: &BTreeMap<String, MetricValue>,
    score: &mut Decimal,
) {
    let exempt_g = match metrics.get("volumetric_exempt_weight_g") {
        Some(MetricValue::Int(v)) if *v > 0 => Some(*v),
        _ => None,
    };
    if exempt_g.is_some_and(|limit| weight <= limit) {
        return;
    }
    let divisor = match metrics.get("volumetric_divisor") {
        Some(MetricValue::Int(d)) if *d > 0 => *d,
        _ => 6000,
    };
    if let (Some(length), Some(width), Some(height)) =
        (signal.length_mm, signal.width_mm, signal.height_mm)
    {
        if weight > 0 && length > 0 && width > 0 && height > 0 {
            let volumetric_g = Decimal::from(length) * Decimal::from(width) * Decimal::from(height)
                / Decimal::from(divisor);
            let ratio = volumetric_g / Decimal::from(weight);
            if ratio > Decimal::ONE {
                *score -= clamp100((ratio - Decimal::ONE) * Decimal::from(30));
            }
        }
    }
}

/// 履约模式（`fulfillment_mode`）次级修正：跨境直邮更友好，本地仓配门槛更高。
fn fulfillment_mode_adjust(mode_raw: &str, score: &mut Decimal) -> String {
    let mode = mode_raw.trim().to_ascii_lowercase();
    if mode.contains("rfbs") || mode.contains("cross") {
        *score += Decimal::from(5);
        "，跨境直邮履约模式 +5".to_string()
    } else if mode.contains("fbo") {
        *score -= Decimal::from(8);
        "，本地 FBO 仓配履约门槛 -8".to_string()
    } else if mode.contains("fbs") {
        *score -= Decimal::from(4);
        "，本地 FBS 仓配履约门槛 -4".to_string()
    } else {
        String::new()
    }
}

/// 售后经营：退货取消率主锚 + 广告费/促销天数/加购/转化次级融合。
pub(super) fn risk_health(input: &ScoreInput<'_>) -> (Decimal, String, bool) {
    let signal = &input.snapshot.risk;
    let Some(return_rate) = signal.return_cancel_rate else {
        let (n, neutral) = neutral_score(input);
        return (
            neutral,
            format!("缺少退货取消率，售后经营健康度按中性 {n} 分占位"),
            true,
        );
    };
    let mut score = clamp100(Decimal::from(100) - return_rate * Decimal::from(400));
    if let Some(ad_ratio) = signal.ad_spend_ratio {
        score -= clamp100(ad_ratio * Decimal::from(50));
    }
    if let Some(days) = signal.promotion_days {
        if days >= 30 {
            score -= Decimal::from(12);
        } else if days >= 15 {
            score -= Decimal::from(8);
        } else if days > 0 {
            score -= Decimal::from(4);
        }
    }
    if signal.add_to_cart_rate.is_some_and(|v| v > Decimal::ZERO) {
        score += Decimal::from(5);
    }
    if signal.conversion_rate.is_some_and(|v| v > Decimal::ZERO) {
        score += Decimal::from(5);
    }
    let promo = signal
        .promotion_days
        .map(|d| format!("、促销 {d} 天"))
        .unwrap_or_default();
    (
        clamp100(score),
        format!("退货取消率 {return_rate}{promo}，已叠加广告/转化信号修正"),
        false,
    )
}
