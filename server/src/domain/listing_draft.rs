//! 上架草稿领域实体。
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ListingDraft {
    pub id: i64,
    pub product_id: i64,
    pub shop_id: i64,
    pub offer_id: String,
    pub name: String,
    pub description: String,
    pub bullets: Vec<String>,
    pub description_category_id: i64,
    pub type_id: i64,
    pub price: f64,
    pub old_price: f64,
    pub currency_code: String,
    pub vat: f64,
    pub barcode: String,
    pub images: Vec<String>,
    pub primary_image: String,
    pub attributes: Value,
    pub complex_attributes: Value,
    pub dimensions: Value,
    pub status: String,
    pub error_message: String,
    pub ozon_task_id: String,
    pub ozon_product_id: String,
    pub ozon_sku: String,
    pub raw: Value,
}

impl ListingDraft {
    pub fn from_value(v: &Value) -> Self {
        let obj = v.as_object();
        let get_str = |k: &str| {
            obj.and_then(|m| m.get(k))
                .and_then(|x| x.as_str())
                .unwrap_or("")
                .to_string()
        };
        let get_i64 = |k: &str| {
            obj.and_then(|m| m.get(k))
                .and_then(|x| x.as_i64())
                .unwrap_or(0)
        };
        let get_f64 = |k: &str| {
            obj.and_then(|m| m.get(k))
                .and_then(|x| x.as_f64())
                .unwrap_or(0.0)
        };
        let get_str_arr = |k: &str| {
            obj.and_then(|m| m.get(k))
                .and_then(|x| x.as_array())
                .map(|a| {
                    a.iter()
                        .filter_map(|v| v.as_str().map(|s| s.to_string()))
                        .collect()
                })
                .unwrap_or_default()
        };
        Self {
            id: get_i64("id"),
            product_id: get_i64("product_id"),
            shop_id: get_i64("shop_id"),
            offer_id: get_str("offer_id"),
            name: get_str("name"),
            description: get_str("description"),
            bullets: get_str_arr("bullets"),
            description_category_id: get_i64("description_category_id"),
            type_id: get_i64("type_id"),
            price: get_f64("price"),
            old_price: get_f64("old_price"),
            currency_code: get_str("currency_code"),
            vat: get_f64("vat"),
            barcode: get_str("barcode"),
            images: get_str_arr("images"),
            primary_image: get_str("primary_image"),
            attributes: obj
                .and_then(|m| m.get("attributes"))
                .cloned()
                .unwrap_or(Value::Array(vec![])),
            complex_attributes: obj
                .and_then(|m| m.get("complex_attributes"))
                .cloned()
                .unwrap_or(Value::Array(vec![])),
            dimensions: obj
                .and_then(|m| m.get("dimensions"))
                .cloned()
                .unwrap_or(Value::Object(Default::default())),
            status: get_str("status"),
            error_message: get_str("error_message"),
            ozon_task_id: get_str("ozon_task_id"),
            ozon_product_id: get_str("ozon_product_id"),
            ozon_sku: get_str("ozon_sku"),
            raw: v.clone(),
        }
    }
}
