//! PDP 详情页「按需深度采集」的执行层：单个商品导航 → 轮询探针 → 解析 → 落库调度。
//!
//! 从 `pdp_field_service` 主体拆出，与门面层 `deep_collect`（在 `mod.rs`）解耦；
//! 落库 SQL / 参数构造仍留在 `mod.rs`（与单测守卫同模块，降低误改风险）。

use anyhow::Result;
use serde_json::{json, Map, Value};

use crate::browser_driver::BrowserDriver;
use crate::collectors::{
    build_ozon_listing_detail, parse_ozon_variants, parse_pdp_fields, PdpFields,
};
use crate::enrichment_probes::{EXTRACT_OZON_PDP_FIELDS_JS, OZON_PDP_STRUCT_JS};
use crate::persistence::repositories::{
    ListingDetailRepository, ProductSkuRepository, RusqliteListingDetailRepository,
    RusqliteProductSkuRepository,
};

use super::{Outcome, Target};
use super::{PROBE_MAX_ATTEMPTS, PROBE_RETRY_INTERVAL_MS};

/// 采集单个商品：导航 → 轮询探针 → 解析 → 落库。
///
/// 匿名打开商品页（不注入 session_cookie）：Ozon PDP 的 data-state 是公开数据，
/// 注入过期 cookie 反而触发 antibot 验证墙。
pub(crate) async fn collect_one(driver: &dyn BrowserDriver, t: &Target) -> Outcome {
    if t.url.trim().is_empty() {
        return Outcome::err(t.product_id, "商品缺少 ozon_url");
    }

    if let Err(e) = driver.open(&t.url, "").await {
        return Outcome::err(t.product_id, format!("打开详情页失败: {}", e));
    }

    // 轮询探针直到取到数据（页面 hydrate 完成）。探针自身是「数据是否就位」的信号。
    let known_multi = RusqliteProductSkuRepository::list_for_product(t.product_id)
        .await
        .is_ok_and(|rows| rows.len() > 1);
    let mut last_reason = String::from("empty");
    for attempt in 1..=PROBE_MAX_ATTEMPTS {
        match driver.evaluate(EXTRACT_OZON_PDP_FIELDS_JS).await {
            Ok(v) => {
                let ok = v.get("ok").and_then(|x| x.as_bool()).unwrap_or(false);
                if ok {
                    if t.sku > 0 && !super::variant_offers::matches(&v, t.sku) {
                        return Outcome::err(t.product_id, "详情页 SKU 未确认或跳转到其他商品");
                    }
                    let mut fields = parse_pdp_fields(&v);
                    // 首屏可能只含卡价和划线价，不能用未加载完成的空变体覆盖已有多规格。
                    if (known_multi && fields.variants.is_empty())
                        || (fields.seller_name.is_empty() && fields.available_stock < 0
                            && fields.original_price.is_none() && fields.variants.is_empty())
                    {
                        last_reason = "详情或规格列表未加载完成".into();
                        tokio::time::sleep(std::time::Duration::from_millis(PROBE_RETRY_INTERVAL_MS)).await;
                        continue;
                    }
                    for item in &mut fields.variants {
                        if super::variant_offers::matches(item, t.sku) {
                            merge_child_into_variant(item, &v, &Value::Null);
                        }
                    }
                    let mut offers = super::variant_offers::collect(
                        driver,
                        t,
                        &mut fields,
                        v["follow"]["visibleMin"] == true,
                    )
                    .await;
                    if !fields.variants.iter().any(|r| {
                        r["follow_status"]
                            .as_str()
                            .is_some_and(|s| s.starts_with("http-"))
                    }) {
                        enrich_variants_from_child_pages(driver, t, &mut fields).await;
                    }
                    // 子页补到主规格报价后，主商品与子表使用同一个快照。
                    if let Some(row) = fields
                        .variants
                        .iter()
                        .find(|r| super::variant_offers::matches(r, t.sku))
                    {
                        if let Some(low) = row["follow_lowest_price"].as_f64() {
                            fields.follow_min_price = Some(low);
                            offers = crate::application::offer_stats::parse_offers(
                                row.get("follow_offers"),
                            );
                            if !offers.is_empty() {
                                fields.follow_count = offers.len() as i64;
                            }
                        }
                    }
                    log::info!(
                        "[PDP] 商品 {}(SKU {}) 深度采集成功: {}",
                        t.product_id,
                        t.sku,
                        summarize(&fields, attempt)
                    );
                    // R3 多 SKU + 平台详情落库（best-effort：失败仅告警，不阻断主流程与既有宽表回写）。
                    persist_variants_and_detail(t.product_id, &fields).await;
                    match super::save_pdp_fields(t.product_id, &fields).await {
                        Ok(()) => {
                            // 列表页毛子 ERP 拿不到跟卖报价分布时，详情页弹层是唯一可靠来源：
                            // 复用当前已打开的页面，在页面内 fetch webSellerList，零额外导航。
                            if !offers.is_empty() {
                                crate::application::enrichment_orchestrator::seller_offers::save_product_offers(
                                    t.product_id, offers, "RUB").await;
                            }
                            return Outcome::ok(t.product_id, summarize(&fields, attempt));
                        }
                        Err(e) => {
                            return Outcome::err(t.product_id, format!("落库失败: {}", e));
                        }
                    }
                }
                last_reason = v
                    .get("reason")
                    .and_then(|x| x.as_str())
                    .unwrap_or("unknown")
                    .to_string();
            }
            Err(e) => {
                last_reason = format!("probe error: {}", e);
            }
        }
        tokio::time::sleep(std::time::Duration::from_millis(PROBE_RETRY_INTERVAL_MS)).await;
    }

    Outcome::err(
        t.product_id,
        format!("页面数据始终未就位（{}）", last_reason),
    )
}

/// 采集成败摘要（写日志 + 回前端，便于一眼看出拿到了什么）。
fn summarize(f: &PdpFields, attempt: u32) -> String {
    format!(
        "attempts={}, black={:?}, green={:?}(inferred={}), original={:?}, seller={}, stock={}, variants={}, sales(sold={:?},gmv={:?},views={:?},sessions={:?})",
        attempt,
        f.black_price,
        f.green_price,
        f.green_price_inferred,
        f.original_price,
        if f.seller_name.is_empty() { "-".to_string() } else { f.seller_name.clone() },
        f.available_stock,
        f.variants.len(),
        f.sold_count,
        f.gmv_sum,
        f.views,
        f.session_count,
    )
}

/// 从 collected_products 读取待采集商品的 SKU 与详情页 URL。
pub(crate) async fn load_targets(product_ids: &[i64]) -> Result<Vec<Target>> {
    let ids_json: Vec<Value> = product_ids.iter().map(|id| json!(id)).collect();
    let placeholders = ids_json.iter().map(|_| "?").collect::<Vec<_>>().join(",");
    let sql = format!(
        "SELECT id, sku, ozon_url FROM collected_products WHERE id IN ({})",
        placeholders
    );
    let rows = crate::persistence::blocking::query_vals(sql, ids_json).await?;
    let mut out = Vec::new();
    for row in rows {
        let url = row
            .get("ozon_url")
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .to_string();
        if url.trim().is_empty() {
            continue;
        }
        out.push(Target {
            product_id: row.get("id").and_then(|x| x.as_i64()).unwrap_or(0),
            sku: row.get("sku").and_then(|x| x.as_i64()).unwrap_or(0),
            url,
        });
    }
    Ok(out)
}

/// R3 落库：把 PDP 解析出的多规格变体与平台详情写进结构化表。
///
/// - `product_skus`：每个 Ozon 变体（offer）一行，可按 `(product_id, sku_id)` 查询/比价。
/// - `listing_details`：平台相关详情按 `(product_id, platform)` 唯一挂接，避免继续往
///   `collected_products` 宽表加列。
///
/// Best-effort：任一写入失败仅告警，不影响 `save_pdp_fields` 既有回写与本次采集结果。
async fn persist_variants_and_detail(product_id: i64, f: &PdpFields) {
    let skus = parse_ozon_variants(&f.variants);
    if !skus.is_empty() {
        if let Err(e) = RusqliteProductSkuRepository::replace_for_product(product_id, &skus).await {
            log::warn!("[PDP] 商品 {} 多 SKU 落库失败（已忽略）: {}", product_id, e);
        } else {
            log::info!(
                "[PDP] 商品 {} 写入 {} 个 SKU 到 product_skus",
                product_id,
                skus.len()
            );
        }
    }

    let mut detail = build_ozon_listing_detail(f);
    detail.product_id = product_id;
    if let Err(e) = RusqliteListingDetailRepository::upsert(&detail).await {
        log::warn!(
            "[PDP] 商品 {} 平台详情落库失败（已忽略）: {}",
            product_id,
            e
        );
    }
}

/// 主商品 `webAspects` 未下发逐 SKU 三价/规格时，逐个打开子 SKU 页面补采。
///
/// 复用同一浏览器指纹，页面内探针取 `price{black,green,original}` 与 `specs{...}`；
/// 单页失败只告警，连续 2 页失败（风控/改版）提前收工，避免无谓请求。
async fn enrich_variants_from_child_pages(
    driver: &dyn BrowserDriver,
    t: &Target,
    fields: &mut PdpFields,
) {
    const MAX_CHILD_PAGES: usize = 20;
    let indices: Vec<usize> = fields
        .variants
        .iter()
        .enumerate()
        .filter(|(_, v)| variant_needs_enrich(v) || v["follow_lowest_price"].is_null())
        .map(|(i, _)| i)
        .take(MAX_CHILD_PAGES)
        .collect();
    if indices.is_empty() {
        return;
    }

    let mut enriched = 0usize;
    let mut consecutive_failures = 0usize;
    for idx in indices {
        let Some(sku) = super::variant_offers::sku(&fields.variants[idx]) else {
            continue;
        };
        let link = format!("https://www.ozon.ru/product/{sku}/");
        if driver.open(&link, "").await.is_err() {
            consecutive_failures += 1;
        } else {
            match driver.evaluate(EXTRACT_OZON_PDP_FIELDS_JS).await {
                Ok(child) if child["ok"] == true && super::variant_offers::matches(&child, sku) => {
                    consecutive_failures = 0;
                    let child_struct = driver
                        .evaluate(
                            &OZON_PDP_STRUCT_JS
                                .replace("const specsOnly = false;", "const specsOnly = true;"),
                        )
                        .await
                        .unwrap_or(Value::Null);
                    let row = &mut fields.variants[idx];
                    if fields.brand.is_empty()
                        && !child_struct["brand"]["name"]
                            .as_str()
                            .unwrap_or_default()
                            .is_empty()
                        && sku == t.sku
                    {
                        fields.brand = child_struct["brand"]["name"]
                            .as_str()
                            .unwrap_or_default()
                            .into();
                    }
                    if super::variant_offers::retry_child(driver, row, &child).await {
                        break;
                    }
                    merge_child_into_variant(row, &child, &child_struct);
                    enriched += 1;
                }
                _ => consecutive_failures += 1,
            }
        }
        if consecutive_failures >= 2 {
            break;
        }
    }

    // 下一商品会独立导航；直接返回，避免重复开主商品及两次写入互相覆盖。
    log::info!(
        "[PDP] 商品 {} 变体子页补采: {} 个变体已补齐",
        t.product_id,
        enriched
    );
}

/// 变体是否缺少三价或规格（缺任一即需要打开子页补采）。
fn variant_needs_enrich(v: &Value) -> bool {
    ["cardPrice", "originalPrice", "weightG", "lengthMm"]
        .iter()
        .any(|key| v.get(*key).and_then(|x| x.as_f64()).unwrap_or(0.0) <= 0.0)
}

/// 把子 SKU 页面的主商品级价格与规格回填到变体对象（子页数据更权威，仅写正值）。
fn merge_child_into_variant(variant: &mut Value, child: &Value, st: &Value) {
    let Some(obj) = variant.as_object_mut() else {
        return;
    };
    let set_num = |obj: &mut Map<String, Value>, key: &str, val: Option<f64>| {
        if let Some(n) = val.filter(|x| *x > 0.0) {
            obj.insert(key.to_string(), json!(n));
        }
    };
    if let Some(p) = child.get("price").and_then(|x| x.as_object()) {
        let black = p.get("black").and_then(|x| x.as_f64());
        set_num(obj, "blackPrice", black);
        if black.unwrap_or(0.0) > 0.0 {
            obj.insert("price".into(), json!(black));
        }
        set_num(obj, "cardPrice", p.get("green").and_then(|x| x.as_f64()));
        set_num(
            obj,
            "originalPrice",
            p.get("original").and_then(|x| x.as_f64()),
        );
    }
    if let Some(specs) = st.get("specs").and_then(|x| x.as_object()) {
        for key in ["weightG", "lengthMm", "widthMm", "heightMm"] {
            set_num(obj, key, specs.get(key).and_then(|x| x.as_f64()));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_merge_child_into_variant() {
        let mut v = json!({ "sku": "111", "price": 1200 });
        let child =
            json!({ "ok": true, "price": { "black": 1350, "green": 1250, "original": 1990 } });
        let st = json!({ "specs": { "weightG": 320, "lengthMm": 120, "widthMm": 150, "heightMm": 110 } });
        merge_child_into_variant(&mut v, &child, &st);
        assert_eq!(v["price"], 1350.0);
        assert_eq!(v["blackPrice"], 1350.0);
        assert_eq!(v["cardPrice"], 1250.0);
        assert_eq!(v["originalPrice"], 1990.0);
        assert_eq!(v["weightG"], 320.0);
        assert_eq!(v["lengthMm"], 120.0);
        assert_eq!(v["widthMm"], 150.0);
        assert_eq!(v["heightMm"], 110.0);
    }

    #[test]
    fn test_variant_needs_enrich() {
        assert!(variant_needs_enrich(
            &json!({ "sku": "1", "cardPrice": 100 })
        ));
        assert!(!variant_needs_enrich(&json!({
            "sku": "1", "cardPrice": 100, "originalPrice": 200, "weightG": 300, "lengthMm": 120
        })));
    }
}
