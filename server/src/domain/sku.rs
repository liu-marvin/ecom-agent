//! SKU 值对象：商品的一个具体规格/变体（颜色 / 尺寸 / 价格 / 库存）。
//!
//! 字段对齐既有 `listing_draft_skus` 表的约定（`db.rs` SCHEMA），并补充采集侧需要的
//! 库存等字段。作为值对象，无独立身份，按内容相等；平台侧 SKU id 用 `String`
//! （Ozon 的 offer_id、TK 的 sku_id 等可能是非数字），与 `collected_products.sku`
//! （单一主 SKU，INTEGER，保留用于向后兼容去重）解耦。
//!
//! 多 SKU 改造（R3）的"缝"：采集端 `RawOzonItem` 给出 `skus: Vec<Sku>`，由
//! `ProductSkuRepository` 持久化到 `product_skus` 表，不再把变体塞进宽表或 JSON 列。
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Sku {
    /// 平台侧 SKU / offer id（Ozon offer_id、TK sku_id 等，可能非数字）。
    pub sku_id: String,
    pub sku_name: String,
    pub barcode: String,
    pub image: String,
    pub images: Vec<String>,
    pub purchase_price: f64,
    pub price: f64,
    pub old_price: f64,
    pub color_name: String,
    pub color: String,
    pub size: String,
    pub weight_g: f64,
    pub length_mm: f64,
    pub width_mm: f64,
    pub height_mm: f64,
    /// 采集侧可用库存。
    pub stock: i64,
    /// 平台 / 类目相关属性（颜色、尺码、材质等键值），未建模字段的兜底。
    pub attributes: Value,
}

impl Sku {
    pub fn from_value(v: &Value) -> Self {
        let obj = v.as_object();
        let get_str = |k: &str| -> String {
            obj.and_then(|m| m.get(k))
                .and_then(|x| x.as_str())
                .unwrap_or("")
                .to_string()
        };
        let get_i64 = |k: &str| -> i64 {
            obj.and_then(|m| m.get(k))
                .and_then(|x| x.as_i64())
                .unwrap_or(0)
        };
        let get_f64 = |k: &str| -> f64 {
            obj.and_then(|m| m.get(k))
                .and_then(|x| x.as_f64())
                .unwrap_or(0.0)
        };
        let get_opt_str_vec = |k: &str| -> Vec<String> {
            obj.and_then(|m| m.get(k))
                .and_then(|x| x.as_str())
                .and_then(|s| serde_json::from_str::<Vec<String>>(s).ok())
                .unwrap_or_default()
        };
        Sku {
            sku_id: get_str("sku_id"),
            sku_name: get_str("sku_name"),
            barcode: get_str("barcode"),
            image: get_str("image"),
            images: get_opt_str_vec("images"),
            purchase_price: get_f64("purchase_price"),
            price: get_f64("price"),
            old_price: get_f64("old_price"),
            color_name: get_str("color_name"),
            color: get_str("color"),
            size: get_str("size"),
            weight_g: get_f64("weight_g"),
            length_mm: get_f64("length_mm"),
            width_mm: get_f64("width_mm"),
            height_mm: get_f64("height_mm"),
            stock: get_i64("stock"),
            attributes: obj
                .and_then(|m| m.get("attributes"))
                .cloned()
                .unwrap_or(Value::Array(vec![])),
        }
    }

    /// 返回完整行对象（与 `listing_draft_skus` 列名一致，便于直插 `product_skus`）。
    pub fn to_value(&self) -> Value {
        let mut m = Map::new();
        m.insert("sku_id".into(), Value::String(self.sku_id.clone()));
        m.insert("sku_name".into(), Value::String(self.sku_name.clone()));
        m.insert("barcode".into(), Value::String(self.barcode.clone()));
        m.insert("image".into(), Value::String(self.image.clone()));
        m.insert(
            "images".into(),
            Value::String(serde_json::to_string(&self.images).unwrap_or_else(|_| "[]".into())),
        );
        m.insert(
            "purchase_price".into(),
            serde_json::json!(self.purchase_price),
        );
        m.insert("price".into(), serde_json::json!(self.price));
        m.insert("old_price".into(), serde_json::json!(self.old_price));
        m.insert("color_name".into(), Value::String(self.color_name.clone()));
        m.insert("color".into(), Value::String(self.color.clone()));
        m.insert("size".into(), Value::String(self.size.clone()));
        m.insert("weight_g".into(), serde_json::json!(self.weight_g));
        m.insert("length_mm".into(), serde_json::json!(self.length_mm));
        m.insert("width_mm".into(), serde_json::json!(self.width_mm));
        m.insert("height_mm".into(), serde_json::json!(self.height_mm));
        m.insert("stock".into(), serde_json::json!(self.stock));
        m.insert("attributes".into(), self.attributes.clone());
        Value::Object(m)
    }
}

impl Default for Sku {
    fn default() -> Self {
        Sku {
            sku_id: String::new(),
            sku_name: String::new(),
            barcode: String::new(),
            image: String::new(),
            images: Vec::new(),
            purchase_price: 0.0,
            price: 0.0,
            old_price: 0.0,
            color_name: String::new(),
            color: String::new(),
            size: String::new(),
            weight_g: 0.0,
            length_mm: 0.0,
            width_mm: 0.0,
            height_mm: 0.0,
            stock: 0,
            attributes: Value::Array(vec![]),
        }
    }
}

#[cfg(test)]
#[path = "tests_sku.rs"]
mod tests_sku;
