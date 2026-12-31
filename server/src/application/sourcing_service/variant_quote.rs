//! 把每个规格的本轮报价与供货行重新绑定。只读核算，不改商品级选源。
use super::{relevance, unit_quote, SourcingService};
use crate::application::{round2, task_service::TaskService};
use crate::domain::source::Source;
use crate::persistence::repositories::{RusqliteSourceRepository, SourceRepository};
use crate::source_collector::SourceProduct;
use serde_json::{json, Value};

pub(crate) async fn refresh(pid: i64, product: &Value, variants: &mut [Value]) {
    if variants.is_empty() {
        return;
    }
    let task = TaskService::get(product["task_id"].as_i64().unwrap_or_default()).await;
    let sources = RusqliteSourceRepository::list_for_product(pid).await;
    let rate = crate::exchange::current_rate();
    for v in variants.iter_mut().filter(|r| r.is_object()) {
        for k in [
            "purchase_price",
            "profit_cny",
            "margin",
            "source_id",
            "source_link",
            "source_spec",
        ] {
            v[k] = Value::Null;
        }
        v["competitive_price_rub"] = if v["follow_status"] == "ok" {
            json!(crate::application::offer_stats::product_quote(&target(product, v)))
        } else {
            Value::Null
        };
        let status = match &sources {
            Ok(rows) => assess(product, v, task.as_ref(), rows, rate)
                .err()
                .unwrap_or("已按主商品与最低跟卖价取低核算"),
            Err(_) => "读取货源失败",
        };
        v["quote_status"] = json!(status);
    }
}

fn n(v: &Value, key: &str) -> f64 {
    v[key].as_f64().unwrap_or_default()
}

fn assess(
    product: &Value,
    v: &mut Value,
    task: Option<&Value>,
    sources: &[Source],
    rate: f64,
) -> Result<(), &'static str> {
    let low = crate::application::offer_stats::product_quote(&target(product, v)).unwrap_or_default();
    let missing = low <= 0.0 || v["follow_status"] != "ok";
    let pending = match v["follow_status"].as_str() {
        Some("no-public-offers") => "当前无公开跟卖报价（双排序及子页核对）",
        Some("no-visible-offers") => "当前未展示其他卖家报价",
        Some("fetch-error" | "probe-error" | "fetch-timeout") => "报价查询失败，请重采",
        Some("http-401" | "http-403" | "http-429" | "not-probed") => "查询受限或未执行",
        _ => "待核价：无有效跟卖报价",
    };
    let target = target(product, v);
    let mut best = None;
    let mut reason = "待匹配同款单件货源";
    for row in sources {
        if row.platform != "1688" && !row.link.contains("1688.com/") {
            continue;
        }
        let mut sp = SourceProduct::from(row);
        if let Err(e) = bind(&target, &mut sp, rate) {
            reason = e;
            continue;
        }
        let cost = sp.price
            + if sp.freight_price > 0.0 {
                sp.freight_price
            } else {
                task.map(|t| n(t, "domestic_logistics")).unwrap_or_default()
            };
        if best
            .as_ref()
            .is_none_or(|(prev, _, _): &(f64, i64, SourceProduct)| cost < *prev)
        {
            best = Some((cost, row.id, sp));
        }
    }
    let (_, id, sp) = best.ok_or(if missing { pending } else { reason })?;
    v["source_id"] = json!(id);
    v["source_link"] = json!(sp.link);
    v["source_spec"] = json!(sp
        .skus
        .iter()
        .find(|s| s.selected)
        .map(|s| &s.spec)
        .unwrap_or(&sp.spec));
    v["purchase_price"] = json!(sp.price);
    if missing {
        return Err(pending);
    }
    let task = task.ok_or("缺少任务费用配置")?;
    if rate <= 0.0 {
        return Err("缺少汇率");
    }
    let panel = SourcingService::resolve_panel_fields(&target);
    let (ccr, adr) = SourcingService::resolve_recompute_rates(&target, task, &panel);
    if ccr <= 0.0 {
        return Err("缺少佣金费率");
    }
    let eff = SourcingService::resolve_effective_attributes(&target, &sp);
    if [eff.weight, eff.length, eff.width, eff.height]
        .iter()
        .any(|x| *x <= 0.0)
    {
        return Err("待补规格重量或尺寸");
    }
    let setting = |key: &str, default: String| {
        task[key]
            .as_str()
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or(default)
    };
    let intl = SourcingService::compute_intl_logistics(
        &setting(
            "logistics_provider",
            crate::config::default_logistics_provider(),
        ),
        &setting("shipping_method", crate::config::default_shipping_method()),
        eff.weight.max(sp.weight_kg),
        eff.length,
        eff.width,
        eff.height,
        low,
        &mut vec![],
    );
    if intl <= 0.0 {
        return Err("缺少可用物流报价");
    }
    let result = SourcingService::compute_recompute_pricing(
        &sp, &target, task, &eff, ccr, adr, intl, 0.0, rate,
    );
    v["intl_logistics_cny"] = json!(round2(intl));
    v["profit_cny"] = json!(result.competitor_profit);
    v["costs_cny"] = json!(result.costs);
    v["margin"] = json!(crate::profit::actual_margin_at(low * rate, &result.costs));
    v["rate_cny_per_rub"] = json!(rate);
    Ok(())
}

pub(super) fn target(product: &Value, v: &Value) -> Value {
    let spec = v["aspectValues"]
        .as_object()
        .map(|m| {
            m.values()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join(" ")
        })
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| v["name"].as_str().unwrap_or_default().into());
    let title = v["name"]
        .as_str()
        .filter(|name| name.chars().count() > 25 && !name.starts_with("Цвет:"))
        .unwrap_or_else(|| product["title"].as_str().unwrap_or_default());
    let mut t = json!({"title":format!("{} {}",title,spec),
        "variant_spec":spec,"brand":product["brand"],"category_name":product["category_name"],
        "sku":v["sku"].as_str().and_then(|s|s.parse::<i64>().ok()).or_else(||v["sku"].as_i64()),
        "image":v["image"],"maozi_panel_json":product["maozi_panel_json"],
        "price_basis":"follow_lowest","collection_price":if n(v,"blackPrice") > 0.0 { n(v,"blackPrice") } else { n(v,"price") },
        "follow_lowest_price":v["follow_lowest_price"],"follow_offers_json":v["follow_offers"],
        "category_commission_rate":product["category_commission_rate"],"ad_fee_rate":product["ad_fee_rate"]});
    let name = title.to_lowercase();
    if name.contains("часы") || name.contains("watch") {
        t["screen_checks"] = json!(super::variant_recall::screen_hints(product));
    }
    for (from, to, scale) in [
        ("weight_g", "weight_kg", 1000.),
        ("length_mm", "length_cm", 10.),
        ("width_mm", "width_cm", 10.),
        ("height_mm", "height_cm", 10.),
    ] {
        t[to] = json!(n(v, from) / scale);
    }
    t
}

pub(super) fn bind(t: &Value, sp: &mut SourceProduct, rate: f64) -> Result<(), &'static str> {
    let ctx = relevance::stored_context(t, rate);
    unit_quote::bind(&ctx.title, &ctx.brand, sp)?;
    let spec = t["variant_spec"].as_str().unwrap_or_default();
    let row = sp
        .skus
        .iter()
        .find(|r| r.selected)
        .map(|r| r.spec.as_str())
        .unwrap_or(&sp.spec);
    if !selection_core::unit_quote::verified_variant(spec, row) {
        return Err("货源行未证实同规格");
    }
    // 同色不同表不能混用。只查本行及商品公共参数，不向兄弟规格借证据。
    if let Some(checks) = t["screen_checks"].as_array() {
        let evidence = format!("{} {} {} {}", sp.product_name, sp.spec, row, sp.description)
            .to_lowercase()
            .replace(['×', '*', 'х'], "x")
            .replace(',', ".")
            .replace(' ', "");
        if checks
            .iter()
            .filter_map(Value::as_str)
            .any(|key| !evidence.contains(key))
        {
            return Err("未证实同款屏幕参数");
        }
        if ctx
            .title
            .to_lowercase()
            .split_whitespace()
            .any(|s| s.trim_end_matches(',') == "nova")
            && !evidence.contains("nova")
        {
            return Err("手表系列未确认");
        }
    }
    if relevance::SourceGate::new(ctx, crate::config::relevance_config())
        .reject_reason(sp)
        .is_some()
    {
        return Err("货源同款校验未通过");
    }
    Ok(())
}

/// 补搜与库存量货源复核使用同一闸门。候选不设为全商品默认货源。
pub(super) async fn search(
    pid: i64,
    p: &Value,
    variants: &[Value],
    sc: &dyn crate::collector_port::SourceCollector,
    limit: usize,
) -> (i64, i64, i64) {
    use crate::source_collector::SourceFindResult;
    use std::sync::{atomic::AtomicBool, Arc};
    let rate = crate::exchange::current_rate();
    let mut candidates = Vec::new();
    let mut written = 0;
    let mut searched = 0;
    let pool = super::variant_recall::Pool::default();
    let mut order: Vec<_> = variants.iter().collect();
    order.sort_by_key(|r| r["follow_status"] != "ok" || n(r, "follow_lowest_price") <= 0.);
    let mut targets = Vec::new();
    for v in order.into_iter().take(20) {
        let Some(url) = v["image"].as_str().filter(|s| s.starts_with("https://")) else {
            continue;
        };
        let t = target(p, v);
        let gate = relevance::SourceGate::new(
            relevance::stored_context(&t, rate),
            crate::config::relevance_config(),
        );
        let mut gate = gate.for_variant(t["variant_spec"].as_str().unwrap_or_default());
        let anchor = gate.search_terms().map(|pair| pair.0).unwrap_or_default();
        gate.recall = Some(super::variant_recall::Recall::new(
            pool.clone(),
            p,
            &t,
            anchor,
        ));
        log::info!(
            "[逐规格找源] 开始 SKU={} 规格={} 跟卖价={}",
            t["sku"],
            t["variant_spec"],
            t["follow_lowest_price"]
        );
        targets.push(t);
        let top = limit.max(1);
        let mut rows = sc
            .search_and_extract_gated(
                url,
                top.saturating_mul(crate::config::source_candidate_multiplier())
                    .clamp(10, 40),
                0, // 同一批需要跨规格复核，不能因前几条仅同色就早停。
                Arc::new(AtomicBool::new(false)),
                Some(gate),
            )
            .await;
        // 图搜内部已执行闸门，空列表代表没有通过校验的候选。
        if rows.is_empty() {
            rows.push(SourceFindResult::ImageSearchNoResult);
        }
        let state = super::attempts::summarize("1688", &rows);
        searched += 1;
        let mut hits = 0;
        for r in &rows {
            let SourceFindResult::Found(raw) = r else {
                continue;
            };
            if let Some(t) = targets.last() {
                if bind(t, &mut raw.clone(), rate).is_ok() {
                    hits += 1;
                }
            }
        }
        log::info!(
            "[逐规格找源] SKU={} 通道={} 匹配={}",
            v["sku"],
            state.status,
            hits
        );
        let blocked = rows.iter().any(|r| matches!(r, SourceFindResult::Ali1688NotLoggedIn)
            || matches!(r,SourceFindResult::PageError(s) if s.contains("反爬") || s.contains("登录") || s.contains("人工验证")));
        candidates.extend(rows);
        if blocked || state.status == "failed" {
            break;
        }
    }
    // 包括本轮其他颜色图搜到的货源，逐 SKU 重选规格、库存和单件价格。
    let mut all = pool.rows();
    for row in &candidates {
        if let SourceFindResult::Found(sp) = row {
            if !all.iter().any(|s| s.link == sp.link) {
                all.push(sp.clone());
            }
        }
    }
    let mut saved = std::collections::HashSet::new();
    for t in &targets {
        let mut hits = 0;
        for raw in &all {
            let mut bound = raw.clone();
            if bind(t, &mut bound, rate).is_err() {
                continue;
            }
            if !saved.contains(&bound.link) {
                match SourcingService::insert_source_product(pid, &bound, 0).await {
                    Ok(_) => {
                        saved.insert(bound.link.clone());
                        written += 1;
                    }
                    Err(err) => {
                        log::warn!("[逐规格找源] 写入失败：{}", err);
                        continue;
                    }
                }
            }
            hits += 1;
        }
        log::info!(
            "[逐规格复核] SKU={} 本轮详情={} 同款单件={}",
            t["sku"],
            all.len(),
            hits
        );
    }
    if searched > 0 {
        let mut out = super::attempts::summarize("1688", &candidates);
        super::attempts::mark_written(&mut out, written);
        if written > 0 {
            out.status = "found".to_string();
            out.reason.clear();
        }
        super::attempts::record(pid, p["task_id"].as_i64().unwrap_or_default(), &[out]).await;
    }
    (written, 0, if written == 0 { 1 } else { 0 })
}

#[cfg(test)]
#[path = "tests_variant_quote.rs"]
mod tests;
