//! 跟卖报价分布采集与落库（P25 核价的数据来源）。
//!
//! 两条通道，覆盖「列表页毛子 ERP 拿不到就去详情页拿」：
//! 1. **composer API 直通**：素材增强 API-only 路径不开浏览器，用 Rust 直接请求
//!    `/modal/otherOffersFromSellers?...` 的 composer widgetStates；
//! 2. **详情页弹层探针**：Rust 侧被 antibot 拦截时，DOM 回退路径在已打开的商品页里
//!    用页面自己的 fetch（带登录态、同源、有反爬 cookie）拉同一端点，零导航。
//!
//! 两者都归一化为 `FollowOffer { price(RUB), scope, seller, delivery }` 数组，
//! 由 `save_product_offers` 写入 `collected_products.follow_offers_json`。

use serde_json::{json, Value};

use crate::application::offer_stats::{parse_offers, DeliveryScope, FollowOffer};
use crate::persistence::blocking;

use super::EnrichmentOrchestrator;

impl EnrichmentOrchestrator {
    /// 构造「其他卖家的优惠」弹层的 composer-api URL。
    /// `sort=price` 让服务端按价格升序返回，实测一次给全（291 条）不需要翻页。
    pub(crate) fn build_seller_offers_api_url(sku: i64) -> String {
        let inner = format!(
            "/modal/otherOffersFromSellers?product_id={}&sort=price",
            sku
        );
        let encoded: String = url::form_urlencoded::byte_serialize(inner.as_bytes()).collect();
        format!(
            "https://www.ozon.ru/api/composer-api.bx/page/json/v2?url={}",
            encoded
        )
    }

    /// composer API 直通：拉取并解析跟卖报价列表。失败返回 None（调用方走 DOM 兜底）。
    /// 返回 `(报价(原始币种), 币种)`。
    pub(crate) async fn try_api_seller_offers(
        sku: i64,
        referer: &str,
        cookie: &str,
    ) -> Option<(Vec<FollowOffer>, String)> {
        if sku <= 0 || cookie.trim().is_empty() {
            return None;
        }
        let api_url = Self::build_seller_offers_api_url(sku);
        match Self::fetch_composer_json(&api_url, cookie, referer).await {
            Ok(json) => {
                let (offers, currency) = Self::extract_seller_offers(&json);
                if offers.is_empty() {
                    log::warn!(
                        "[Enrichment] seller offers API sku={} 未解析到报价（widget 结构变更？）",
                        sku
                    );
                    None
                } else {
                    log::info!(
                        "[Enrichment] seller offers API sku={} 采到 {} 条报价, currency={}",
                        sku,
                        offers.len(),
                        if currency.is_empty() {
                            "RUB?"
                        } else {
                            &currency
                        }
                    );
                    Some((offers, currency))
                }
            }
            Err(e) => {
                log::warn!(
                    "[Enrichment] seller offers API sku={} 失败（交给详情页探针兜底）: {}",
                    sku,
                    e
                );
                None
            }
        }
    }

    /// 从商品读取 SKU（弹层端点要 product_id=SKU，不是 collected_products.id）。
    pub(crate) async fn product_sku(product_id: i64) -> i64 {
        let row = blocking::get_one_vals(
            "SELECT sku FROM collected_products WHERE id=?".to_string(),
            vec![json!(product_id)],
        )
        .await
        .ok()
        .flatten();
        row.and_then(|r| r.get("sku").and_then(|x| x.as_i64()))
            .unwrap_or(0)
    }

    /// 阶段 ②b：API 通道采跟卖报价分布并落库（best-effort，绝不阻断主流程）。
    pub(crate) async fn fetch_api_seller_offers(
        job_id: i64,
        product_id: i64,
        referer: &str,
        cookie: &str,
    ) -> usize {
        let sku = Self::product_sku(product_id).await;
        if sku <= 0 {
            log::warn!(
                "[Enrichment] job_id {} 商品 {} 无 SKU，跳过跟卖报价采集",
                job_id,
                product_id
            );
            return 0;
        }
        match Self::try_api_seller_offers(sku, referer, cookie).await {
            Some((offers, currency)) => {
                let n = save_product_offers(product_id, offers, &currency).await;
                if n > 0 {
                    log::info!(
                        "[Enrichment] job_id {} 商品 {} 落库 {} 条跟卖报价",
                        job_id,
                        product_id,
                        n
                    );
                }
                n
            }
            None => 0,
        }
    }
}

/// 把报价数组折算成卢布并落库。
///
/// - 币种为空按 RUB；非 RUB 用 `price_to_rub` 折算（与主采集同口径）。
/// - 空数组**不写**，避免一次失败把已有分布清空。
/// - 顺带在「跟卖最低价/人数」仍为 0 时用本次分布补全（保值语义，不覆盖已有真实值）。
/// 返回落库条数。
pub(crate) async fn save_product_offers(
    product_id: i64,
    offers: Vec<FollowOffer>,
    currency: &str,
) -> usize {
    if product_id <= 0 || offers.is_empty() {
        return 0;
    }
    let cur = currency.trim().to_uppercase();
    let normalized: Vec<FollowOffer> = offers
        .into_iter()
        .map(|mut o| {
            o.price = crate::electron_collector::price_to_rub(o.price, &cur);
            o
        })
        .filter(|o| o.price.is_finite() && o.price > 0.0)
        .collect();
    if normalized.is_empty() {
        return 0;
    }
    let count = normalized.len();
    let min_price = normalized
        .iter()
        .map(|o| o.price)
        .fold(f64::INFINITY, f64::min);
    let offers_json = serde_json::to_string(&normalized).unwrap_or_else(|_| "[]".to_string());
    let res = blocking::execute_vals_result(
        "UPDATE collected_products SET \
           follow_offers_json=?, \
           follow_seller_count=CASE WHEN COALESCE(follow_seller_count,0)<=0 THEN ? ELSE follow_seller_count END, \
           follow_lowest_price=CASE WHEN COALESCE(follow_lowest_price,0)<=0 THEN ? ELSE follow_lowest_price END, \
           follow_count=CASE WHEN COALESCE(follow_count,-1)<=0 THEN ? ELSE follow_count END, \
           follow_min_price=COALESCE(follow_min_price, ?), \
           updated_at=? \
         WHERE id=?"
            .to_string(),
        vec![
            json!(offers_json),
            json!(count as i64),
            json!(min_price),
            json!(count as i64),
            json!(min_price),
            json!(crate::application::now_str()),
            json!(product_id),
        ],
    )
    .await;
    if let Err(e) = res {
        log::warn!(
            "[Enrichment] 商品 {} 跟卖报价分布落库失败: {}",
            product_id,
            e
        );
        return 0;
    }
    log::info!(
        "[Enrichment] 商品 {} 跟卖报价 {} 条, 最低 {}₽, 跨境 {} / 本地 {} / 未知 {}",
        product_id,
        count,
        crate::application::round2(min_price),
        normalized
            .iter()
            .filter(|o| o.scope == DeliveryScope::CrossBorder)
            .count(),
        normalized
            .iter()
            .filter(|o| o.scope == DeliveryScope::Local)
            .count(),
        normalized
            .iter()
            .filter(|o| o.scope == DeliveryScope::Unknown)
            .count(),
    );
    count
}

/// 从详情页探针结果（`ozon_seller_offers.js` 的返回）落库。
/// 探针已把 scope 归一化好，这里只做容错解析 + 币种折算。
pub(crate) async fn save_offers_from_probe(product_id: i64, probe: &Value) -> usize {
    if probe.get("ok").and_then(|v| v.as_bool()) != Some(true) {
        log::warn!(
            "[SellerOffers] 商品 {} 详情页探针未取到报价: {}",
            product_id,
            probe
                .get("reason")
                .and_then(|v| v.as_str())
                .unwrap_or("unknown")
        );
        return 0;
    }
    let currency = probe
        .get("currency")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let offers = parse_offers(probe.get("offers"));
    if offers.is_empty() {
        log::warn!("[SellerOffers] 商品 {} 详情页探针报价为空", product_id);
        return 0;
    }
    if let Some(sample) = probe.get("rawSample") {
        log::info!(
            "[SellerOffers] 商品 {} 原始卖家节点样本: {}",
            product_id,
            serde_json::to_string(sample)
                .unwrap_or_default()
                .chars()
                .take(1200)
                .collect::<String>()
        );
    }
    save_product_offers(product_id, offers, &currency).await
}
