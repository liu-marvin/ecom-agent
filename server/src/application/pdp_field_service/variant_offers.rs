//! 逐个 SKU 在当前商品页查询其他卖家，不以商品卡价或兄弟 SKU 代替。
use super::Target;
use crate::application::offer_stats::{lowest_quote, parse_offers, FollowOffer};
use crate::browser_driver::BrowserDriver;
use crate::collectors::PdpFields;
use crate::enrichment_probes::OZON_SELLER_OFFERS_JS;
use serde_json::{json, Value};

pub(super) fn sku(v: &Value) -> Option<i64> {
    v["sku"]
        .as_i64()
        .or_else(|| v["sku"].as_str()?.parse().ok())
        .filter(|id| *id > 0)
}
pub(super) fn matches(v: &Value, id: i64) -> bool {
    sku(v) == Some(id)
}

fn read_quotes(v: &Value, id: i64) -> Vec<FollowOffer> {
    if !matches(v, id) || v["ok"] != true || !matches!(v["currency"].as_str(), Some("RUB" | "")) {
        return vec![];
    }
    parse_offers(v.get("offers"))
        .into_iter()
        .filter(|o| o.price.is_finite() && o.price > 0.0)
        .collect()
}

pub(super) async fn probe(driver: &dyn BrowserDriver, id: i64) -> (Vec<FollowOffer>, String) {
    // 局部替换，避免 window 上残留上次调用的 SKU。
    let script =
        OZON_SELLER_OFFERS_JS.replace("var sku = currentSku();", &format!("var sku = '{id}';"));
    let Ok(v) = driver.evaluate(&script).await else {
        return (vec![], "probe-error".into());
    };
    let quotes = read_quotes(&v, id);
    let reason = if quotes.is_empty() {
        v["reason"].as_str().unwrap_or("invalid-quote")
    } else {
        "ok"
    };
    log::info!(
        "[逐规格跟卖] SKU={} 报价={} 状态={} 请求={}",
        id,
        quotes.len(),
        reason,
        v["diag"]["attempts"]
    );
    (quotes, reason.into())
}

pub(super) async fn collect(
    driver: &dyn BrowserDriver,
    t: &Target,
    f: &mut PdpFields,
    visible_min: bool,
) -> Vec<FollowOffer> {
    if t.sku <= 0 {
        return vec![];
    }
    let (main, status) = probe(driver, t.sku).await;
    let aggregate = if matches!(f.follow_min_price_currency.as_str(), "" | "RUB")
        && (f.follow_count > 0 || visible_min)
    {
        f.follow_min_price.unwrap_or_default()
    } else {
        0.0
    };
    // 完整报价优先于摘要，防止混用卡价、人数或过期摘要。
    let aggregate = if main.is_empty() { aggregate } else { 0.0 };
    f.follow_min_price = lowest_quote(&main, aggregate);
    if !main.is_empty() {
        f.follow_count = main.len() as i64;
    }
    let mut blocked = status.starts_with("http-");
    let mut remaining = 20;
    for row in &mut f.variants {
        let Some(id) = sku(row) else { continue };
        let (quotes, reason) = if id == t.sku {
            (main.clone(), status.clone())
        } else if blocked || remaining == 0 {
            (vec![], "not-probed".into())
        } else {
            remaining -= 1;
            let result = probe(driver, id).await;
            blocked = result.1.starts_with("http-");
            result
        };
        let low = lowest_quote(&quotes, if id == t.sku { aggregate } else { 0.0 });
        row["follow_lowest_price"] = json!(low);
        row["follow_source"] = json!(if !quotes.is_empty() {
            "other_sellers"
        } else if low.is_some() {
            "other_sellers_summary"
        } else {
            "missing"
        });
        row["follow_offers"] = json!(quotes);
        row["follow_status"] = json!(if low.is_some() { "ok" } else { &reason });
        row["follow_checked_at"] = json!(crate::application::now_str());
    }
    main
}

/// 弹层在父页面超时，在该规格实际打开之后再试一次。权限/限流错误不重试。
pub(super) async fn retry_child(
    driver: &dyn BrowserDriver,
    row: &mut Value,
    child: &Value,
) -> bool {
    let Some(id) = sku(row) else {
        return false;
    };
    let transient = matches!(
        row["follow_status"].as_str(),
        Some("probe-error" | "fetch-error" | "fetch-timeout" | "no-seller-widget")
    );
    if transient && matches(child, id) {
        let (offers, reason) = probe(driver, id).await;
        row["follow_checked_at"] = json!(crate::application::now_str());
        row["follow_status"] = json!(reason);
        if reason.starts_with("http-") {
            return true;
        }
        if let Some(low) = lowest_quote(&offers, 0.0) {
            row["follow_offers"] = json!(offers);
            row["follow_lowest_price"] = json!(low);
            row["follow_source"] = json!("other_sellers");
        }
    }
    resolve_child(row, child);
    log::info!("[子页核对] SKU={} 入口={} 人数={} 状态={}", id,
        child["follow"]["entryVisible"], child["follow"]["count"], row["follow_status"]);
    false
}

/// 仅在已确认页面身份的子页补齐当轮缺失报价。
pub(super) fn resolve_child(row: &mut Value, child: &Value) {
    if !row["follow_lowest_price"].is_null() {
        return;
    }
    let f = &child["follow"];
    if (f["count"].as_i64().unwrap_or_default() > 0 || f["visibleMin"] == true)
        && f["minPriceCurrency"] == "RUB"
        && f["minPrice"].as_f64().unwrap_or_default() > 0.0
    {
        row["follow_lowest_price"] = f["minPrice"].clone();
        row["follow_status"] = json!("ok");
        row["follow_source"] = json!("other_sellers_summary");
    } else if matches!(row["follow_status"].as_str(), Some("empty-offer-shells" | "verified-empty-sorts"))
        && f["entryVisible"] == false
        && f["count"].as_i64().unwrap_or_default() <= 0
        && child["price"]["black"].as_f64().unwrap_or_default() > 0.0
    {
        row["follow_status"] = if row["follow_status"] == "verified-empty-sorts" {
            json!("no-public-offers")
        } else {
            json!("no-visible-offers")
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn isolate_follow_quotes() {
        let data =
            json!({"ok":true,"sku":"1","currency":"RUB","offers":[{"price":100},{"price":90}]});
        assert_eq!(lowest_quote(&read_quotes(&data, 1), 0.0), Some(90.0));
        assert!(read_quotes(&data, 2).is_empty());
        let mut wrong = data;
        wrong["currency"] = json!("CNY");
        assert!(read_quotes(&wrong, 1).is_empty());
    }

    #[test]
    fn distinguish_missing_widget_and_network_failure() {
        let child = json!({"follow":{"entryVisible":false,"count":-1},"price":{"black":5000}});
        let mut shell = json!({"follow_status":"empty-offer-shells"});
        resolve_child(&mut shell, &child);
        assert_eq!(shell["follow_status"], "no-visible-offers");
        assert!(shell["follow_lowest_price"].is_null());
        let mut checked = json!({"follow_status":"verified-empty-sorts"});
        resolve_child(&mut checked, &json!({"follow":{"entryVisible":true},"price":{"black":5000}}));
        assert_eq!(checked["follow_status"], "verified-empty-sorts");
        resolve_child(&mut checked, &child);
        assert_eq!(checked["follow_status"], "no-public-offers");
        assert!(checked["follow_lowest_price"].is_null());
        let mut err = json!({"follow_status":"fetch-error"});
        resolve_child(&mut err, &child);
        assert_eq!(err["follow_status"], "fetch-error");
        resolve_child(
            &mut err,
            &json!({"follow":{"visibleMin":true,"minPrice":3328,"minPriceCurrency":"RUB"}}),
        );
        assert_eq!(err["follow_lowest_price"], 3328);
    }
}
