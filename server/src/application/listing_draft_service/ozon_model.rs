//! Ozon 主商品公共字段与尺寸单位换算。

use serde_json::{json, Value};

use super::ozon_price::{ozon_old_price_string, ozon_price_string, ozon_vat_string, price_to_f64};

/// Ozon 提交用的尺寸，统一为 mm / g。
pub(crate) struct OzonDimensions {
    pub(crate) length_mm: f64,
    pub(crate) width_mm: f64,
    pub(crate) height_mm: f64,
    pub(crate) weight_g: f64,
}

impl OzonDimensions {
    /// 读草稿 `dimensions`，统一换算为 mm / g；兼容旧版 cm / kg 字段。
    fn from_draft(draft: &Value) -> Self {
        let dim = draft.get("dimensions").cloned().unwrap_or(json!({}));
        Self {
            length_mm: measure(&dim, "length_mm", "length_cm", 10.0),
            width_mm: measure(&dim, "width_mm", "width_cm", 10.0),
            height_mm: measure(&dim, "height_mm", "height_cm", 10.0),
            weight_g: measure(&dim, "weight_g", "weight_kg", 1000.0),
        }
    }
}

/// 优先读新单位字段，缺失时用旧单位字段 × `scale` 换算；都没有则 0。
fn measure(dim: &Value, current: &str, legacy: &str, scale: f64) -> f64 {
    dim.get(current)
        .and_then(|v| v.as_f64())
        .or_else(|| dim.get(legacy).and_then(|v| v.as_f64()).map(|v| v * scale))
        .unwrap_or(0.0)
}

/// 主商品的公共字段；variants 缺省时回落到这些值。
pub(crate) struct BaseItem {
    pub(crate) offer_id: String,
    pub(crate) name: String,
    pub(crate) barcode: String,
    pub(crate) vat: Value,
    pub(crate) images: Value,
    pub(crate) primary_image: Value,
    pub(crate) price_num: f64,
    pub(crate) price_str: String,
    pub(crate) old_price_str: String,
    pub(crate) dims: OzonDimensions,
}

impl BaseItem {
    pub(crate) fn from_draft(draft: &Value) -> Self {
        let price_num = price_to_f64(draft.get("price"));
        Self {
            offer_id: str_field(draft, "offer_id"),
            name: str_field(draft, "name"),
            barcode: str_field(draft, "barcode"),
            // vat 归一化为 Ozon 字符串形态（"0"/"0.1"/"0.2"），本地百分数 10/20 会自动换算。
            vat: json!(ozon_vat_string(draft.get("vat"))),
            images: draft.get("images").cloned().unwrap_or(json!([])),
            primary_image: draft.get("primary_image").cloned().unwrap_or(json!("")),
            price_num,
            price_str: ozon_price_string(draft.get("price")),
            old_price_str: ozon_old_price_string(draft.get("old_price"), price_num),
            dims: OzonDimensions::from_draft(draft),
        }
    }
}

fn str_field(draft: &Value, key: &str) -> String {
    draft
        .get(key)
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string()
}
