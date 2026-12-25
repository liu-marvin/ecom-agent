//! 多 SKU 变体展开（重写于 2026-11-07）。
//!
//! # 为什么不是 `variants` 字段
//!
//! `/v3/product/import` 的 item 字段表里**没有** `variants`。旧实现把两个 SKU
//! 塞进 `items[0].variants`，Ozon 静默忽略，后台永远只有一张单 SKU 卡片。
//!
//! Ozon 官方文档：「为连接两张卡片，请对每张卡片在 `attributes` 中传递相同的
//! `9048`；这些卡片除了大小或颜色外的所有属性都必须匹配」。属性 `9048` 的说明也写明：
//! 相同 9048 + 相同 Тип/Бренд + 至少一个变体属性（如 `10096 Цвет товара`）取值不同，
//! 才会合并成同一张卡片下的多个 SKU。
//!
//! 因此正确做法是把每个 SKU 作为 `items` 数组里的**独立 item** 提交：复制主商品
//! 公共字段，覆盖 offer_id / 条码 / 图片 / 价格，并各自带不同的颜色字典值。

use serde_json::{json, Value};

use super::ozon_content::{variant_color_id, ATTR_COLOR, ATTR_MODEL_GROUP};
use super::ozon_price::{ozon_old_price_string, ozon_price_string};

/// 展开变体：无变体 → 单个 item；有变体 → 每个 SKU 一个 item。
///
/// 与 `base.offer_id` 相同的变体用于更新已有主商品；若一个都不匹配，
/// 仍保留 base 作为独立 item，避免把主商品弄丢。
pub(crate) fn expand_variant_items(base: &Value, variants: &[Value]) -> Vec<Value> {
    if variants.is_empty() {
        return vec![base.clone()];
    }
    // Ozon 合并的硬条件：所有 item 都要有相同的 9048。缺失时合并不会发生，
    // 提前告警，避免用户又看到「只上了 1 个 SKU」。
    let has_model = base
        .get("attributes")
        .and_then(|x| x.as_array())
        .map(|arr| {
            arr.iter()
                .any(|a| a.get("id").and_then(|y| y.as_i64()) == Some(ATTR_MODEL_GROUP))
        })
        .unwrap_or(false);
    if !has_model {
        log::warn!("[listing] 多 SKU 提交但缺 9048「Название модели」，Ozon 不会合并成同一张卡片");
    }
    let base_offer = base
        .get("offer_id")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();

    // 补齐缺失的 offer_id：首个无货号的变体继承主商品货号（更新已存在商品），
    // 其余生成 `<主货号>-vN`。Ozon 要求每个 item 的 offer_id 唯一。
    let mut ordered: Vec<Value> = Vec::new();
    for (idx, v) in variants.iter().enumerate() {
        let mut vv = v.clone();
        if vv
            .get("offer_id")
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .is_empty()
        {
            let generated = if idx == 0 && !base_offer.is_empty() {
                base_offer.clone()
            } else {
                format!("{}-v{}", base_offer, idx + 1)
            };
            vv["offer_id"] = json!(generated);
        }
        ordered.push(vv);
    }
    // 显式带主货号的变体排到第一条；其余按原顺序、按 offer_id 去重。
    if let Some(pos) = ordered
        .iter()
        .position(|v| v.get("offer_id").and_then(|x| x.as_str()) == Some(base_offer.as_str()))
    {
        if pos > 0 {
            let main = ordered.remove(pos);
            ordered.insert(0, main);
        }
    }
    let mut seen: Vec<String> = Vec::new();
    ordered.retain(|v| {
        let oid = v
            .get("offer_id")
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .to_string();
        if seen.contains(&oid) {
            false
        } else {
            seen.push(oid);
            true
        }
    });

    let mut items: Vec<Value> = Vec::new();
    let first_is_base = ordered.first().map_or(false, |v| {
        v.get("offer_id").and_then(|x| x.as_str()) == Some(base_offer.as_str())
    });
    if !first_is_base {
        items.push(base.clone());
    }
    for v in &ordered {
        items.push(apply_variant(base, v));
    }
    items
}

/// 复制主 item，按单个 SKU 覆盖差异字段并挂上颜色属性。
fn apply_variant(base: &Value, v: &Value) -> Value {
    let mut item = base.clone();
    let Some(obj) = item.as_object_mut() else {
        return item;
    };
    // 顶层 `variants` 是 Ozon 不认识的字段，确保不残留。
    obj.remove("variants");
    for key in ["offer_id", "barcode"] {
        if let Some(s) = v
            .get(key)
            .and_then(|x| x.as_str())
            .filter(|s| !s.is_empty())
        {
            obj.insert(key.to_string(), json!(s));
        }
    }
    // 图片：优先 SKU 自带图，回落主图。
    let images: Vec<String> = v
        .get("images")
        .and_then(|x| x.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|x| x.as_str().map(str::to_string))
                .collect()
        })
        .filter(|a: &Vec<String>| !a.is_empty())
        .or_else(|| {
            v.get("image")
                .and_then(|x| x.as_str())
                .filter(|s| !s.is_empty())
                .map(|s| vec![s.to_string()])
        })
        .unwrap_or_default();
    if !images.is_empty() {
        obj.insert("images".to_string(), json!(images));
        obj.insert("primary_image".to_string(), json!(images[0]));
    }
    // 价格字段必须是字符串（Ozon code=3 会拒数字）；划线价低于售价时回落 "0"。
    if let Some(n) = v.get("price").and_then(number_value).filter(|&n| n > 0.0) {
        obj.insert(
            "price".to_string(),
            json!(ozon_price_string(Some(&json!(n)))),
        );
        obj.insert(
            "old_price".to_string(),
            json!(ozon_old_price_string(v.get("old_price"), n)),
        );
    }
    // 尺寸/重量：SKU 单独给值时覆盖主商品。
    for (key, top) in [
        ("weight_g", "weight"),
        ("length_mm", "depth"),
        ("width_mm", "width"),
        ("height_mm", "height"),
    ] {
        if let Some(n) = v.get(key).and_then(|x| x.as_f64()).filter(|&n| n > 0.0) {
            obj.insert(top.to_string(), json!(n));
        }
    }

    // 颜色：字典 ID + 原文。查不到字典时不提交该属性（避免乱填被 Ozon 拒）。
    let mut attrs: Vec<Value> = base
        .get("attributes")
        .and_then(|x| x.as_array())
        .cloned()
        .unwrap_or_default();
    attrs.retain(|a| a.get("id").and_then(|x| x.as_i64()) != Some(ATTR_COLOR));
    if let Some(raw) = color_name(v) {
        let normalized = normalize_color_text(&raw);
        match variant_color_id(&raw) {
            Some(id) => attrs.push(json!({
                "complex_id": 0,
                "id": ATTR_COLOR,
                "values": [{ "dictionary_value_id": id, "value": normalized }],
            })),
            None => log::warn!(
                "[listing] 颜色「{}」不在 Ozon 字典中，跳过 10096（该 SKU 不会并入卡片）",
                raw
            ),
        }
    }
    obj.insert("attributes".to_string(), json!(attrs));
    item
}

/// SKU 颜色来源：color_name → color → sku_name（「Цвет: фиолетовый」）。
fn color_name(v: &Value) -> Option<String> {
    ["color_name", "color", "sku_name"].iter().find_map(|k| {
        v.get(k)
            .and_then(|x| x.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    })
}

/// 「Цвет: фиолетовый」→「фиолетовый」。
fn normalize_color_text(raw: &str) -> String {
    match raw.find(':') {
        Some(pos) if raw[..pos].to_lowercase().contains("цвет") => {
            raw[pos + 1..].trim().to_string()
        }
        _ => raw.trim().to_string(),
    }
}

/// 价格可能是 REAL 或字符串（SKU 子表 / AI 写回两种形态）。
fn number_value(v: &Value) -> Option<f64> {
    v.as_f64()
        .or_else(|| v.as_str().and_then(|s| s.trim().parse::<f64>().ok()))
}
