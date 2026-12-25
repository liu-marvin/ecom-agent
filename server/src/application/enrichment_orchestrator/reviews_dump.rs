//! 评论探针手动验证：`backfill-pdp-struct --reviews <sku[,sku]>`。
//!
//! 用途：验证「不跳页采评论」通道（`OZON_REVIEWS_API_JS`）在真机上的表现——
//! 结果里同时回传「采集前/后的 location.href」，一眼看出窗口有没有被导航走。
use anyhow::Result;
use serde_json::{json, Value};

use crate::browser_driver::BrowserDriver;
use crate::enrichment_probes;

use super::pdp_backfill::launch_driver;

const LOCATION_JS: &str = "location.href";
const THROTTLE_MS: u64 = 1200;

/// 按 SKU 逐个打开商品页 → 采集前记录 URL → 跑评论探针 → 再记录 URL。
pub async fn dump_reviews(skus: &[String]) -> Result<Value> {
    let driver = launch_driver().await?;
    let mut items = Vec::new();
    for (idx, sku) in skus.iter().enumerate() {
        if idx > 0 {
            tokio::time::sleep(std::time::Duration::from_millis(THROTTLE_MS)).await;
        }
        items.push(one(driver.as_ref(), sku.trim().trim_start_matches('#')).await);
    }
    let _ = driver.kill().await;
    Ok(json!({ "count": items.len(), "items": items }))
}

async fn one(driver: &dyn BrowserDriver, sku: &str) -> Value {
    let url = format!("https://www.ozon.ru/product/{}/", sku);
    if let Err(e) = driver.open(&url, "").await {
        return json!({ "sku": sku, "error": e.to_string() });
    }
    let before = href(driver).await;
    let probe = match driver
        .evaluate(enrichment_probes::OZON_REVIEWS_API_JS)
        .await
    {
        Ok(v) => v,
        Err(e) => return json!({ "sku": sku, "error": e.to_string() }),
    };
    let after = href(driver).await;
    let ok = probe.get("ok").and_then(|v| v.as_bool()).unwrap_or(false);
    let reviews = probe
        .get("reviews")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let ratings: Vec<i64> = reviews
        .iter()
        .filter_map(|r| r.get("rating").and_then(|x| x.as_i64()))
        .collect();
    json!({
        "sku": sku,
        "ok": ok,
        "reason": probe.get("reason").cloned().unwrap_or(Value::Null),
        "total": probe.get("total").cloned().unwrap_or(Value::Null),
        "count": reviews.len(),
        "five_star": ratings.iter().filter(|r| **r == 5).count(),
        "one_two_star": ratings.iter().filter(|r| **r == 1 || **r == 2).count(),
        "url_before": before,
        "url_after": after,
        "navigated": before != after,
        "reviews": reviews.into_iter().take(3).collect::<Vec<_>>(),
    })
}

/// 读取窗口当前地址（探针改版 / 导航判断用），失败返回空串。
async fn href(driver: &dyn BrowserDriver) -> String {
    match driver.evaluate(LOCATION_JS).await {
        Ok(v) => v.as_str().unwrap_or("").to_string(),
        Err(_) => String::new(),
    }
}
