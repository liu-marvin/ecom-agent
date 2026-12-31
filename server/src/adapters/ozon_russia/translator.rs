//! Ozon 商品与毛子 ERP 面板情报 → 平台无关标准 `MarketSnapshot` 防腐层翻译器。

use std::collections::BTreeMap;

use platform_spi::{
    CompetitionSignal, Currency, DemandSignal, FulfillmentSignal, MarketIntelProvider,
    MarketSnapshot, MetricValue, Money, PlatformId, PricingSignals, RiskSignal,
};
use rust_decimal::Decimal;
use serde_json::Value;

use crate::application::offer_stats::{self, ScopeFilter};
use crate::collectors;

/// 毛子 ERP 市场情报翻译器实现。
pub struct OzonMaoziTranslator;

impl MarketIntelProvider for OzonMaoziTranslator {
    fn provider_id(&self) -> &'static str {
        "maozi_erp"
    }

    fn platform(&self) -> PlatformId {
        PlatformId::Ozon
    }
}

impl OzonMaoziTranslator {
    /// 将 Ozon 采集项（列表 + 毛子面板 + 逐卖家报价分布）翻译为标准 `MarketSnapshot`。
    pub fn translate(it: &collectors::RawOzonItem) -> MarketSnapshot {
        let maozi = it.maozi.as_ref();
        let listing_price = money_rub_or_zero(it.price);
        let monthly_sales = maozi.map(|m| m.monthly_sales).unwrap_or(0).max(0);
        let monthly_sales_revenue = maozi
            .map(|m| m.monthly_sales_rub)
            .filter(|&v| v.is_finite() && v > 0.0)
            .and_then(|v| Money::from_f64_dp(v, Currency::Rub, 2).ok());

        let cb_stats = offer_stats::stats(&it.follow_offers, ScopeFilter::CrossBorder);
        let all_stats = offer_stats::stats(&it.follow_offers, ScopeFilter::All);
        let seller_count = it
            .follow_sellers
            .max(maozi.map(|m| m.seller_count).unwrap_or(0))
            .max(0);

        let cb_ratio = if all_stats.total > 0 {
            dec_from_f64(all_stats.cross_border as f64 / all_stats.total as f64, 4)
        } else {
            None
        };
        let cb_followable = it.delivery_scope == "cross_border_cn"
            || it.has_cn_cross_border_seller
            || all_stats.cross_border > 0;

        let follow_lowest_raw = [
            cb_stats.lowest,
            it.follow_lowest,
            maozi.map(|m| m.follow_lowest_rub).unwrap_or(0.0),
        ]
        .into_iter()
        .find(|&v| v.is_finite() && v > 0.0);

        let discount_depth_pct = if it.old_price > it.price && it.old_price > 0.0 {
            dec_from_f64((it.old_price - it.price) / it.old_price, 4)
        } else {
            None
        };

        let weight_g = resolve_weight_g(it, maozi);
        let (length_mm, width_mm, height_mm) = resolve_dims_mm(it, maozi);
        let fulfillment_mode = maozi
            .map(|m| m.shipping_mode.trim())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| {
                let s = it.shipping_mode.trim();
                if s.is_empty() {
                    "rfbs"
                } else {
                    s
                }
            })
            .to_string();

        let add_to_cart_rate = maozi
            .and_then(|m| {
                if m.card_add_to_cart_rate > 0.0 {
                    Some(m.card_add_to_cart_rate)
                } else if m.search_add_to_cart_rate > 0.0 {
                    Some(m.search_add_to_cart_rate)
                } else {
                    None
                }
            })
            .and_then(|v| dec_from_f64(v, 4));

        let brand = maozi
            .map(|m| m.brand.trim())
            .filter(|s| !s.is_empty())
            .or_else(|| {
                it.pdp
                    .as_ref()
                    .map(|p| p.brand.trim())
                    .filter(|s| !s.is_empty())
            })
            .unwrap_or("无品牌");
        let mut metrics = build_derived_metrics(&DerivedMetricInput {
            title: &it.title,
            weight_g,
            dims_mm: (length_mm, width_mm, height_mm),
            listing_price_rub: it.price,
            monthly_sales,
            monthly_sales_rub: maozi.map(|m| m.monthly_sales_rub).unwrap_or(0.0),
            follow_lowest_rub: follow_lowest_raw,
            cb_stats: &cb_stats,
            all_stats: &all_stats,
        });
        // 品牌指标供声明式门禁 `metric="brand"` 的 in / eq / neq 规则使用。
        metrics.insert("brand".to_string(), MetricValue::Text(brand.to_string()));

        MarketSnapshot {
            platform: PlatformId::Ozon,
            site: "RU".to_string(),
            item_id: it.sku.to_string(),
            intel_provider: "maozi_erp".to_string(),
            title: it.title.clone(),
            category_ref: maozi
                .map(|m| m.category.as_str())
                .filter(|s| !s.is_empty())
                .unwrap_or(it.category_name.as_str())
                .to_string(),
            listing_price,
            demand: DemandSignal {
                monthly_sales,
                monthly_sales_revenue,
                turnover_pct: maozi
                    .map(|m| m.monthly_turnover_pct)
                    .filter(|&v| v.is_finite() && v != 0.0)
                    .and_then(|v| dec_from_f64(v, 4)),
                card_views: maozi.map(|m| m.card_views).filter(|&v| v > 0),
                search_views: maozi.map(|m| m.search_views).filter(|&v| v > 0),
                shelf_days: maozi.and_then(|m| m.shelf_days()),
            },
            pricing_signals: PricingSignals {
                observed_deal_price: None,
                cross_border_p25: (cb_stats.p25 > 0.0).then(|| money_rub_or_zero(cb_stats.p25)),
                follow_lowest: follow_lowest_raw.map(money_rub_or_zero),
                follow_p50: (cb_stats.p50 > 0.0).then(|| money_rub_or_zero(cb_stats.p50)),
                discount_depth_pct,
            },
            competition: CompetitionSignal::FollowSell {
                seller_count,
                cross_border_ratio: cb_ratio,
                cross_border_followable: cb_followable,
            },
            fulfillment: FulfillmentSignal {
                weight_g,
                length_mm,
                width_mm,
                height_mm,
                fulfillment_mode,
                delivery_scope: it.delivery_scope.clone(),
            },
            risk: RiskSignal {
                return_cancel_rate: maozi
                    .map(|m| m.return_cancel_rate)
                    .filter(|&v| v.is_finite() && v > 0.0)
                    .and_then(|v| dec_from_f64(v, 4)),
                ad_spend_ratio: maozi
                    .map(|m| m.ad_spend_ratio)
                    .filter(|&v| v.is_finite() && v > 0.0)
                    .and_then(|v| dec_from_f64(v, 4)),
                promotion_days: maozi.map(|m| m.promotion_days).filter(|&v| v > 0),
                add_to_cart_rate,
                conversion_rate: maozi
                    .map(|m| m.display_conversion_rate)
                    .filter(|&v| v.is_finite() && v > 0.0)
                    .and_then(|v| dec_from_f64(v, 4)),
                rating: (it.rating > 0.0)
                    .then(|| dec_from_f64(it.rating, 2))
                    .flatten(),
                review_count: (it.review_count > 0).then_some(it.review_count),
            },
            metrics,
        }
    }

    /// 汇总包装件数与表观密度体检警告（仅提醒核查，绝不篡改原始重量/尺寸）。
    pub fn data_hygiene_warnings(snapshot: &MarketSnapshot) -> Vec<String> {
        let mut out = Vec::new();
        if let Some(MetricValue::Int(qty)) = snapshot.metrics.get("pack_qty") {
            if *qty > 1 {
                out.push(format!(
                    "标题识别为 {qty} 件装，请核对采购成本与重量是否按同套数匹配"
                ));
            }
        }
        if matches!(
            snapshot.metrics.get("density_anomaly"),
            Some(MetricValue::Bool(true))
        ) {
            let rho = match snapshot.metrics.get("apparent_density") {
                Some(MetricValue::Decimal(d)) => format!("（{d:.3} g/cm³）"),
                _ => String::new(),
            };
            out.push(format!(
                "表观密度异常{rho}，请核对商品重量或包装尺寸单位是否标错"
            ));
        }
        out
    }

    /// 从已入库的 `collected_products` 行构造 `MarketSnapshot`，供实时核价/重算复用同一 `DealPriceResolver`。
    pub fn from_product_row(product: &Value) -> MarketSnapshot {
        let collection_price = product
            .get("collection_price")
            .and_then(|v| v.as_f64())
            .unwrap_or(0.0);
        let monthly_sales = product
            .get("monthly_sales")
            .and_then(|v| v.as_i64())
            .unwrap_or(0)
            .max(0);
        let monthly_sales_rub = product
            .get("monthly_sales_rub")
            .and_then(|v| v.as_f64())
            .filter(|&v| v.is_finite() && v > 0.0)
            .and_then(|v| Money::from_f64_dp(v, Currency::Rub, 2).ok());
        let follow_lowest = product
            .get("follow_lowest_price")
            .and_then(|v| v.as_f64())
            .filter(|&v| v > 0.0);
        let follow_sellers = product
            .get("follow_seller_count")
            .and_then(|v| v.as_i64())
            .unwrap_or(0)
            .max(0);

        let offers = offer_stats::parse_offers(product.get("follow_offers_json"));
        let scope_str = product
            .get("pricing_scope")
            .and_then(|v| v.as_str())
            .unwrap_or("cross_border");
        let cb_stats = offer_stats::stats(&offers, ScopeFilter::CrossBorder);
        let all_stats = offer_stats::stats(&offers, ScopeFilter::All);
        let scoped_stats = offer_stats::stats(&offers, ScopeFilter::parse(scope_str));
        let p25 = if cb_stats.p25 > 0.0 {
            Some(money_rub_or_zero(cb_stats.p25))
        } else if scoped_stats.p25 > 0.0 {
            Some(money_rub_or_zero(scoped_stats.p25))
        } else {
            None
        };

        let delivery_scope = product
            .get("delivery_scope")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let cb_followable = delivery_scope == "cross_border_cn" || cb_stats.cross_border > 0;

        let old_price = product
            .get("old_price")
            .and_then(|v| v.as_f64())
            .unwrap_or(0.0);
        let discount_depth_pct = if old_price > collection_price && old_price > 0.0 {
            dec_from_f64((old_price - collection_price) / old_price, 4)
        } else {
            None
        };
        let dim_mm = |key: &str| -> Option<i64> {
            product
                .get(key)
                .and_then(|v| v.as_f64())
                .filter(|&v| v.is_finite() && v > 0.0)
                .map(|cm| (cm * 10.0).round() as i64)
        };
        let add_to_cart_rate = {
            let card = product
                .get("card_add_to_cart_rate")
                .and_then(|v| v.as_f64())
                .filter(|&v| v.is_finite() && v > 0.0);
            let search = product
                .get("search_add_to_cart_rate")
                .and_then(|v| v.as_f64())
                .filter(|&v| v.is_finite() && v > 0.0);
            card.or(search).and_then(|v| dec_from_f64(v, 4))
        };
        let conversion_rate = product
            .get("display_conversion_rate")
            .and_then(|v| v.as_f64())
            .filter(|&v| v.is_finite() && v > 0.0)
            .and_then(|v| dec_from_f64(v, 4));

        let title = product
            .get("title")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let weight_g = product
            .get("weight_kg")
            .and_then(|v| v.as_f64())
            .filter(|&v| v > 0.0)
            .map(|kg| (kg * 1000.0).round() as i64);
        let length_mm = dim_mm("length_cm");
        let width_mm = dim_mm("width_cm");
        let height_mm = dim_mm("height_cm");
        let monthly_sales_rub_val = product
            .get("monthly_sales_rub")
            .and_then(|v| v.as_f64())
            .filter(|&v| v.is_finite() && v > 0.0)
            .unwrap_or(0.0);
        let mut metrics = build_derived_metrics(&DerivedMetricInput {
            title: &title,
            weight_g,
            dims_mm: (length_mm, width_mm, height_mm),
            listing_price_rub: collection_price,
            monthly_sales,
            monthly_sales_rub: monthly_sales_rub_val,
            follow_lowest_rub: follow_lowest,
            cb_stats: &cb_stats,
            all_stats: &all_stats,
        });
        if let Some(brand) = product
            .get("brand")
            .and_then(|v| v.as_str())
            .filter(|s| !s.trim().is_empty())
        {
            metrics.insert(
                "brand".to_string(),
                MetricValue::Text(brand.trim().to_string()),
            );
        }

        MarketSnapshot {
            platform: PlatformId::Ozon,
            site: "RU".to_string(),
            item_id: product
                .get("sku")
                .and_then(|v| v.as_i64())
                .unwrap_or(0)
                .to_string(),
            intel_provider: "maozi_erp".to_string(),
            title,
            category_ref: product
                .get("category_name")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string(),
            listing_price: money_rub_or_zero(collection_price),
            demand: DemandSignal {
                monthly_sales,
                monthly_sales_revenue: monthly_sales_rub,
                turnover_pct: product
                    .get("monthly_turnover_pct")
                    .and_then(|v| v.as_f64())
                    .filter(|&v| v.is_finite() && v != 0.0)
                    .and_then(|v| dec_from_f64(v, 4)),
                card_views: product.get("card_views").and_then(|v| v.as_i64()),
                search_views: product.get("search_views").and_then(|v| v.as_i64()),
                shelf_days: None,
            },
            pricing_signals: PricingSignals {
                observed_deal_price: None,
                cross_border_p25: p25,
                follow_lowest: follow_lowest.map(money_rub_or_zero),
                follow_p50: (cb_stats.p50 > 0.0).then(|| money_rub_or_zero(cb_stats.p50)),
                discount_depth_pct,
            },
            competition: CompetitionSignal::FollowSell {
                seller_count: follow_sellers,
                cross_border_ratio: None,
                cross_border_followable: cb_followable,
            },
            fulfillment: FulfillmentSignal {
                weight_g,
                length_mm,
                width_mm,
                height_mm,
                fulfillment_mode: product
                    .get("shipping_mode")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.is_empty())
                    .unwrap_or("rfbs")
                    .to_string(),
                delivery_scope,
            },
            risk: RiskSignal {
                return_cancel_rate: product
                    .get("return_cancel_rate")
                    .and_then(|v| v.as_f64())
                    .filter(|&v| v.is_finite() && v > 0.0)
                    .and_then(|v| dec_from_f64(v, 4)),
                ad_spend_ratio: product
                    .get("ad_fee_rate")
                    .and_then(|v| v.as_f64())
                    .filter(|&v| v.is_finite() && v > 0.0)
                    .and_then(|v| dec_from_f64(v, 4)),
                promotion_days: product
                    .get("promotion_days")
                    .and_then(|v| v.as_i64())
                    .filter(|&d| d > 0),
                add_to_cart_rate,
                conversion_rate,
                rating: product
                    .get("rating")
                    .and_then(|v| v.as_f64())
                    .filter(|&v| v > 0.0)
                    .and_then(|v| dec_from_f64(v, 2)),
                review_count: product.get("review_count").and_then(|v| v.as_i64()),
            },
            metrics,
        }
    }
}

fn money_rub_or_zero(v: f64) -> Money {
    if v.is_finite() && v > 0.0 {
        Money::from_f64_dp(v, Currency::Rub, 2).unwrap_or_else(|_| Money::zero(Currency::Rub))
    } else {
        Money::zero(Currency::Rub)
    }
}

fn dec_from_f64(v: f64, dp: u32) -> Option<Decimal> {
    if !v.is_finite() {
        return None;
    }
    Decimal::from_f64_retain(v).map(|d| d.round_dp(dp))
}

fn resolve_weight_g(
    it: &collectors::RawOzonItem,
    maozi: Option<&collectors::MaoziPanelData>,
) -> Option<i64> {
    if it.weight_kg > 0.0 {
        return Some((it.weight_kg * 1000.0).round() as i64);
    }
    maozi.map(|m| m.weight_g.round() as i64).filter(|&g| g > 0)
}

fn resolve_dims_mm(
    it: &collectors::RawOzonItem,
    maozi: Option<&collectors::MaoziPanelData>,
) -> (Option<i64>, Option<i64>, Option<i64>) {
    let pick = |cm: f64, mm: f64| -> Option<i64> {
        if cm > 0.0 {
            Some((cm * 10.0).round() as i64)
        } else if mm > 0.0 {
            Some(mm.round() as i64)
        } else {
            None
        }
    };
    let (ml, mw, mh) = maozi
        .map(|m| (m.length_mm, m.width_mm, m.height_mm))
        .unwrap_or((0.0, 0.0, 0.0));
    (
        pick(it.length_cm, ml),
        pick(it.width_cm, mw),
        pick(it.height_cm, mh),
    )
}

struct DerivedMetricInput<'a> {
    title: &'a str,
    weight_g: Option<i64>,
    dims_mm: (Option<i64>, Option<i64>, Option<i64>),
    listing_price_rub: f64,
    monthly_sales: i64,
    monthly_sales_rub: f64,
    follow_lowest_rub: Option<f64>,
    cb_stats: &'a offer_stats::OfferStats,
    all_stats: &'a offer_stats::OfferStats,
}

fn build_derived_metrics(inp: &DerivedMetricInput<'_>) -> BTreeMap<String, MetricValue> {
    let mut m = BTreeMap::new();
    m.insert("volumetric_divisor".to_string(), MetricValue::Int(12000));
    m.insert(
        "volumetric_exempt_weight_g".to_string(),
        MetricValue::Int(2000),
    );
    m.insert(
        "pack_qty".to_string(),
        MetricValue::Int(extract_pack_qty(inp.title)),
    );
    m.insert(
        "risk_keyword_hit".to_string(),
        MetricValue::Bool(has_risk_keyword(inp.title)),
    );
    if let (Some(wg), (Some(l), Some(w), Some(h))) = (inp.weight_g, inp.dims_mm) {
        if wg > 0 && l > 0 && w > 0 && h > 0 {
            let vol_cm3 = (l as f64 / 10.0) * (w as f64 / 10.0) * (h as f64 / 10.0);
            if vol_cm3 > 0.0 {
                let rho = wg as f64 / vol_cm3;
                if let Some(dec) = dec_from_f64(rho, 4) {
                    m.insert("apparent_density".to_string(), MetricValue::Decimal(dec));
                    m.insert(
                        "density_anomaly".to_string(),
                        MetricValue::Bool(!(0.03..=4.0).contains(&rho)),
                    );
                }
            }
        }
    }
    if inp.all_stats.total > 0 {
        if let Some(local_ratio) =
            dec_from_f64(inp.all_stats.local as f64 / inp.all_stats.total as f64, 4)
        {
            m.insert(
                "local_seller_ratio".to_string(),
                MetricValue::Decimal(local_ratio),
            );
        }
    }
    insert_price_war_metric(&mut m, inp);
    m
}

fn insert_price_war_metric(m: &mut BTreeMap<String, MetricValue>, inp: &DerivedMetricInput<'_>) {
    let Some(low) = inp.follow_lowest_rub.filter(|&v| v.is_finite() && v > 0.0) else {
        return;
    };
    if inp.cb_stats.sample < 3 && inp.monthly_sales < 10 {
        return;
    }
    let ref_rub = if inp.monthly_sales >= 10 && inp.monthly_sales_rub > 0.0 {
        inp.monthly_sales_rub / inp.monthly_sales as f64
    } else if inp.cb_stats.p25 > 0.0 {
        inp.cb_stats.p25
    } else {
        inp.listing_price_rub
    };
    if ref_rub > 0.0 {
        if let Some(ratio) = dec_from_f64(low / ref_rub, 4) {
            m.insert("price_war_ratio".to_string(), MetricValue::Decimal(ratio));
        }
    }
}

/// 纯文本提取多件装数量（俄文 `шт/уп/набор/пар/xN` 与中文 `件装/个装/套/支/只/双/盒`）。
pub fn extract_pack_qty(title: &str) -> i64 {
    let lower = title.to_lowercase();
    let mut best = 1i64;
    let suffix_units = [
        "шт",
        "уп",
        "набор",
        "пар",
        "pcs",
        "pack",
        "件装",
        "个装",
        "件",
        "个",
        "套",
        "支",
        "只",
        "双",
        "盒",
    ];
    let chars: Vec<(usize, char)> = lower.char_indices().collect();
    let mut i = 0;
    while i < chars.len() {
        let ch = chars[i].1;
        if ch.is_ascii_digit() {
            let start = chars[i].0;
            let mut j = i;
            while j < chars.len() && chars[j].1.is_ascii_digit() {
                j += 1;
            }
            let num_end = if j < chars.len() {
                chars[j].0
            } else {
                lower.len()
            };
            if let Ok(n) = lower[start..num_end].parse::<i64>() {
                if (2..=100).contains(&n) {
                    let prev_char = (i > 0).then(|| chars[i - 1].1);
                    let rest = lower[num_end..].trim_start();
                    let has_unit = suffix_units.iter().any(|u| rest.starts_with(u));
                    let has_x_prefix = prev_char.is_some_and(|p| matches!(p, 'x' | 'х' | '*'))
                        && (i < 2 || !chars[i - 2].1.is_alphanumeric());
                    if has_unit || has_x_prefix {
                        best = best.max(n);
                    }
                }
            }
            i = j;
            continue;
        }
        i += 1;
    }
    best
}

fn has_risk_keyword(title: &str) -> bool {
    let lower = title.to_lowercase();
    let kws = [
        "эротич",
        "интимн",
        "вибратор",
        "наркотик",
        "оружие",
        "взрывч",
        "легковоспламен",
        "аэрозол",
        "成人情趣",
        "情趣内衣",
        "易燃易爆",
        "管制刀具",
    ];
    kws.iter().any(|k| lower.contains(k))
}
