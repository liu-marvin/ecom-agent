//! 利润引擎 —— 严格按 PRD 公式。真实计算，无估算/无 mock。
//! 售价推导：P = 成本固定 / (1 - 佣金率 - 广告率 - 提现手续费率 - 目标利润率)
use serde_json::json;

pub struct PricingInput {
    pub source_price: f64,
    pub domestic_logistics: f64,
    pub intl_logistics: f64,
    pub agent_fee: f64,
    pub other_fee: f64,
    pub category_commission_rate: f64,
    pub ad_fee_rate: f64,
    pub withdrawal_fee_rate: f64,
    pub target_margin: f64,
}

pub fn compute_pricing(i: &PricingInput) -> serde_json::Value {
    let cost_fixed =
        i.source_price + i.domestic_logistics + i.intl_logistics + i.agent_fee + i.other_fee;
    let denom =
        1.0 - i.category_commission_rate - i.ad_fee_rate - i.withdrawal_fee_rate - i.target_margin;
    if denom <= 0.0 {
        return json!({
            "valid": false,
            "reason": "目标利润率 + 类目佣金% + 广告费% + 提现手续费% 已超过 100%，无法定价",
            "cost_fixed": round2(cost_fixed)
        });
    }
    let my_price = cost_fixed / denom;
    let profit = my_price
        - cost_fixed
        - my_price * i.category_commission_rate
        - my_price * i.ad_fee_rate
        - my_price * i.withdrawal_fee_rate;
    let margin = if my_price != 0.0 {
        profit / my_price
    } else {
        0.0
    };
    json!({
        "valid": true,
        "cost_fixed": round2(cost_fixed),
        "my_price": round2(my_price),
        "profit": round2(profit),
        "profit_margin": round4(margin),
        "commission_amt": round2(my_price * i.category_commission_rate),
        "ad_amt": round2(my_price * i.ad_fee_rate),
        "withdrawal_amt": round2(my_price * i.withdrawal_fee_rate),
    })
}

/// 给定售价反向计算利润/利润率。
pub fn profit_at_price(price: f64, i: &PricingInput) -> serde_json::Value {
    let cost_fixed =
        i.source_price + i.domestic_logistics + i.intl_logistics + i.agent_fee + i.other_fee;
    let profit = price
        - cost_fixed
        - price * i.category_commission_rate
        - price * i.ad_fee_rate
        - price * i.withdrawal_fee_rate;
    let margin = if price != 0.0 { profit / price } else { 0.0 };
    json!({
        "price": price,
        "profit": round2(profit),
        "profit_margin": round4(margin),
        "withdrawal_amt": round2(price * i.withdrawal_fee_rate),
    })
}

/// 市场价天花板（卢布）：采集价与跟卖最低价的算术平均。
///
/// 只有一个有效时取该有效值；两者都无效（0 或未采到哨兵 -1）返回 0，
/// 由调用方回退到成本定价，不因此丢弃商品。
pub fn market_ceiling_rub(collection_rub: f64, follow_lowest_rub: f64) -> f64 {
    let a = if collection_rub > 0.0 {
        collection_rub
    } else {
        0.0
    };
    let b = if follow_lowest_rub > 0.0 {
        follow_lowest_rub
    } else {
        0.0
    };
    match (a > 0.0, b > 0.0) {
        (true, true) => (a + b) / 2.0,
        (true, false) => a,
        (false, true) => b,
        (false, false) => 0.0,
    }
}

/// 竞品利润的参照售价（人民币）：跟卖最低价优先，否则采集价。
///
/// 「竞品实际卖多少钱」是市场属性，与我方「核价方式」无关——切换核价方式
/// 只应改变「我的定价」，竞品利润必须保持不动。
pub fn competitor_reference_rmb(collection_rub: f64, follow_lowest_rub: f64, rate: f64) -> f64 {
    let rub = if follow_lowest_rub > 0.0 {
        follow_lowest_rub
    } else if collection_rub > 0.0 {
        collection_rub
    } else {
        0.0
    };
    if rate > 0.0 && rub > 0.0 {
        rub * rate
    } else {
        0.0
    }
}

/// 以竞品参照售价反算「竞品利润」（竞品售价 + 我方成本下的利润）。
pub fn competitor_profit_at(reference_rmb: f64, i: &PricingInput) -> f64 {
    if reference_rmb <= 0.0 {
        return 0.0;
    }
    profit_at_price(reference_rmb, i)
        .get("profit")
        .and_then(|v| v.as_f64())
        .unwrap_or(0.0)
}

/// 按市场价上限定价的结果。
pub struct CeilingPrice {
    /// 我的售价（人民币）：有市场基准时即天花板价，无基准时为成本反推价。
    pub my_price: f64,
    /// 该售价下的实际销售毛利率。
    pub margin: f64,
    /// 实际毛利率是否达到任务设定的最低利润率（门槛）。
    pub qualifies: bool,
    /// 是否因缺失市场基准而回退到成本定价。
    pub fallback: bool,
}

/// 定价：目标利润率只作准入线，不参与售价推导。
///
/// `ceiling_rmb > 0` 时售价直接取天花板价，利润率由 `profit_at_price` 正算
/// （能到 50% 就按 50% 记）；`ceiling_rmb <= 0` 时回退 `compute_pricing`
/// 按门槛利润率反推成本定价，并一律视为达标（纳入人工判断，不丢弃）。
pub fn price_at_ceiling(ceiling_rmb: f64, i: &PricingInput) -> CeilingPrice {
    if ceiling_rmb > 0.0 {
        let comp = profit_at_price(ceiling_rmb, i);
        let margin = comp
            .get("profit_margin")
            .and_then(|v| v.as_f64())
            .unwrap_or(0.0);
        return CeilingPrice {
            my_price: ceiling_rmb,
            margin,
            qualifies: margin >= i.target_margin - 1e-9,
            fallback: false,
        };
    }
    let p = compute_pricing(i);
    CeilingPrice {
        my_price: p
            .get("my_price")
            .and_then(|v| v.as_f64())
            .unwrap_or(0.0),
        margin: p
            .get("profit_margin")
            .and_then(|v| v.as_f64())
            .unwrap_or(0.0),
        qualifies: true,
        fallback: true,
    }
}

fn round2(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}
fn round4(v: f64) -> f64 {
    (v * 10000.0).round() / 10000.0
}

#[cfg(test)]
#[path = "tests_profit.rs"]
mod tests_profit;
