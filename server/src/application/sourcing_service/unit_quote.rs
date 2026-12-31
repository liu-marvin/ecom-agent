//! 将旧采集 DTO 转成纯单件报价；统一应用到主采集、补搜与手动选源。
use crate::domain::relevance::RelevanceContext;
use crate::source_collector::{SourceFindResult, SourceProduct};
use rust_decimal::{prelude::FromPrimitive, Decimal};
use selection_core::unit_quote::{pick, Demand, Quote};

// 只合并本 SKU 的规格属性，排除商品编号、兼容平台和其他变体列表。
fn append_spec(text: &mut String, name: &str, value: &str) {
    let key = name.trim().to_lowercase();
    if value.trim().is_empty() {
        return;
    }
    let unit = if key.contains("гб") || key.contains("gb") {
        "GB"
    } else if key.contains("мб") || key.contains("mb") {
        "MB"
    } else if key.contains("мач") || key.contains("ма·ч") {
        "mAh"
    } else {
        ""
    };
    if [
        "цвет",
        "颜色",
        "color",
        "модель",
        "型号",
        "model",
        "процессор",
        "芯片",
        "cpu",
        "памят",
        "объем накопителя",
        "объём накопителя",
        "容量",
        "内存",
        "storage",
        "ram",
        "аккумулятор",
        "电池",
        "размер",
        "尺寸",
    ]
    .iter()
    .any(|k| key.contains(k))
    {
        text.push(' ');
        text.push_str(value.trim());
        if value.trim().parse::<f64>().is_ok() {
            text.push_str(unit);
        }
    }
}

fn raw_value(v: &serde_json::Value) -> String {
    match v {
        serde_json::Value::String(s) => s.clone(),
        serde_json::Value::Number(n) => n.to_string(),
        serde_json::Value::Array(a) => a.iter().map(raw_value).collect::<Vec<_>>().join(" "),
        _ => String::new(),
    }
}

pub(crate) fn item_target(it: &crate::collectors::RawOzonItem) -> String {
    let mut target = it.title.clone();
    if let Some(pdp) = &it.pdp {
        for row in &pdp.characteristics {
            append_spec(
                &mut target,
                row["name"].as_str().unwrap_or_default(),
                &raw_value(&row["value"]),
            );
        }
    }
    target
}

pub(crate) fn stored_target(product: &serde_json::Value, title: &str) -> String {
    let mut target = title.to_owned();
    for key in ["characteristics", "characteristics_all", "attributes"] {
        let data = &product[key];
        let parsed = data
            .as_str()
            .and_then(|s| serde_json::from_str::<serde_json::Value>(s).ok());
        let data = parsed.as_ref().unwrap_or(data);
        if let Some(map) = data.get("raw").unwrap_or(data).as_object() {
            for (k, v) in map {
                append_spec(&mut target, k, &raw_value(v));
            }
        }
        if let Some(rows) = data.as_array() {
            for row in rows {
                append_spec(
                    &mut target,
                    row["name"].as_str().unwrap_or_default(),
                    &raw_value(&row["value"]),
                );
            }
        }
    }
    target
}

pub(crate) fn bind(title: &str, brand: &str, sp: &mut SourceProduct) -> Result<(), &'static str> {
    let heading = format!(
        "{} {} {}",
        sp.product_name,
        sp.spec,
        sp.description.lines().next().unwrap_or_default()
    );
    let money = |p| Decimal::from_f64(p).unwrap_or_default();
    let quotes = if sp.skus.is_empty() {
        vec![Quote {
            spec: &sp.spec,
            minimum: sp.moq,
            stock: Some(sp.stock),
            price: money(sp.price),
        }]
    } else {
        sp.skus
            .iter()
            .map(|s| Quote {
                spec: &s.spec,
                minimum: s.moq,
                stock: s.stock,
                price: money(s.price),
            })
            .collect()
    };
    let idx = pick(Demand { title, brand }, &heading, sp.moq, &quotes)?;
    if let Some(row) = sp.skus.get(idx) {
        sp.price = row.price;
        sp.stock = row.stock.unwrap_or_default();
        sp.moq = 1;
        for (i, s) in sp.skus.iter_mut().enumerate() {
            s.selected = i == idx;
        }
    }
    Ok(())
}

pub(crate) fn for_product(
    product: &serde_json::Value,
    sp: &mut SourceProduct,
) -> Result<(), String> {
    let ctx = RelevanceContext::from_product_row(product, 1.0);
    bind(&stored_target(product, &ctx.title), &ctx.brand, sp)
        .map_err(|e| format!("单件采购校验失败：{e}"))
}

pub(crate) fn filter(
    mut rows: Vec<SourceFindResult>,
    ctx: &RelevanceContext,
    logs: &mut Vec<String>,
) -> Vec<SourceFindResult> {
    rows.retain_mut(|r| {
        let SourceFindResult::Found(sp) = r else {
            return true;
        };
        if let Err(reason) = bind(&ctx.title, &ctx.brand, sp) {
            logs.push(format!(
                "[单件采购] 排除：{}，起批={}，{}",
                reason, sp.moq, sp.product_name
            ));
            return false;
        }
        true
    });
    rows
}

impl From<&crate::domain::source::Source> for SourceProduct {
    fn from(sel: &crate::domain::source::Source) -> Self {
        SourceProduct {
            platform: if sel.platform.is_empty() {
                "1688".to_string()
            } else {
                sel.platform.clone()
            },
            product_name: sel.product_name.clone(),
            spec: sel.spec.clone(),
            image: sel.image.clone(),
            description: sel.description.clone(),
            images: sel.images.clone(),
            monthly_sales: sel.monthly_sales,
            price: sel.price,
            stock: sel.stock,
            moq: sel.moq,
            link: sel.link.clone(),
            freight_price: sel.freight_price.unwrap_or(0.0),
            weight_kg: sel.weight_kg.unwrap_or(0.0),
            length_cm: sel.length_cm.unwrap_or(0.0),
            width_cm: sel.width_cm.unwrap_or(0.0),
            height_cm: sel.height_cm.unwrap_or(0.0),
            shipping_time: sel.shipping_time.clone(),
            reference_images: sel.reference_images.clone(),
            skus: sel.skus.clone(),
        }
    }
}

pub(crate) async fn selected_price(
    pid: i64,
    product: &serde_json::Value,
) -> Result<Option<f64>, String> {
    use crate::persistence::repositories::{RusqliteSourceRepository, SourceRepository};
    let rows = RusqliteSourceRepository::list_for_product(pid)
        .await
        .map_err(|e| format!("读取货源失败：{e}"))?;
    let mut selected = rows.iter().filter(|s| s.selected == 1);
    let Some(row) = selected.next() else {
        return Ok(None);
    };
    if selected.next().is_some() {
        return Err("存在多个选中货源，请重新选源".into());
    }
    let mut sp = SourceProduct::from(row);
    for_product(product, &mut sp)?;
    Ok(Some(sp.price))
}

pub(crate) async fn check_listing(pid: i64, product: &serde_json::Value) -> Result<(), String> {
    let basis = crate::application::offer_stats::product_quote(product)
        .ok_or("主价或跟卖价缺失，不能刊登")?;
    let rate = crate::exchange::current_rate();
    if rate <= 0.0 || product["my_price"].as_f64().is_none_or(|price| (price - basis * rate).abs() >= 0.005)
        || product["price_basis"] != "follow_lowest"
        || product["profit_margin"].as_f64().is_none_or(|m| m <= 0.0)
    {
        return Err("请先按主价和跟卖价中的较低价重新核价，亏损商品不能跟卖".into());
    }
    let audit = &product["follow_audit"];
    if audit["matches_saved"] != true {
        return Err("跟卖售价、单件成本或利润与重新核算结果不一致".into());
    }
    let task = crate::application::task_service::TaskService::get(product["task_id"].as_i64().ok_or("缺少任务")?)
        .await.ok_or("任务不存在")?;
    let minimum = task["min_profit_margin"].as_f64().ok_or("任务利润门槛缺失")?;
    if product["profit_margin"].as_f64().is_none_or(|m| m < minimum) {
        return Err("复核利润未达到任务门槛".into());
    }
    let cost = selected_price(pid, product)
        .await?
        .ok_or("没有已选单件货源，请先选源")?;
    if product["source_price"]
        .as_f64()
        .is_none_or(|p| (p - cost).abs() >= 0.005)
    {
        return Err("采购成本与目标规格单价不一致，请重新核价".into());
    }
    Ok(())
}

#[cfg(test)]
#[path = "tests_unit_quote.rs"]
mod tests;
