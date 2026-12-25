//! 利润引擎 —— 严格按 PRD 公式。真实计算，无估算/无 mock。
//! 核心原则：正向算实际毛利率，目标利润率仅作准入线判定，不参与定价公式。
//! 决策逻辑：有市场天花板价→取天花板价；无天花板价→不自动定价，交人工决策。

use serde::{Deserialize, Serialize};
use serde_json::json;

// ── 建议定价（按目标净利率反推售价，2027 俄罗斯站点口径）──────────────────
/// 汇率：1 人民币 ≈ 11.2 卢布。仅用于电子服务费上下限折算与建议价卢布参考。
pub const RUB_PER_CNY: f64 = 11.2;
/// 进口 VAT：22/122 = 0.1803（含税售价中 VAt 占比）。留存 0.8197。
/// 注意：与上架申报 `config::vat_rate()`(0.1667) 是两套口径，不可混用。
pub const IMPORT_VAT_RATE: f64 = 0.1803;
pub const RETAINED_AFTER_IMPORT_VAT: f64 = 1.0 - IMPORT_VAT_RATE; // 0.8197
/// 电子服务费常规段费率（随售价比例扣减，进分母）。
pub const E_SERVICE_RATE: f64 = 0.02;
/// 电子服务费分段边界（人民币）：67 = (15₽/0.02)/11.2，893 = (200₽/0.02)/11.2。
pub const LOW_BAND_MAX_CNY: f64 = 67.0;
pub const HIGH_BAND_MIN_CNY: f64 = 893.0;

/// 建议价所处电子服务费区间。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FeeBand {
    Low,
    Regular,
    High,
}
impl FeeBand {
    pub fn as_str(&self) -> &'static str {
        match self {
            FeeBand::Low => "low",
            FeeBand::Regular => "regular",
            FeeBand::High => "high",
        }
    }
}

/// 建议定价输入（全部人民币口径；S 用当前已算运费，不迭代换档）。
#[derive(Debug, Clone, Copy, Deserialize, Serialize)]
pub struct SuggestPriceInput {
    /// C：采购与国内打包总成本（¥）
    pub cost_cny: f64,
    /// S：OGL 运费（¥，当前系统算出的已知值）
    pub freight_cny: f64,
    /// rc：类目佣金率（小数）
    pub commission_rate: f64,
    /// m：目标净利率（基于售价，小数）
    pub target_margin: f64,
    /// 预留汇损 + 退货损耗合计比例（小数），默认 0
    #[serde(default)]
    pub loss_rate: f64,
    /// 汇率，默认 11.2（保留字段供 what-if，前端不传）
    #[serde(default = "default_rub_per_cny")]
    pub rub_per_cny: f64,
}
fn default_rub_per_cny() -> f64 {
    RUB_PER_CNY
}

/// 定价输入参数。
/// - 固定成本项：直接相加计入成本
/// - 变量费率项：随售价比例扣减（分母项），含 VAT
/// - 目标约束：target_margin 仅作 qualifies 判定阈值，不进分母
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PricingInput {
    // 固定成本项（人民币）
    pub source_price: f64,
    pub domestic_logistics: f64,
    pub intl_logistics: f64,
    pub agent_fee: f64,
    pub other_fee: f64,
    /// 包材/贴单固定费用
    pub packaging_fee: f64,
    /// OGL 电子服务费（卢布/单）：min(200, max(15, 货件价值 × 2%))，按汇率折算为人民币计入固定成本
    pub ogl_electronic_service_fee_rub: f64,
    // 变量费率项（售价扣减项，分母项）
    pub category_commission_rate: f64,
    pub ad_fee_rate: f64,
    pub withdrawal_fee_rate: f64,
    /// 退货/未取件损耗准备金（按售价比例流失）
    pub return_reserve_rate: f64,
    /// 结汇汇损缓冲（按售价比例流失）
    pub fx_buffer_rate: f64,
    /// 支付处理费率（эквайринг / 电子支付服务费）：买家付款时平台扣除，约 2-3%
    pub payment_processing_fee_rate: f64,
    /// 增值税率（俄罗斯 NDS 20% → 售价扣减 0.1667）
    pub vat_rate: f64,
    // 目标约束（仅作判定，不参与计算）
    pub target_margin: f64,
}

/// 变量费率合计：所有随售价比例扣减的费率之和（含 VAT）。
fn variable_rate(i: &PricingInput) -> f64 {
    i.category_commission_rate
        + i.ad_fee_rate
        + i.withdrawal_fee_rate
        + i.return_reserve_rate
        + i.fx_buffer_rate
        + i.payment_processing_fee_rate
        + i.vat_rate
}

/// 固定成本合计（人民币）。
fn fixed_cost(i: &PricingInput) -> f64 {
    i.source_price
        + i.domestic_logistics
        + i.intl_logistics
        + i.agent_fee
        + i.other_fee
        + i.packaging_fee
        + i.ogl_electronic_service_fee_rub
}

/// 计算 OGL 电子服务费（卢布/单）：min(200, max(15, 货件价值 × 2%))
pub fn calc_ogl_electronic_service_fee_rub(package_value_rub: f64) -> f64 {
    (package_value_rub * 0.02).clamp(15.0, 200.0)
}

/// 正向算实际毛利率：给定售价 → 算该售价下的真实毛利率。
/// 这是唯一的利润率计算口径，所有链路（入库/实时/切源/重算/竞品）必须统一用此函数。
pub fn actual_margin_at(price: f64, i: &PricingInput) -> f64 {
    if price <= 0.0 {
        return 0.0;
    }
    let cost = fixed_cost(i);
    let vrate = variable_rate(i);
    let profit = price - cost - price * vrate;
    profit / price
}

/// 盈亏平衡价：实际毛利率 = 0 时的最低售价（人民币）。
/// 低于此价即亏损，决策层可据此拦截或预警。
pub fn breakeven_price(i: &PricingInput) -> f64 {
    let cost = fixed_cost(i);
    let vrate = variable_rate(i);
    let denom = 1.0 - vrate;
    if denom <= 0.0 {
        f64::INFINITY
    } else {
        cost / denom
    }
}

/// 指定目标净利率下的保底售价（人民币）：`FixedCost / (1 - vrate - min_margin)`。
/// 变动成本（佣金/广告/VAT/服务费等）必须留在分母随售价浮动，绝不能当固定成本处理。
pub fn floor_price_at_margin(i: &PricingInput, min_margin: f64) -> f64 {
    let m = if min_margin.is_finite() {
        min_margin.max(0.0)
    } else {
        return f64::INFINITY;
    };
    let denom = 1.0 - variable_rate(i) - m;
    if denom <= 0.0 {
        f64::INFINITY
    } else {
        fixed_cost(i) / denom
    }
}

/// 单件期望退货沉没损失（人民币）：`return_rate * (intl + domestic + beta * source_price)`。
/// 仅计入退货净增沉没头程与货值折损，绝不与平台售价 VAT 重复扣税。
pub fn expected_return_loss_cny(
    return_rate: f64,
    intl_logistics: f64,
    domestic_logistics: f64,
    source_price: f64,
    salvage_loss_beta: f64,
) -> f64 {
    if !return_rate.is_finite() || return_rate <= 0.0 {
        return 0.0;
    }
    let r = return_rate.clamp(0.0, 1.0);
    let beta = if salvage_loss_beta.is_finite() {
        salvage_loss_beta.clamp(0.0, 1.0)
    } else {
        0.0
    };
    let intl = if intl_logistics.is_finite() {
        intl_logistics.max(0.0)
    } else {
        0.0
    };
    let dom = if domestic_logistics.is_finite() {
        domestic_logistics.max(0.0)
    } else {
        0.0
    };
    let src = if source_price.is_finite() {
        source_price.max(0.0)
    } else {
        0.0
    };
    r * (intl + dom + beta * src)
}

/// 定价决策类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DecisionType {
    /// 有市场天花板价，且实际毛利率 ≥ 目标利润率
    MarketCeiling,
    /// 有市场天花板价，但实际毛利率 < 目标利润率（黄色预警，允许保存）
    MarketCeilingBelowTarget,
    /// 无市场天花板价，需人工决策（红色需人工，my_price=0）
    NoCeilingNeedsReview,
    /// 有市场天花板价，但甚至低于盈亏平衡价（红色拦截，不允许保存）
    BelowBreakeven,
}

impl DecisionType {
    pub fn as_str(&self) -> &'static str {
        match self {
            DecisionType::MarketCeiling => "market_ceiling",
            DecisionType::MarketCeilingBelowTarget => "market_ceiling_below_target",
            DecisionType::NoCeilingNeedsReview => "no_ceiling_needs_review",
            DecisionType::BelowBreakeven => "below_breakeven",
        }
    }
}

/// 定价决策结果（唯一入口返回值）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PricingDecision {
    /// 最终售价（人民币）。0 表示待人工填写。
    pub my_price: f64,
    /// 该售价下的真实毛利率（实际毛利率）。
    pub actual_margin: f64,
    /// 是否达标：actual_margin >= target_margin
    pub qualifies: bool,
    /// 明确的决策类型
    pub decision: DecisionType,
    /// 市场天花板价（如有）
    pub ceiling_price: Option<f64>,
    /// 盈亏平衡价
    pub breakeven_price: f64,
    /// 偏离/预警提示（供前端展示、日志留痕）
    pub warnings: Vec<String>,
}

/// 核心定价决策入口：所有链路（入库/实时/切源/跟卖重算/批量）统一调用此函数。
///
/// - ceiling_rmb > 0：有市场基准价 → 售价 = 天花板价，利润率正算
/// - ceiling_rmb <= 0：无市场基准价 → 不自动定价，返回需人工决策信息
pub fn decide_pricing(ceiling_rmb: f64, i: &PricingInput) -> PricingDecision {
    let breakeven = breakeven_price(i);
    let mut warnings = Vec::new();

    if ceiling_rmb > 0.0 {
        // 有市场天花板：售价直接取天花板价（市场优先原则）
        let actual = actual_margin_at(ceiling_rmb, i);
        let qualifies = actual >= i.target_margin - 1e-9;

        if !qualifies {
            warnings.push(format!(
                "天花板价 {:.2} 导致实际毛利率 {:.1}% < 目标 {:.1}%",
                ceiling_rmb,
                actual * 100.0,
                i.target_margin * 100.0
            ));
            if ceiling_rmb < breakeven {
                warnings.push(format!("甚至低于盈亏平衡价 {:.2}", breakeven));
            }
        }

        let decision = if qualifies {
            DecisionType::MarketCeiling
        } else if ceiling_rmb < breakeven {
            DecisionType::BelowBreakeven
        } else {
            DecisionType::MarketCeilingBelowTarget
        };

        PricingDecision {
            my_price: ceiling_rmb,
            actual_margin: actual,
            qualifies,
            decision,
            ceiling_price: Some(ceiling_rmb),
            breakeven_price: breakeven,
            warnings,
        }
    } else {
        // 无市场天花板：拒绝自动定价，交人工决策
        warnings.push("缺失市场基准价（采集价/跟卖价均无），无法自动定价".to_string());
        warnings.push(format!(
            "盈亏平衡价 {:.2}，建议售价 ≥ {:.2}",
            breakeven,
            breakeven * 1.1
        ));
        PricingDecision {
            my_price: 0.0, // 标记需人工填
            actual_margin: 0.0,
            qualifies: false,
            decision: DecisionType::NoCeilingNeedsReview,
            ceiling_price: None,
            breakeven_price: breakeven,
            warnings,
        }
    }
}

/// 市场价天花板（卢布）：采集价与跟卖最低价的算术平均。
/// 只有一个有效时取该有效值；两者都无效返回 0。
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
/// 「竞品实际卖多少钱」是市场属性，与我方核价方式无关。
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

/// 以竞品参照售价反算「竞品利润」（竞品售价 + 我方成本结构下的利润）。
/// 仅作参考指标，标注"假设同成本结构"。
pub fn competitor_profit_at(reference_rmb: f64, i: &PricingInput) -> f64 {
    if reference_rmb <= 0.0 {
        return 0.0;
    }
    profit_at_price(reference_rmb, i)
        .get("profit")
        .and_then(|v| v.as_f64())
        .unwrap_or(0.0)
}

/// 给定售价反向计算利润/利润率（保留兼容：竞品利润、前端预览仍需用）。
/// 返回 JSON 含 profit、profit_margin 及各项费用明细。
pub fn profit_at_price(price: f64, i: &PricingInput) -> serde_json::Value {
    let cost = fixed_cost(i);
    let vrate = variable_rate(i);
    let profit = price - cost - price * vrate;
    let margin = if price != 0.0 { profit / price } else { 0.0 };
    json!({
        "price": round2(price),
        "profit": round2(profit),
        "profit_margin": round4(margin),
        "cost_fixed": round2(cost),
        "variable_rate": round4(vrate),
        "commission_amt": round2(price * i.category_commission_rate),
        "ad_amt": round2(price * i.ad_fee_rate),
        "withdrawal_amt": round2(price * i.withdrawal_fee_rate),
        "payment_processing_amt": round2(price * i.payment_processing_fee_rate),
        "return_reserve_amt": round2(price * i.return_reserve_rate),
        "fx_buffer_amt": round2(price * i.fx_buffer_rate),
        "vat_amt": round2(price * i.vat_rate),
        "ogl_electronic_service_fee": round2(i.ogl_electronic_service_fee_rub),
    })
}

/// 按目标净利率反推建议售价（2027 俄罗斯站点口径，含进口 VAT 18.03%）。
///
/// 三段电子服务费：常规段按售价 2%（进分母 0.7997），低/高价段固定 ¥1.34/¥17.86
/// （进分子、分母 0.8197 不含 2%）。先用常规公式试算，越界则用对应段公式校正一次。
/// S（运费）为已知标量，函数内不做物流计算、不迭代换档（防跳档不动）。
/// 非法参数返回 `{ok:false,error}`，绝不返回 NaN/Inf。
pub fn suggest_price(input: &SuggestPriceInput) -> serde_json::Value {
    let rub = if input.rub_per_cny.is_finite() && input.rub_per_cny > 0.0 {
        input.rub_per_cny
    } else {
        RUB_PER_CNY
    };
    let c = input.cost_cny;
    let s = input.freight_cny;
    let rc = input.commission_rate;
    let m = input.target_margin;
    let loss = input.loss_rate;

    // 参数边界：成本/运费非负、费率有效、分母必须为正。
    if !c.is_finite() || !s.is_finite() || c < 0.0 || s < 0.0 {
        return json!({ "ok": false, "error": "成本或运费非法（需为非负有限数）" });
    }
    if !rc.is_finite()
        || !m.is_finite()
        || !loss.is_finite()
        || rc < 0.0
        || !(0.0..1.0).contains(&m)
        || loss < 0.0
    {
        return json!({ "ok": false, "error": "佣金率/目标净利率/损耗率非法" });
    }
    let denom_reg = RETAINED_AFTER_IMPORT_VAT - E_SERVICE_RATE - rc - m - loss;
    let denom_fixed = RETAINED_AFTER_IMPORT_VAT - rc - m - loss;
    if denom_reg <= 1e-6 || denom_fixed <= 1e-6 {
        return json!({ "ok": false, "error": "分母非正：佣金率+目标净利率+损耗过高，无可行建议价" });
    }

    let fixed = c + s;
    let p_reg = fixed / denom_reg;

    // 一次校正：按常规试算价所处区间选段（低/高段服务费固定值进分子）。
    let (price, band, service_fee_cny, service_fee_mode) = if p_reg < LOW_BAND_MAX_CNY {
        let fee = 15.0 / rub;
        ((fixed + fee) / denom_fixed, FeeBand::Low, fee, "fixed_low")
    } else if p_reg > HIGH_BAND_MIN_CNY {
        let fee = 200.0 / rub;
        (
            (fixed + fee) / denom_fixed,
            FeeBand::High,
            fee,
            "fixed_high",
        )
    } else {
        (
            p_reg,
            FeeBand::Regular,
            price_service_fee(p_reg, rub),
            "percent",
        )
    };

    if !price.is_finite() || price <= 0.0 {
        return json!({ "ok": false, "error": "反推建议价非法" });
    }

    // 自洽校验：用建议价正算实际净利率，应≈m；并核对价格落在所用区间。
    let commission_amt = price * rc;
    let vat_amt = price * IMPORT_VAT_RATE;
    let loss_amt = price * loss;
    let net_profit = price - fixed - commission_amt - vat_amt - service_fee_cny - loss_amt;
    let achieved_margin = net_profit / price;
    let band_consistent = match band {
        FeeBand::Low => price < LOW_BAND_MAX_CNY,
        FeeBand::Regular => (LOW_BAND_MAX_CNY..=HIGH_BAND_MIN_CNY).contains(&price),
        FeeBand::High => price > HIGH_BAND_MIN_CNY,
    };

    json!({
        "ok": true,
        "suggested_price": round2(price),
        "suggested_price_rub": round2(price * rub),
        "band": band.as_str(),
        "service_fee_mode": service_fee_mode,
        "service_fee_cny": round2(service_fee_cny),
        "breakdown": {
            "cost_cny": round2(c),
            "freight_cny": round2(s),
            "commission_amt": round2(commission_amt),
            "vat_import_amt": round2(vat_amt),
            "service_fee_amt": round2(service_fee_cny),
            "loss_amt": round2(loss_amt),
            "net_profit_cny": round2(net_profit),
        },
        "self_check": {
            "achieved_margin": round4(achieved_margin),
            "target_margin": round4(m),
            "margin_delta": round4(achieved_margin - m),
            "within_tolerance": (achieved_margin - m).abs() < 1e-3,
            "band_consistent": band_consistent,
        },
        "notes": ["建议价含进口 VAT 18.03%，仅供参考，不自动覆盖现有「我的定价」"],
    })
}

/// 常规段电子服务费（¥）：复用 RUB 口径 clamp 后折算，天然得到 clamp(P×2%, 15/11.2, 200/11.2)。
fn price_service_fee(price_cny: f64, rub_per_cny: f64) -> f64 {
    calc_ogl_electronic_service_fee_rub(price_cny * rub_per_cny) / rub_per_cny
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
