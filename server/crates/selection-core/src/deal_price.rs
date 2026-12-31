//! P0 真实成交价提取、异常清洗与三级降级链（纯计算、零平台硬编码）。

use platform_spi::{MarketSnapshot, Money};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};

/// 真实成交价最终采纳来源枚举，用于双口径留痕与审计。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DealPriceSource {
    /// 跟卖仅按实际最低报价核算。
    FollowLowest,
    /// 正常采纳真实成交价（月销售额 ÷ 月销量，或面板直接观测成交价）。
    DealPrice,
    /// 原始成交价高于挂牌价 1.5 倍（疑似多规格串价）被拒采，已按降级链回退。
    FallbackAnomalyHigh,
    /// 原始成交价低于挂牌价 0.15 倍（疑似量纲/配件异常）被拒采，已按降级链回退。
    FallbackAnomalyLow,
    /// 缺成交价数据，降级采纳跨境卖家 P25 分位价。
    FallbackCrossBorderP25,
    /// 缺成交价与跨境 P25，兜底采纳挂牌价。
    FallbackListingPrice,
    /// 三级降级链均无有效价格。
    Unavailable,
}

impl DealPriceSource {
    /// 返回用于数据库持久化与接口返回的稳定标识字符串。
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::FollowLowest => "follow_lowest",
            Self::DealPrice => "deal_price",
            Self::FallbackAnomalyHigh => "fallback_anomaly_high",
            Self::FallbackAnomalyLow => "fallback_anomaly_low",
            Self::FallbackCrossBorderP25 => "fallback_cross_border_p25",
            Self::FallbackListingPrice => "fallback_listing_price",
            Self::Unavailable => "unavailable",
        }
    }
}

/// 原始成交价异常清洗分类。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DealPriceAnomaly {
    /// 超过挂牌价 1.5 倍。
    AboveCeiling,
    /// 低于挂牌价 0.15 倍。
    BelowFloor,
}

/// 真实成交价解析结果。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DealPriceResolution {
    pub effective_price: Option<Money>,
    pub raw_deal_price: Option<Money>,
    pub source: DealPriceSource,
    pub anomaly: Option<DealPriceAnomaly>,
    pub note: String,
}

const DEFAULT_BASIS_CHAIN: [&str; 3] = ["deal_price", "cross_border_p25", "listing_price"];

/// 提取原始成交价：优先使用 `monthly_sales_revenue / monthly_sales`，缺失时回退 `observed_deal_price`。
fn extract_raw_deal_price(snapshot: &MarketSnapshot) -> Option<Money> {
    if snapshot.demand.monthly_sales >= 1 {
        if let Some(rev) = snapshot.demand.monthly_sales_revenue {
            if rev.amount > Decimal::ZERO {
                if let Ok(avg) = rev.checked_div_int(snapshot.demand.monthly_sales, 2) {
                    if avg.amount > Decimal::ZERO {
                        return Some(avg);
                    }
                }
            }
        }
    }
    snapshot
        .pricing_signals
        .observed_deal_price
        .filter(|m| m.amount > Decimal::ZERO)
}

/// 按挂牌价上下界清洗原始成交价（防止多规格高价品或低价配件串价污染）。
fn sanitize_raw_deal(
    raw_deal: Option<Money>,
    listing: Money,
) -> (Option<Money>, Option<DealPriceAnomaly>, String) {
    let Some(raw) = raw_deal else {
        return (None, None, String::new());
    };
    if listing.amount <= Decimal::ZERO || raw.currency != listing.currency {
        return (Some(raw), None, String::new());
    }
    let ceiling = listing.amount * Decimal::new(15, 1); // 1.5x
    if raw.amount > ceiling {
        let note = format!(
            "原始成交价 {} 超过挂牌价 {} 的 1.5 倍，疑似多规格串价，已拒采",
            raw.amount, listing.amount
        );
        return (None, Some(DealPriceAnomaly::AboveCeiling), note);
    }
    let floor = listing.amount * Decimal::new(15, 2); // 0.15x
    if raw.amount < floor {
        let note = format!(
            "原始成交价 {} 低于挂牌价 {} 的 0.15 倍，疑似异常口径，已拒采",
            raw.amount, listing.amount
        );
        return (None, Some(DealPriceAnomaly::BelowFloor), note);
    }
    (Some(raw), None, String::new())
}

fn fallback_source(anomaly: Option<DealPriceAnomaly>, normal: DealPriceSource) -> DealPriceSource {
    match anomaly {
        Some(DealPriceAnomaly::AboveCeiling) => DealPriceSource::FallbackAnomalyHigh,
        Some(DealPriceAnomaly::BelowFloor) => DealPriceSource::FallbackAnomalyLow,
        None => normal,
    }
}

fn append_note(base: &str, suffix: &str) -> String {
    if base.is_empty() {
        suffix.to_string()
    } else {
        format!("{base}；{suffix}")
    }
}

/// 依据策略配置的 `pricing_basis_chain` 执行真实成交价提取、异常清洗与三级降级。
#[must_use]
pub fn resolve_deal_price(
    snapshot: &MarketSnapshot,
    basis_chain: &[String],
) -> DealPriceResolution {
    let raw_deal = extract_raw_deal_price(snapshot);
    let (valid_deal, anomaly, anomaly_note) = sanitize_raw_deal(raw_deal, snapshot.listing_price);

    let default_chain: Vec<String> = DEFAULT_BASIS_CHAIN
        .iter()
        .map(|s| (*s).to_string())
        .collect();
    let chain = if basis_chain.is_empty() {
        default_chain.as_slice()
    } else {
        basis_chain
    };

    for step in chain {
        match step.as_str() {
            "deal_price" => {
                if let Some(price) = valid_deal {
                    return DealPriceResolution {
                        effective_price: Some(price),
                        raw_deal_price: raw_deal,
                        source: DealPriceSource::DealPrice,
                        anomaly,
                        note: "已采纳真实成交均价（月销额 ÷ 月销量）".to_string(),
                    };
                }
            }
            "cross_border_p25" => {
                if let Some(p25) = snapshot
                    .pricing_signals
                    .cross_border_p25
                    .filter(|m| m.amount > Decimal::ZERO)
                {
                    return DealPriceResolution {
                        effective_price: Some(p25),
                        raw_deal_price: raw_deal,
                        source: fallback_source(anomaly, DealPriceSource::FallbackCrossBorderP25),
                        anomaly,
                        note: append_note(&anomaly_note, "已降级至跨境卖家 P25 分位价"),
                    };
                }
            }
            "listing_price" => {
                if snapshot.listing_price.amount > Decimal::ZERO {
                    return DealPriceResolution {
                        effective_price: Some(snapshot.listing_price),
                        raw_deal_price: raw_deal,
                        source: fallback_source(anomaly, DealPriceSource::FallbackListingPrice),
                        anomaly,
                        note: append_note(&anomaly_note, "已降级至页面挂牌价"),
                    };
                }
            }
            _ => {}
        }
    }

    DealPriceResolution {
        effective_price: None,
        raw_deal_price: raw_deal,
        source: DealPriceSource::Unavailable,
        anomaly,
        note: append_note(&anomaly_note, "真实成交价、跨境 P25 与挂牌价均不可用"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use platform_spi::{
        CompetitionSignal, Currency, DemandSignal, FulfillmentSignal, PlatformId, PricingSignals,
        RiskSignal,
    };
    use std::collections::BTreeMap;

    fn base_snapshot(
        listing_rub: i64,
        sales: i64,
        rev_rub: i64,
        p25_rub: Option<i64>,
    ) -> MarketSnapshot {
        MarketSnapshot {
            platform: PlatformId::Ozon,
            site: "RU".to_string(),
            item_id: "144".to_string(),
            intel_provider: "test".to_string(),
            title: "测试商品".to_string(),
            category_ref: "拼图".to_string(),
            listing_price: Money::new(Decimal::from(listing_rub), Currency::Rub),
            demand: DemandSignal {
                monthly_sales: sales,
                monthly_sales_revenue: (rev_rub > 0)
                    .then(|| Money::new(Decimal::from(rev_rub), Currency::Rub)),
                turnover_pct: None,
                card_views: None,
                search_views: None,
                shelf_days: None,
            },
            pricing_signals: PricingSignals {
                observed_deal_price: None,
                cross_border_p25: p25_rub.map(|v| Money::new(Decimal::from(v), Currency::Rub)),
                follow_lowest: None,
                follow_p50: None,
                discount_depth_pct: None,
            },
            competition: CompetitionSignal::Direct,
            fulfillment: FulfillmentSignal {
                weight_g: None,
                length_mm: None,
                width_mm: None,
                height_mm: None,
                fulfillment_mode: "rfbs".to_string(),
                delivery_scope: "cross_border_cn".to_string(),
            },
            risk: RiskSignal {
                return_cancel_rate: None,
                ad_spend_ratio: None,
                promotion_days: None,
                add_to_cart_rate: None,
                conversion_rate: None,
                rating: None,
                review_count: None,
            },
            metrics: BTreeMap::new(),
        }
    }

    #[test]
    fn test_normal_deal_price_extraction() {
        let snap = base_snapshot(11391, 672, 3_570_000, Some(6000));
        let res = resolve_deal_price(&snap, &[]);
        assert_eq!(res.source, DealPriceSource::DealPrice);
        assert_eq!(res.anomaly, None);
        assert_eq!(
            res.effective_price,
            Some(Money::new(Decimal::new(531250, 2), Currency::Rub))
        );
    }

    #[test]
    fn test_anomaly_high_falls_back_to_cross_border_p25() {
        // 成交均价 20000 > 挂牌价 1000 * 1.5
        let snap = base_snapshot(1000, 10, 200_000, Some(900));
        let res = resolve_deal_price(&snap, &[]);
        assert_eq!(res.source, DealPriceSource::FallbackAnomalyHigh);
        assert_eq!(res.anomaly, Some(DealPriceAnomaly::AboveCeiling));
        assert_eq!(
            res.effective_price,
            Some(Money::new(Decimal::from(900), Currency::Rub))
        );
    }

    #[test]
    fn test_anomaly_low_falls_back_to_listing_price_when_no_p25() {
        // 成交均价 100 < 挂牌价 1000 * 0.15
        let snap = base_snapshot(1000, 100, 10_000, None);
        let res = resolve_deal_price(&snap, &[]);
        assert_eq!(res.source, DealPriceSource::FallbackAnomalyLow);
        assert_eq!(res.anomaly, Some(DealPriceAnomaly::BelowFloor));
        assert_eq!(
            res.effective_price,
            Some(Money::new(Decimal::from(1000), Currency::Rub))
        );
    }

    #[test]
    fn test_missing_sales_falls_back_through_chain_and_unavailable() {
        let snap_p25 = base_snapshot(1000, 0, 0, Some(850));
        let r1 = resolve_deal_price(&snap_p25, &[]);
        assert_eq!(r1.source, DealPriceSource::FallbackCrossBorderP25);
        assert_eq!(
            r1.effective_price,
            Some(Money::new(Decimal::from(850), Currency::Rub))
        );

        let snap_listing = base_snapshot(1000, 0, 0, None);
        let r2 = resolve_deal_price(&snap_listing, &[]);
        assert_eq!(r2.source, DealPriceSource::FallbackListingPrice);
        assert_eq!(
            r2.effective_price,
            Some(Money::new(Decimal::from(1000), Currency::Rub))
        );

        let snap_none = base_snapshot(0, 0, 0, None);
        let r3 = resolve_deal_price(&snap_none, &[]);
        assert_eq!(r3.source, DealPriceSource::Unavailable);
        assert_eq!(r3.effective_price, None);
    }
}
