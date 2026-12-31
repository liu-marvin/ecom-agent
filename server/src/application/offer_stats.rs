//! 跟卖报价分布：解析、按配送分类过滤、分位数统计与核价基准解析（纯计算，无 IO）。
//!
//! 背景（2026-11-08）：旧核价天花板是「(采集价 + 跟卖最低价) / 2」，只用到一个跟卖价，
//! 而 Ozon「其他卖家的优惠」弹层能一次给出全部报价（实测 SKU 3740778074 共 291 条）。
//! 直接用全体均值会被离群高价污染（实测 ✈ 跨境 n=282：min 502₽ / P25 601.5₽ /
//! P50 779.5₽ / mean 1633₽ / max 37894₽）。用户选定改用 **P25**，并且只与自己同类
//! 时效的卖家比较（用户做「中国跨境直邮」= 飞机图标 `iconOrderPlane`；本地仓 =
//! 汽车图标 `iconOrderCar`）。
//!
//! 因此提供四个统计口径（最低 / P25 / P50 / 均值）× 三个配送分类（跨境 / 本地 / 全部），
//! 由「调整定价」弹窗选择，落库到 `collected_products.price_basis` 与 `pricing_scope`。
//!
//! 兼容性：没有采到报价分布的商品，`resolve_basis_rub` 自动回退旧的
//! `profit::market_ceiling_rub(采集价, 跟卖最低价)`，不会因新字段缺失而把核价变成 0。

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// 配送/发货时效分类。注意「未知」不能擅自并进「跨境」，否则本地仓报价可能污染 P25。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeliveryScope {
    /// 中国跨境直邮 / Ozon 上的境外发货（✈ `iconOrderPlane`）
    CrossBorder,
    /// 俄罗斯本地仓 / 次日达（`iconOrderCar`）
    Local,
    /// 弹层未给出发货图标，无法判别
    #[default]
    Unknown,
}

impl DeliveryScope {
    pub fn parse(s: &str) -> Self {
        match s.trim().to_lowercase().as_str() {
            "cross_border" | "cross" | "plane" | "air" | "跨境" | "cb" => Self::CrossBorder,
            "local" | "car" | "ru" | "本地" => Self::Local,
            _ => Self::Unknown,
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::CrossBorder => "cross_border",
            Self::Local => "local",
            Self::Unknown => "unknown",
        }
    }
}

/// 一条跟卖报价。价格统一为**卢布**（入库前由调用方按 `price_to_rub` 折算）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FollowOffer {
    pub price: f64,
    #[serde(default)]
    pub scope: DeliveryScope,
    #[serde(default)]
    pub seller: String,
    #[serde(default)]
    pub delivery: String,
}

impl FollowOffer {
    pub fn new(price: f64, scope: DeliveryScope) -> Self {
        Self {
            price,
            scope,
            seller: String::new(),
            delivery: String::new(),
        }
    }
}

/// 定价统计口径。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PricingStat {
    Lowest,
    P25,
    P50,
    Mean,
}

impl PricingStat {
    /// 未识别 / 空值一律回落到 P25（用户 2026-11-08 确认的默认口径）。
    pub fn parse(s: &str) -> Self {
        match s.trim().to_lowercase().as_str() {
            "lowest" | "min" => Self::Lowest,
            "p50" | "median" | "p_50" => Self::P50,
            "mean" | "avg" | "average" => Self::Mean,
            _ => Self::P25,
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Lowest => "lowest",
            Self::P25 => "p25",
            Self::P50 => "p50",
            Self::Mean => "mean",
        }
    }
}

/// 配送分类过滤口径。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScopeFilter {
    CrossBorder,
    Local,
    All,
}

impl ScopeFilter {
    pub fn parse(s: &str) -> Self {
        match s.trim().to_lowercase().as_str() {
            "local" | "本地" => Self::Local,
            "all" | "全部" => Self::All,
            // 空值（旧库该列为 NULL）与未识别值一律按「中国跨境直邮」，
            // 与用户当前业务一致，不能默默放宽到全部报价。
            _ => Self::CrossBorder,
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::CrossBorder => "cross_border",
            Self::Local => "local",
            Self::All => "all",
        }
    }

    fn matches(&self, offer_scope: DeliveryScope) -> bool {
        match self {
            Self::All => true,
            Self::CrossBorder => offer_scope == DeliveryScope::CrossBorder,
            Self::Local => offer_scope == DeliveryScope::Local,
        }
    }
}

/// 统计结果（同时带上各分类样本数，供前端展示「这个分位数是怎么来的」）。
#[derive(Debug, Clone, Default, Serialize)]
pub struct OfferStats {
    /// 库中保存的全部报价条数
    pub total: usize,
    /// 实际参与统计的报价条数（过滤后）
    pub sample: usize,
    pub cross_border: usize,
    pub local: usize,
    pub unknown: usize,
    pub lowest: f64,
    pub p25: f64,
    pub p50: f64,
    pub mean: f64,
    pub max: f64,
    /// 实际生效的过滤口径（可能因「该分类无报价」而回退为 all）
    pub scope: String,
    /// 是否回退到旧的平均天花板口径
    pub fallback: bool,
    /// 回退/降级原因（展示给用户的口径说明）
    pub reason: String,
}

impl OfferStats {
    pub fn pick(&self, stat: PricingStat) -> f64 {
        match stat {
            PricingStat::Lowest => self.lowest,
            PricingStat::P25 => self.p25,
            PricingStat::P50 => self.p50,
            PricingStat::Mean => self.mean,
        }
    }

    pub fn to_value(&self) -> Value {
        serde_json::to_value(self).unwrap_or_else(|_| Value::Null)
    }
}

/// 解析落库的 `follow_offers_json`。
///
/// 兼容三种形态：JSON 数组、JSON 字符串（SQLite TEXT 双重转义）、空值。
/// 单条报价既接受标准 `{price,scope,seller,delivery}`，也接受探针早期可能写出的
/// `{p,s}` 紧凑形态与裸数字（按「未知时效」处理）。非法价格一律丢弃。
pub fn parse_offers(raw: Option<&Value>) -> Vec<FollowOffer> {
    let Some(raw) = raw else {
        return Vec::new();
    };
    let value: Value = match raw {
        Value::String(s) => {
            let t = s.trim();
            if t.is_empty() || t == "[]" {
                return Vec::new();
            }
            match serde_json::from_str::<Value>(t) {
                Ok(v) => v,
                Err(_) => return Vec::new(),
            }
        }
        other => other.clone(),
    };
    let Some(arr) = value.as_array() else {
        return Vec::new();
    };
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        if let Some(p) = item.as_f64() {
            if p.is_finite() && p > 0.0 {
                out.push(FollowOffer::new(p, DeliveryScope::Unknown));
            }
            continue;
        }
        let Some(o) = item.as_object() else { continue };
        let price = o
            .get("price")
            .or_else(|| o.get("p"))
            .or_else(|| o.get("price_rub"))
            .and_then(|v| match v {
                Value::Number(n) => n.as_f64(),
                Value::String(s) => parse_money(s),
                _ => None,
            });
        let Some(price) = price.filter(|p| p.is_finite() && *p > 0.0) else {
            continue;
        };
        let scope = o
            .get("scope")
            .or_else(|| o.get("s"))
            .and_then(|v| v.as_str())
            .map(DeliveryScope::parse)
            .unwrap_or_default();
        out.push(FollowOffer {
            price,
            scope,
            seller: o
                .get("seller")
                .or_else(|| o.get("n"))
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .chars()
                .take(80)
                .collect(),
            delivery: o
                .get("delivery")
                .or_else(|| o.get("d"))
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .chars()
                .take(60)
                .collect(),
        });
    }
    out
}

/// 从 "601,5 ₽" / "1 242 ₽" / 601.5 之类的文本取数值。
pub fn parse_money(s: &str) -> Option<f64> {
    let s = s.replace('\u{00a0}', " ");
    let start = s.find(|c: char| c.is_ascii_digit())?;
    let tail: String = s[start..]
        .chars()
        .take_while(|c| c.is_ascii_digit() || c.is_whitespace() || *c == ',' || *c == '.')
        .collect();
    let mut raw: String = tail.chars().filter(|c| !c.is_whitespace()).collect();
    if raw.is_empty() {
        return None;
    }
    let comma_decimal = raw
        .rsplit(',')
        .next()
        .map(|last| !last.is_empty() && last.len() <= 2 && last.chars().all(|c| c.is_ascii_digit()))
        .unwrap_or(false)
        && raw.contains(',');
    if comma_decimal {
        let idx = raw.rfind(',')?;
        raw.replace_range(idx..=idx, ".");
        raw = raw.replace(',', "");
    } else {
        raw = raw.replace(',', "");
    }
    let n: f64 = raw.parse().ok()?;
    if n.is_finite() && n > 0.0 {
        Some(n)
    } else {
        None
    }
}

/// 线性插值分位数（R-7 / Excel PERCENTILE.INC，与常见统计口径一致）。
pub fn percentile(sorted: &[f64], q: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    if sorted.len() == 1 {
        return sorted[0];
    }
    let q = q.clamp(0.0, 1.0);
    let pos = (sorted.len() - 1) as f64 * q;
    let lo = pos.floor() as usize;
    let hi = pos.ceil() as usize;
    let frac = pos - lo as f64;
    sorted[lo] * (1.0 - frac) + sorted[hi] * frac
}

/// 按配送分类过滤后计算全部四个统计量。
///
/// 若所选分类没有任何报价（例如某商品只有跨境卖家、用户却选了「本地」），
/// 自动放宽到「全部报价」并在 `reason` 中说明，避免基准价静默变 0。
pub fn stats(offers: &[FollowOffer], filter: ScopeFilter) -> OfferStats {
    let mut out = OfferStats {
        total: offers.len(),
        scope: filter.as_str().to_string(),
        ..Default::default()
    };
    for o in offers {
        match o.scope {
            DeliveryScope::CrossBorder => out.cross_border += 1,
            DeliveryScope::Local => out.local += 1,
            DeliveryScope::Unknown => out.unknown += 1,
        }
    }
    let mut prices: Vec<f64> = offers
        .iter()
        .filter(|o| filter.matches(o.scope))
        .map(|o| o.price)
        .filter(|p| p.is_finite() && *p > 0.0)
        .collect();
    if prices.is_empty() && filter != ScopeFilter::All {
        out.scope = ScopeFilter::All.as_str().to_string();
        out.reason = "所选配送分类下没有报价，已放宽为全部报价".to_string();
        prices = offers
            .iter()
            .map(|o| o.price)
            .filter(|p| p.is_finite() && *p > 0.0)
            .collect();
    }
    if prices.is_empty() {
        out.fallback = true;
        out.reason = if out.reason.is_empty() {
            "未采集到跟卖报价分布，已回退旧口径".to_string()
        } else {
            format!("{}；全部报价也为空", out.reason)
        };
        return out;
    }
    prices.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    out.sample = prices.len();
    out.lowest = prices[0];
    out.max = prices[prices.len() - 1];
    out.p25 = percentile(&prices, 0.25);
    out.p50 = percentile(&prices, 0.50);
    out.mean = prices.iter().sum::<f64>() / prices.len() as f64;
    out
}

/// 解析核价基准售价（卢布）：优先用报价分布，采不到则回退旧平均天花板。
pub fn resolve_basis_rub(
    offers: &[FollowOffer],
    collection_price_rub: f64,
    follow_lowest_rub: f64,
    stat: PricingStat,
    filter: ScopeFilter,
) -> (f64, OfferStats) {
    let st = stats(offers, filter);
    if st.sample > 0 {
        (st.pick(stat), st)
    } else {
        let mut st = st;
        st.fallback = true;
        st.reason = if st.reason.is_empty() {
            "未采集到跟卖报价分布，已回退「(采集价 + 跟卖最低价)/2」".to_string()
        } else {
            format!("{}；已回退「(采集价 + 跟卖最低价)/2」", st.reason)
        };
        (
            crate::profit::market_ceiling_rub(collection_price_rub, follow_lowest_rub),
            st,
        )
    }
}

/// 忽略空值和非法报价，在面板与逐卖家报价中取实际最低价。
pub fn lowest_quote(offers: &[FollowOffer], aggregate: f64) -> Option<f64> {
    offers
        .iter()
        .map(|o| o.price)
        .chain([aggregate])
        .filter(|p| p.is_finite() && *p > 0.0)
        .min_by(f64::total_cmp)
}

/// 原始跟卖报价独立保留；没有真实报价时不能用主商品价冒充。
pub fn competitive_quote(offers: &[FollowOffer], aggregate: f64, listing: f64) -> Option<f64> {
    let low = lowest_quote(offers, aggregate)?;
    (listing.is_finite() && listing > 0.0).then_some(low.min(listing))
}

pub fn product_quote(product: &Value) -> Option<f64> {
    competitive_quote(
        &parse_offers(product.get("follow_offers_json")),
        product["follow_lowest_price"].as_f64().unwrap_or_default(),
        product["collection_price"].as_f64().unwrap_or_default(),
    )
}

#[test]
fn competitive_price_requires_quote_and_caps_at_listing() {
    assert_eq!(competitive_quote(&[], 6430., 4094.), Some(4094.));
    assert_eq!(competitive_quote(&[], 2060., 3000.), Some(2060.));
    assert_eq!(competitive_quote(&[], 0., 3800.), None);
    assert_eq!(competitive_quote(&[], 3800., 0.), None);
}


/// 按「核价方式」解析基准售价（卢布）。入库 / 实时核价 / 货源重算必须共用此函数，
/// 否则同一个 `price_basis` 会在三条链路得到三个不同价格。
///
/// - 采集价取主售价；跟卖要求两种价格均有效后取低；
/// - 其余（p25 / p50 / mean / lowest 或空值）：走报价分布统计，无分布时回退平均天花板。
pub fn resolve_basis_for(
    basis: &str,
    offers: &[FollowOffer],
    collection_price_rub: f64,
    follow_lowest_rub: f64,
    filter: ScopeFilter,
) -> (f64, OfferStats) {
    let stat = PricingStat::parse(basis);
    match basis.trim().to_lowercase().as_str() {
        "collection_price" => (collection_price_rub, stats(offers, filter)),
        "follow_lowest" => (
            competitive_quote(offers, follow_lowest_rub, collection_price_rub).unwrap_or_default(),
            stats(offers, filter),
        ),
        _ => resolve_basis_rub(
            offers,
            collection_price_rub,
            follow_lowest_rub,
            stat,
            filter,
        ),
    }
}

#[cfg(test)]
#[path = "tests_offer_stats.rs"]
mod tests_offer_stats;
