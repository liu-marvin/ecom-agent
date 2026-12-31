//! Ozon 多变体（多规格）解析。
//!
//! 把 PDP 的 `variants[]` 从「塞进 JSON 列的扁平数据」转成结构化 `Vec<Sku>`，
//! 使其可按 `(product_id, sku_id)` 查询、逐规格比价与核库存。

use serde_json::Value;

use crate::domain::Sku;

/// 把 Ozon PDP 的 `variants`（多规格 / 多变体）解析成结构化 `Vec<Sku>`。
///
/// 输入来自 `extract_ozon_pdp_fields.js` 产出的 `variants[]` 元素，形状（见探针源码）：
/// `{ sku, name, price, originalPrice, coverImage, images[], availability, active, link, aspectValues{维度:值} }`。
/// 解析采取防御式：缺字段用空值/默认，单条畸形不影响整体；无法解析出 `sku` 的元素直接跳过。
///
/// 这是 R3「多 SKU 真正填充」的核心：把此前塞进 `collected_products.ozon_variants` JSON 列的
/// 扁平数据，转成可按 `(product_id, sku_id)` 查询、可逐规格比价/库存的结构化记录。
pub fn parse_ozon_variants(variants: &[Value]) -> Vec<Sku> {
    let mut out = Vec::with_capacity(variants.len());
    for v in variants {
        let obj = match v.as_object() {
            Some(o) => o,
            None => continue,
        };
        let sku_id = obj
            .get("sku")
            .and_then(|x| x.as_str().map(|s| s.to_string()))
            .or_else(|| {
                obj.get("sku")
                    .and_then(|x| x.as_i64())
                    .map(|n| n.to_string())
            })
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        let sku_id = match sku_id {
            Some(s) => s,
            None => continue, // 无平台 SKU 的变体无法落库，跳过
        };

        let get_f = |k: &str| -> f64 {
            obj.get(k)
                .and_then(|x| x.as_f64())
                .or_else(|| obj.get(k).and_then(|x| x.as_i64()).map(|n| n as f64))
                .unwrap_or(0.0)
        };
        let get_s = |k: &str| -> String {
            obj.get(k)
                .and_then(|x| x.as_str())
                .unwrap_or("")
                .to_string()
        };

        // 维度映射：Ozon 用俄文/英文/中文键，兼容常见写法。
        let aspect_values = obj
            .get("aspectValues")
            .and_then(|x| x.as_object())
            .cloned()
            .unwrap_or_default();
        let pick = |keys: &[&str]| -> String {
            for k in keys {
                if let Some(v) = aspect_values.get(*k) {
                    let s = match v {
                        Value::String(s) => s.clone(),
                        other => other.to_string(),
                    };
                    if !s.trim().is_empty() {
                        return s;
                    }
                }
            }
            String::new()
        };
        let color = pick(&["Цвет", "Color", "color", "颜色"]);
        let size = pick(&["Размер", "Size", "size", "尺寸"]);
        let material = pick(&["Материал", "Material", "material", "材质"]);

        // 名称：优先 name 字段；否则用维度值拼接，保证可读。
        let mut name = get_s("name");
        if name.trim().is_empty() {
            let parts: Vec<String> = [color.clone(), size.clone(), material.clone()]
                .into_iter()
                .filter(|s| !s.trim().is_empty())
                .collect();
            name = parts.join(" / ");
        }

        // 图片：优先 coverImage，其次 images[0]。
        let cover = get_s("coverImage");
        let images: Vec<String> = obj
            .get("images")
            .and_then(|x| x.as_array())
            .map(|a| {
                a.iter()
                    .filter_map(|x| x.as_str().map(|s| s.to_string()))
                    .filter(|s| !s.is_empty())
                    .collect()
            })
            .unwrap_or_default();
        let image = if !cover.is_empty() {
            cover
        } else {
            images.first().cloned().unwrap_or_default()
        };

        // 库存：Ozon 用 availability 文本或 active 布尔，无法量化时记 -1（未采到，区别于真实 0）。
        let stock = if obj.get("active").and_then(|x| x.as_bool()) == Some(false) {
            0
        } else {
            -1
        };

        // 把未单独建模的维度也保留进 attributes，不丢信息。
        let mut attrs = serde_json::Map::new();
        for (k, val) in aspect_values.iter() {
            if k == "Цвет" || k == "Color" || k == "color" || k == "颜色" {
                continue;
            }
            if k == "Размер" || k == "Size" || k == "size" || k == "尺寸" {
                continue;
            }
            // 材质等维度仍保留进 attributes —— Sku 无独立 material 字段，跳过会丢信息。
            attrs.insert(k.clone(), val.clone());
        }

        out.push(Sku {
            sku_id,
            sku_name: name,
            barcode: String::new(),
            image,
            images,
            purchase_price: 0.0,
            price: get_f("price"),
            old_price: get_f("originalPrice"),
            color_name: color.clone(),
            color,
            size,
            // 变体自身规格（探针补齐或逐子 SKU 页面补采）；未采到时为 0，与表默认一致。
            weight_g: get_f("weightG").max(get_f("weight_g")),
            length_mm: get_f("lengthMm").max(get_f("length_mm")),
            width_mm: get_f("widthMm").max(get_f("width_mm")),
            height_mm: get_f("heightMm").max(get_f("height_mm")),
            stock,
            attributes: Value::Object(attrs),
        });
    }
    out
}
