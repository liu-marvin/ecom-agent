//! Ozon 俄罗斯费率适配器：复用 `crate::profit` 作为唯一利润公式真相源，提供双口径与零采购保本测算。

use platform_spi::{
    Currency, FeeBreakdown, FeeEvalInput, FeeLineItem, MarginStressTest, Money, PlatformFeeEngine,
    PlatformId, SpiError,
};
use rust_decimal::prelude::ToPrimitive;
use rust_decimal::Decimal;
use selection_core::DealPriceResolution;

use crate::profit;

/// Ozon 俄罗斯跨境 `PlatformFeeEngine` 实现（薄封装 `crate::profit`，禁止另立公式）。
pub struct OzonRussiaFeeEngine;

impl PlatformFeeEngine for OzonRussiaFeeEngine {
    fn platform(&self) -> PlatformId {
        PlatformId::Ozon
    }

    fn evaluate(&self, input: &FeeEvalInput) -> Result<FeeBreakdown, SpiError> {
        if input.platform != PlatformId::Ozon {
            return Err(SpiError::UnsupportedPlatform(
                input.platform.as_str().to_string(),
            ));
        }
        let rate = input.exchange_rate_to_settlement.to_f64().unwrap_or(0.0);
        let local_rub = input
            .selling_price_local
            .map(|m| m.to_f64())
            .filter(|&v| v > 0.0)
            .unwrap_or_else(|| {
                if rate > 0.0 {
                    input.selling_price.to_f64() / rate
                } else {
                    0.0
                }
            });

        let extra_fixed_sum: f64 = input
            .extra_fixed_costs
            .iter()
            .map(|i| i.amount.to_f64())
            .sum();
        let include_ogl = input
            .variable_rates
            .get("ogl_fee_disabled")
            .is_none_or(|d| *d == Decimal::ZERO);
        let ogl_fee_cny = if include_ogl && rate > 0.0 && local_rub > 0.0 {
            profit::calc_ogl_electronic_service_fee_rub(local_rub) * rate
        } else {
            0.0
        };

        let vr = |k: &str| -> f64 {
            input
                .variable_rates
                .get(k)
                .and_then(|d| d.to_f64())
                .unwrap_or(0.0)
        };
        let p_input = profit::PricingInput {
            source_price: input.purchase_cost.to_f64(),
            domestic_logistics: extra_fixed_sum,
            intl_logistics: 0.0,
            agent_fee: 0.0,
            other_fee: 0.0,
            packaging_fee: 0.0,
            ogl_electronic_service_fee_rub: ogl_fee_cny,
            category_commission_rate: vr("commission"),
            ad_fee_rate: vr("ad_fee"),
            withdrawal_fee_rate: vr("withdrawal"),
            return_reserve_rate: vr("return_reserve"),
            fx_buffer_rate: vr("fx_buffer"),
            payment_processing_fee_rate: vr("payment_processing"),
            vat_rate: vr("vat"),
            target_margin: input.target_margin.to_f64().unwrap_or(0.0),
        };

        let selling_cny = input.selling_price.to_f64();
        let decision = profit::decide_pricing(selling_cny, &p_input);
        let vrate_total = p_input.category_commission_rate
            + p_input.ad_fee_rate
            + p_input.withdrawal_fee_rate
            + p_input.return_reserve_rate
            + p_input.fx_buffer_rate
            + p_input.payment_processing_fee_rate
            + p_input.vat_rate;
        let profit_cny = profit::profit_at_price(selling_cny, &p_input)
            .get("profit")
            .and_then(|v| v.as_f64())
            .unwrap_or(0.0);

        let mut fixed_costs = input.extra_fixed_costs.clone();
        if ogl_fee_cny > 0.0 {
            fixed_costs.push(FeeLineItem {
                code: "ogl_electronic_service_fee".to_string(),
                label: "OGL电子服务费".to_string(),
                amount: Money::from_f64_dp(ogl_fee_cny, Currency::Cny, 2)
                    .unwrap_or_else(|_| Money::zero(Currency::Cny)),
            });
        }

        let stress_test =
            build_eval_stress_test(selling_cny, local_rub, rate, include_ogl, &p_input);

        Ok(FeeBreakdown {
            selling_price: input.selling_price,
            fixed_costs,
            variable_rate_total: Decimal::from_f64_retain(vrate_total)
                .unwrap_or(Decimal::ZERO)
                .round_dp(4),
            breakeven_price: Money::from_f64_dp(
                if decision.breakeven_price.is_finite() {
                    decision.breakeven_price
                } else {
                    0.0
                },
                Currency::Cny,
                2,
            )
            .unwrap_or_else(|_| Money::zero(Currency::Cny)),
            expected_profit: Money::from_f64_dp(profit_cny, Currency::Cny, 2)
                .unwrap_or_else(|_| Money::zero(Currency::Cny)),
            expected_margin: Decimal::from_f64_retain(decision.actual_margin)
                .unwrap_or(Decimal::ZERO)
                .round_dp(4),
            qualifies_target: decision.qualifies,
            warnings: decision.warnings,
            stress_test,
        })
    }
}

fn build_eval_stress_test(
    selling_cny: f64,
    local_rub: f64,
    rate: f64,
    include_ogl: bool,
    p_input: &profit::PricingInput,
) -> Option<MarginStressTest> {
    if selling_cny <= 0.0 {
        return None;
    }
    let floor_val = profit::floor_price_at_margin(p_input, 0.05);
    let floor_money = if floor_val.is_finite() && floor_val > 0.0 {
        Money::from_f64_dp(floor_val, Currency::Cny, 2)
            .unwrap_or_else(|_| Money::zero(Currency::Cny))
    } else {
        Money::zero(Currency::Cny)
    };
    let drop_ogl_cny = if include_ogl && rate > 0.0 && local_rub > 0.0 {
        profit::calc_ogl_electronic_service_fee_rub(local_rub * 0.92) * rate
    } else {
        0.0
    };
    let drop_input = profit::PricingInput {
        ogl_electronic_service_fee_rub: drop_ogl_cny,
        ..p_input.clone()
    };
    let drop_margin =
        Decimal::from_f64_retain(profit::actual_margin_at(selling_cny * 0.92, &drop_input))
            .unwrap_or(Decimal::ZERO)
            .round_dp(4);
    Some(MarginStressTest {
        floor_price_5pct: floor_money,
        price_drop_8pct_margin: drop_margin,
        near_shipping_tier_boundary: false,
        next_shipping_tier_margin: None,
    })
}

/// Ozon 单品全量成本与财务参数上下文（全部使用调用方注入配置，无全局单例读盘）。
#[derive(Debug, Clone)]
pub struct OzonCostContext {
    pub source_price: f64,
    pub domestic_logistics: f64,
    pub intl_logistics: f64,
    pub agent_fee: f64,
    pub other_fee: f64,
    pub packaging_fee: f64,
    pub category_commission_rate: f64,
    pub ad_fee_rate: f64,
    pub withdrawal_fee_rate: f64,
    pub payment_processing_fee_rate: f64,
    pub return_reserve_rate: f64,
    pub fx_buffer_rate: f64,
    pub vat_rate: f64,
    pub target_margin: f64,
    pub rate: f64,
    pub include_ogl_electronic_fee: bool,
    pub next_tier_intl_logistics: Option<f64>,
}

impl OzonCostContext {
    fn to_pricing_input(
        &self,
        basis_rub: f64,
        source_price_override: Option<f64>,
    ) -> profit::PricingInput {
        let ogl_fee_cny = if self.include_ogl_electronic_fee && self.rate > 0.0 && basis_rub > 0.0 {
            profit::calc_ogl_electronic_service_fee_rub(basis_rub) * self.rate
        } else {
            0.0
        };
        profit::PricingInput {
            source_price: source_price_override.unwrap_or(self.source_price),
            domestic_logistics: self.domestic_logistics,
            intl_logistics: self.intl_logistics,
            agent_fee: self.agent_fee,
            other_fee: self.other_fee,
            packaging_fee: self.packaging_fee,
            ogl_electronic_service_fee_rub: ogl_fee_cny,
            category_commission_rate: self.category_commission_rate,
            ad_fee_rate: self.ad_fee_rate,
            withdrawal_fee_rate: self.withdrawal_fee_rate,
            return_reserve_rate: self.return_reserve_rate,
            fx_buffer_rate: self.fx_buffer_rate,
            payment_processing_fee_rate: self.payment_processing_fee_rate,
            vat_rate: self.vat_rate,
            target_margin: self.target_margin,
        }
    }
}

/// 双口径测算结果：主口径（`@deal_price`）+ 对照假设口径（`@挂牌/跟卖基准`）。
#[derive(Debug, Clone)]
pub struct DualBasisResult {
    pub deal_basis_rub: f64,
    pub deal_price_cny: f64,
    pub deal_price_source: String,
    pub primary_decision: profit::PricingDecision,
    pub primary_profit_cny: f64,
    pub primary_input: profit::PricingInput,
    pub hypothetical_basis_rub: f64,
    pub hypothetical_price_cny: f64,
    pub hypothetical_profit_cny: f64,
    pub hypothetical_margin: f64,
    pub deal_premium_pct: Option<f64>,
    pub floor_price_5pct_cny: Option<f64>,
    pub price_drop_8pct_margin: Option<f64>,
    pub near_shipping_tier_boundary: bool,
    pub next_shipping_tier_margin: Option<f64>,
}

/// 搜货源前「零采购成本底线」盈亏平衡价（¥），供 `zero_source_breakeven_floor` 插件使用。
pub fn compute_zero_source_breakeven_cny(
    deal_basis_rub: f64,
    cost: &OzonCostContext,
) -> Option<Money> {
    if cost.rate <= 0.0 {
        return None;
    }
    let input = cost.to_pricing_input(deal_basis_rub, Some(0.0));
    let be = profit::breakeven_price(&input);
    if !be.is_finite() || be <= 0.0 {
        return None;
    }
    Money::from_f64_dp(be, Currency::Cny, 2).ok()
}

/// 同步计算 `@deal_price` 主口径与 `@hypothetical_basis_rub` 对照口径（全走 `profit::decide_pricing`）。
pub fn evaluate_dual_basis(
    deal: &DealPriceResolution,
    hypothetical_basis_rub: f64,
    cost: &OzonCostContext,
) -> DualBasisResult {
    let deal_basis_rub = deal.effective_price.map(|m| m.to_f64()).unwrap_or(0.0);
    let deal_price_cny = if cost.rate > 0.0 && deal_basis_rub > 0.0 {
        deal_basis_rub * cost.rate
    } else {
        0.0
    };

    let primary_input = cost.to_pricing_input(deal_basis_rub, None);
    let primary_decision = profit::decide_pricing(deal_price_cny, &primary_input);
    let primary_profit_cny = if deal_price_cny > 0.0 {
        profit::profit_at_price(deal_price_cny, &primary_input)
            .get("profit")
            .and_then(|v| v.as_f64())
            .unwrap_or(0.0)
    } else {
        0.0
    };

    let hyp_price_cny = if cost.rate > 0.0 && hypothetical_basis_rub > 0.0 {
        hypothetical_basis_rub * cost.rate
    } else {
        0.0
    };
    let hyp_input = cost.to_pricing_input(hypothetical_basis_rub, None);
    let hyp_decision = profit::decide_pricing(hyp_price_cny, &hyp_input);
    let hyp_profit_cny = if hyp_price_cny > 0.0 {
        profit::profit_at_price(hyp_price_cny, &hyp_input)
            .get("profit")
            .and_then(|v| v.as_f64())
            .unwrap_or(0.0)
    } else {
        0.0
    };

    let deal_premium_pct = if deal_price_cny > 0.0 && primary_decision.my_price > 0.0 {
        Some(
            ((primary_decision.my_price - deal_price_cny) / deal_price_cny * 10_000.0).round()
                / 10_000.0,
        )
    } else {
        None
    };

    let (
        floor_price_5pct_cny,
        price_drop_8pct_margin,
        near_shipping_tier_boundary,
        next_shipping_tier_margin,
    ) = compute_stress_metrics(deal_basis_rub, deal_price_cny, &primary_input, cost);

    DualBasisResult {
        deal_basis_rub,
        deal_price_cny,
        deal_price_source: deal.source.as_str().to_string(),
        primary_decision,
        primary_profit_cny,
        primary_input,
        hypothetical_basis_rub,
        hypothetical_price_cny: hyp_price_cny,
        hypothetical_profit_cny: hyp_profit_cny,
        hypothetical_margin: hyp_decision.actual_margin,
        deal_premium_pct,
        floor_price_5pct_cny,
        price_drop_8pct_margin,
        near_shipping_tier_boundary,
        next_shipping_tier_margin,
    }
}

fn compute_stress_metrics(
    deal_basis_rub: f64,
    deal_price_cny: f64,
    primary_input: &profit::PricingInput,
    cost: &OzonCostContext,
) -> (Option<f64>, Option<f64>, bool, Option<f64>) {
    let floor = profit::floor_price_at_margin(primary_input, 0.05);
    let floor_opt = (floor.is_finite() && floor > 0.0).then_some(floor);
    if deal_price_cny <= 0.0 {
        return (floor_opt, None, false, None);
    }
    let drop_input = cost.to_pricing_input(deal_basis_rub * 0.92, None);
    let drop_margin = profit::actual_margin_at(deal_price_cny * 0.92, &drop_input);
    let drop_opt = drop_margin.is_finite().then_some(drop_margin);

    let (near_boundary, next_tier_margin) = match cost
        .next_tier_intl_logistics
        .filter(|&v| v.is_finite() && v > cost.intl_logistics + 1e-6)
    {
        Some(next_intl) => {
            let tier_input = profit::PricingInput {
                intl_logistics: next_intl,
                ..primary_input.clone()
            };
            let m = profit::actual_margin_at(deal_price_cny, &tier_input);
            (true, m.is_finite().then_some(m))
        }
        None => (false, None),
    };
    (floor_opt, drop_opt, near_boundary, next_tier_margin)
}
