//! 人工推翻拦截捞回闭环：幂等写入 `collected_products`、同步货源与重算、异步补搜并回标拦截表。

use std::sync::Arc;

use platform_spi::ExecutionContext;
use rust_decimal::prelude::ToPrimitive;
use selection_core::{GateStage, RejectionRecord};
use selection_store::SqliteSelectionRejectionRepository;
use serde_json::{json, Value};

use crate::application::pricing_service::PricingService;
use crate::application::sourcing_service::SourcingService;
use crate::application::task_service::TaskService;
use crate::persistence::blocking;
use crate::source_collector::SourceProduct;

pub(super) async fn override_with_repo(
    repo: Arc<SqliteSelectionRejectionRepository>,
    ctx: &ExecutionContext,
    id: i64,
    reason: &str,
    fetch_sources: bool,
) -> Value {
    let reason = reason.trim();
    if reason.is_empty() {
        return json!({ "ok": false, "error": "人工捞回必须填写理由" });
    }
    let ctx_get = ctx.clone();
    let repo_get = Arc::clone(&repo);
    let record =
        match tokio::task::spawn_blocking(move || repo_get.get_by_id_sync(&ctx_get, id)).await {
            Ok(Ok(Some(rec))) => rec,
            Ok(Ok(None)) => return json!({ "ok": false, "error": format!("拦截记录 {id} 不存在") }),
            Ok(Err(e)) => return json!({ "ok": false, "error": e.to_string() }),
            Err(e) => return json!({ "ok": false, "error": format!("读取拦截记录失败：{e}") }),
        };
    if record.overridden && record.rescued_product_id > 0 {
        return json!({
            "ok": true,
            "rescued_product_id": record.rescued_product_id,
            "source_fetch_triggered": false
        });
    }
    let (product_id, first_source) = match rescue_to_collected_products(&record, reason).await {
        Ok(res) => res,
        Err(e) => return json!({ "ok": false, "error": e }),
    };
    if let Some(src) = first_source.as_ref() {
        recompute_rescued_product(product_id, record.task_id, src).await;
    }
    let source_fetch_triggered =
        first_source.is_none() && record.stage == GateStage::PreSource && fetch_sources;
    if source_fetch_triggered {
        let tid = record.task_id;
        let platform = match TaskService::get(tid).await {
            Some(task) => crate::application::task_source_preference(&task),
            None => {
                log::warn!("[override_rejection] 任务 {tid} 不存在，货源补采使用默认双通道");
                "both".to_string()
            }
        };
        tokio::spawn(async move {
            let result =
                SourcingService::run_collection(tid, Some(vec![product_id]), &platform).await;
            if result.get("ok").and_then(Value::as_bool) == Some(false) {
                log::warn!(
                    "[override_rejection] 商品 {product_id} 货源补采失败: {}",
                    result
                        .get("error")
                        .and_then(Value::as_str)
                        .unwrap_or("unknown")
                );
                return;
            }
            if let Err(e) = super::RejectionService::score_and_write_product(product_id).await {
                log::warn!("[override_rejection] 商品 {product_id} 补采后刷新蓝海评分失败: {e}");
            }
        });
    }
    let ctx_mark = ctx.clone();
    let reason_owned = reason.to_string();
    let mark_res = tokio::task::spawn_blocking(move || {
        repo.mark_overridden_sync(&ctx_mark, id, &reason_owned, product_id)
    })
    .await;
    if let Err(e) = mark_res {
        return json!({ "ok": false, "error": format!("回标捞回状态失败：{e}") });
    }
    if let Ok(Err(e)) = mark_res {
        return json!({ "ok": false, "error": e.to_string() });
    }
    json!({
        "ok": true,
        "rescued_product_id": product_id,
        "source_fetch_triggered": source_fetch_triggered
    })
}

async fn recompute_rescued_product(product_id: i64, task_id: i64, src: &SourceProduct) {
    let Some(product) = PricingService::get_one(product_id).await else {
        log::warn!("[override_rejection] 捞回商品 {product_id} 不存在，跳过重算");
        return;
    };
    let Some(task) = TaskService::get(task_id).await else {
        log::warn!(
            "[override_rejection] 捞回商品 {product_id} 对应任务 {task_id} 不存在，跳过重算"
        );
        return;
    };
    if let Err(e) = SourcingService::recompute_source_pricing(&product, &task, src).await {
        log::warn!("[override_rejection] 捞回商品 {product_id} 重算失败: {e}");
        return;
    }
    if let Err(e) = super::RejectionService::score_and_write_product(product_id).await {
        log::warn!("[override_rejection] 捞回商品 {product_id} 重算后刷新蓝海评分失败: {e}");
    }
}

fn resolve_rescue_url(record: &RejectionRecord, snapshot: &Value) -> String {
    if !record.item_url.trim().is_empty() {
        return record.item_url.trim().to_string();
    }
    if let Some(u) = snapshot.get("url").and_then(Value::as_str) {
        if !u.trim().is_empty() {
            return u.trim().to_string();
        }
    }
    let item_id = record.item_id.trim();
    if !item_id.is_empty() && item_id != "0" {
        return format!("https://www.ozon.ru/product/{item_id}/");
    }
    String::new()
}

async fn find_existing_rescued_id(
    task_id: i64,
    url: &str,
    sku: i64,
) -> Result<Option<i64>, String> {
    if !url.is_empty() {
        let rows = blocking::query_vals(
            "SELECT id FROM collected_products WHERE task_id = ? AND ozon_url = ?".to_string(),
            vec![json!(task_id), json!(url)],
        )
        .await
        .map_err(|e| format!("查询捞回商品失败：{e}"))?;
        return Ok(rows
            .first()
            .and_then(|r| r.get("id"))
            .and_then(Value::as_i64));
    }
    if sku > 0 {
        let rows = blocking::query_vals(
            "SELECT id FROM collected_products WHERE task_id = ? AND sku = ?".to_string(),
            vec![json!(task_id), json!(sku)],
        )
        .await
        .map_err(|e| format!("查询捞回商品失败：{e}"))?;
        return Ok(rows
            .first()
            .and_then(|r| r.get("id"))
            .and_then(Value::as_i64));
    }
    Ok(None)
}

async fn rescue_to_collected_products(
    record: &RejectionRecord,
    reason: &str,
) -> Result<(i64, Option<SourceProduct>), String> {
    let snapshot: Value = serde_json::from_str(&record.snapshot_json).unwrap_or(Value::Null);
    let url = resolve_rescue_url(record, &snapshot);
    let sku = snapshot
        .get("sku")
        .and_then(Value::as_i64)
        .unwrap_or_else(|| record.item_id.parse::<i64>().unwrap_or(0));

    if let Some(existing_id) = find_existing_rescued_id(record.task_id, &url, sku).await? {
        let first_src = insert_sources(existing_id, &record.best_source_json).await?;
        return Ok((existing_id, first_src));
    }

    let now = chrono::Utc::now().to_rfc3339();
    let title = str_field(&snapshot, "title", &record.title);
    let image = str_field(&snapshot, "image", &record.image);
    let category = str_field(&snapshot, "category_name", &record.category_name);
    let weight_kg = opt_pos(snapshot_or(
        &snapshot,
        "weight_kg",
        record.weight_g.map(|g| g as f64 / 1000.0).unwrap_or(0.0),
    ));
    let source_status = if record.stage == GateStage::PreSource {
        "pending"
    } else {
        "partial"
    };
    let blue_score = record.blue_ocean_score.and_then(|d| d.to_f64());

    let sql = "INSERT INTO collected_products \
         (task_id, task_name, image, title, ozon_url, sku, price_basis, collection_price, \
          follow_seller_count, follow_lowest_price, category_name, ozon_category_id, \
          weight_kg, length_cm, width_cm, height_cm, delivery_scope, origin_country, \
          source_status, source_price, listing_status, is_manual_override, manual_override_reason, \
          collected_at, monthly_sales, monthly_sales_rub, return_cancel_rate, platform, \
          deal_price_rub, deal_price_cny, deal_price_source, breakeven_price, \
          profit_margin, hypothetical_margin, blue_ocean_score, blue_ocean_grade, blue_ocean_detail) \
         VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19,?20,?21,?22,?23,?24,?25,?26,?27,?28,?29,?30,?31,?32,?33,?34,?35,?36,?37)";
    let params = vec![
        json!(record.task_id),
        json!(record.task_name),
        json!(image),
        json!(title),
        json!(url),
        json!(sku),
        json!("deal_price"),
        json!(record
            .listing_price
            .amount
            .to_f64()
            .unwrap_or_else(|| num_field(&snapshot, "price"))),
        json!(record.competition_count),
        json!(num_field(&snapshot, "follow_lowest")),
        json!(category),
        json!(snapshot
            .get("category_id")
            .and_then(Value::as_i64)
            .unwrap_or(0)),
        json!(weight_kg),
        json!(opt_pos(num_field(&snapshot, "length_cm"))),
        json!(opt_pos(num_field(&snapshot, "width_cm"))),
        json!(opt_pos(num_field(&snapshot, "height_cm"))),
        json!(str_field(&snapshot, "delivery_scope", "")),
        json!(str_field(&snapshot, "origin_country", "")),
        json!(source_status),
        json!(0.0),
        json!("pending"),
        json!(1),
        json!(reason),
        json!(now),
        json!(record.monthly_sales),
        json!(num_field(&snapshot, "monthly_sales_rub")),
        json!(record.return_cancel_rate.and_then(|d| d.to_f64())),
        json!(record.platform.as_str()),
        json!(record.deal_price.and_then(|m| m.amount.to_f64())),
        json!(record.deal_price_cny.and_then(|m| m.amount.to_f64())),
        json!(record.deal_price_source),
        json!(record
            .breakeven_price_cny
            .and_then(|m| m.amount.to_f64())
            .unwrap_or(0.0)),
        json!(record
            .expected_margin_at_deal
            .and_then(|d| d.to_f64())
            .unwrap_or(0.0)),
        json!(record.hypothetical_margin.and_then(|d| d.to_f64())),
        json!(blue_score),
        json!(record.blue_ocean_grade),
        json!(if record.blue_ocean_detail_json.is_empty() {
            "{}"
        } else {
            record.blue_ocean_detail_json.as_str()
        }),
    ];
    let product_id = blocking::execute_vals(sql.to_string(), params)
        .await
        .map_err(|e| format!("写入捞回商品失败：{e}"))?;
    let first_src = insert_sources(product_id, &record.best_source_json).await?;
    Ok((product_id, first_src))
}

async fn insert_sources(product_id: i64, raw: &str) -> Result<Option<SourceProduct>, String> {
    if raw.trim().is_empty() {
        return Ok(None);
    }
    let sources: Value =
        serde_json::from_str(raw).map_err(|e| format!("解析最优货源快照失败：{e}"))?;
    let Some(items) = sources.as_array() else {
        return Ok(None);
    };
    let existing = blocking::query_vals(
        "SELECT COUNT(1) AS cnt FROM product_sources WHERE product_id = ?".to_string(),
        vec![json!(product_id)],
    )
    .await
    .map_err(|e| format!("检查已写入货源失败：{e}"))?;
    let already_has = existing
        .first()
        .and_then(|r| r.get("cnt"))
        .and_then(Value::as_i64)
        .unwrap_or(0)
        > 0;

    let mut first_src: Option<SourceProduct> = None;
    for (idx, item) in items.iter().enumerate() {
        let link = item.get("link").and_then(Value::as_str).unwrap_or("");
        if link.is_empty() {
            continue;
        }
        let price = num_field(item, "price");
        let freight = num_field(item, "freight_price");
        let weight = num_field(item, "weight_kg");
        let length = num_field(item, "length_cm");
        let width = num_field(item, "width_cm");
        let height = num_field(item, "height_cm");
        let spec = str_field(item, "spec", "");
        let product_name = str_field(item, "product_name", &spec);
        let image = str_field(item, "image", "");
        let platform = str_field(item, "platform", "1688");
        let monthly_sales = item
            .get("monthly_sales")
            .and_then(Value::as_i64)
            .unwrap_or(0);
        let stock = item.get("stock").and_then(Value::as_i64).unwrap_or(0);
        let moq = item.get("moq").and_then(Value::as_i64).unwrap_or(1);
        let selected = if idx == 0 { 1 } else { 0 };

        if !already_has {
            blocking::execute_vals(
                "INSERT INTO product_sources \
                 (product_id, image, spec, monthly_sales, price, moq, link, selected, platform, \
                  freight_price, weight_kg, length_cm, width_cm, height_cm) \
                 VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14)"
                    .to_string(),
                vec![
                    json!(product_id),
                    json!(image),
                    json!(spec),
                    json!(monthly_sales),
                    json!(price),
                    json!(moq),
                    json!(link),
                    json!(selected),
                    json!(platform),
                    json!(opt_pos(freight)),
                    json!(opt_pos(weight)),
                    json!(opt_pos(length)),
                    json!(opt_pos(width)),
                    json!(opt_pos(height)),
                ],
            )
            .await
            .map_err(|e| format!("写入捞回货源失败：{e}"))?;
        }

        if first_src.is_none() {
            first_src = Some(SourceProduct {
                platform,
                product_name,
                spec,
                image,
                monthly_sales,
                price,
                stock,
                moq,
                link: link.to_string(),
                freight_price: freight,
                weight_kg: weight,
                length_cm: length,
                width_cm: width,
                height_cm: height,
                ..Default::default()
            });
        }
    }
    Ok(first_src)
}

fn snapshot_or(snapshot: &Value, key: &str, fallback: f64) -> f64 {
    let v = num_field(snapshot, key);
    if v > 0.0 {
        v
    } else {
        fallback
    }
}

fn opt_pos(v: f64) -> Option<f64> {
    (v.is_finite() && v > 0.0).then_some(v)
}

/// 从快照取字符串字段，缺失时回退到拦截记录字段。
pub(crate) fn str_field(snapshot: &Value, key: &str, fallback: &str) -> String {
    snapshot
        .get(key)
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .unwrap_or(fallback)
        .to_string()
}

/// 从货源对象取数值字段（兼容字符串与数字）。
pub(crate) fn num_field(item: &Value, key: &str) -> f64 {
    match item.get(key) {
        Some(Value::Number(n)) => n.as_f64().unwrap_or(0.0),
        Some(Value::String(s)) => s.parse().unwrap_or(0.0),
        _ => 0.0,
    }
}
