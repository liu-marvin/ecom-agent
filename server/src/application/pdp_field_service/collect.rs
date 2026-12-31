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
use crate::enrichment_probes::{
    EXTRACT_OZON_PDP_FIELDS_JS, OZON_PDP_STRUCT_JS, OZON_SELLER_OFFERS_JS,
};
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
    let mut last_reason = String::from("empty");
    for attempt in 1..=PROBE_MAX_ATTEMPTS {
        match driver.evaluate(EXTRACT_OZON_PDP_FIELDS_JS).await {
            Ok(v) => {
                let ok = v.get("ok").and_then(|x| x.as_bool()).unwrap_or(false);
                if ok {
                    let mut fields = parse_pdp_fields(&v);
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
                            collect_seller_offers(driver, t).await;
                            // 变体三价/规格若主页面未下发，逐个打开子 SKU 页面补采（best-effort）。
                            enrich_variants_from_child_pages(driver, t, &mut fields).await;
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

/// 详情页「其他卖家的优惠」弹层补采跟卖报价分布（best-effort）。
///
/// 探针在页面内 fetch composer 弹层端点，天然带登录态与反爬 cookie，
/// 比 Rust 侧重放更不容易被 antibot 拦。SKU 由 Rust 显式注入，避免 URL 形态变化
/// （`?at=&sh=` / 短链）导致探针解析不到。
async fn collect_seller_offers(driver: &dyn BrowserDriver, t: &Target) {
    let script = if t.sku > 0 {
        format!(
            "try{{window.__OZON_SELLER_SKU__='{}';}}catch(e){{}}\n{}",
            t.sku, OZON_SELLER_OFFERS_JS
        )
    } else {
        OZON_SELLER_OFFERS_JS.to_string()
    };
    match driver.evaluate(&script).await {
        Ok(probe) => {
            let n =
                crate::application::enrichment_orchestrator::seller_offers::save_offers_from_probe(
                    t.product_id,
                    &probe,
                )
                .await;
            log::info!(
                "[PDP] 商品 {}(SKU {}) 跟卖报价分布: {} 条",
                t.product_id,
                t.sku,
                n
            );
        }
        Err(e) => log::warn!(
            "[PDP] 商品 {} 跟卖报价探针执行失败（已忽略）: {}",
            t.product_id,
            e
        ),
    }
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
        .filter(|(_, v)| variant_needs_enrich(v))
        .map(|(i, _)| i)
        .take(MAX_CHILD_PAGES)
        .collect();
    if indices.is_empty() {
        return;
    }

    let mut enriched = 0usize;
    let mut consecutive_failures = 0usize;
    for idx in indices {
        let Some(link) = fields.variants[idx]
            .get("link")
            .and_then(|x| x.as_str())
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        if driver.open(link, "").await.is_err() {
            consecutive_failures += 1;
        } else {
            match driver.evaluate(EXTRACT_OZON_PDP_FIELDS_JS).await {
                Ok(child) if child.get("ok").and_then(|x| x.as_bool()) == Some(true) => {
                    consecutive_failures = 0;
                    let child_struct = driver
                        .evaluate(OZON_PDP_STRUCT_JS)
                        .await
                        .unwrap_or(Value::Null);
                    merge_child_into_variant(&mut fields.variants[idx], &child, &child_struct);
                    enriched += 1;
                }
                _ => consecutive_failures += 1,
            }
        }
        if consecutive_failures >= 2 {
            break;
        }
    }

    if enriched > 0 {
        if let Err(e) = save_ozon_variants(t.product_id, &fields.variants).await {
            log::warn!(
                "[PDP] 商品 {} 回写变体明细失败（已忽略）: {}",
                t.product_id,
                e
            );
        }
        persist_variants_and_detail(t.product_id, fields).await;
        // 恢复主商品页面，避免后续同窗口采集受污染。
        let _ = driver.open(&t.url, "").await;
    }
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

/// 仅回写 `collected_products.ozon_variants`，避免重复执行整表 `save_pdp_fields`。
async fn save_ozon_variants(product_id: i64, variants: &[Value]) -> Result<(), String> {
    let json = serde_json::to_string(variants).map_err(|e| e.to_string())?;
    crate::persistence::blocking::execute_vals_result(
        "UPDATE collected_products SET ozon_variants=? WHERE id=?".to_string(),
        vec![json!(json), json!(product_id)],
    )
    .await
    .map(|_| ())
    .map_err(|e| e.to_string())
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
