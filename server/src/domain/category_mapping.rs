//! 类目映射领域实体。
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CategoryMapping {
    pub id: i64,
    pub source_category: String,
    pub description_category_id: i64,
    pub type_id: i64,
    pub confidence: f64,
    pub manual_confirmed: bool,
    pub raw: Value,
}

impl CategoryMapping {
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
        Self {
            id: get_i64("id"),
            source_category: get_str("source_category"),
            description_category_id: get_i64("description_category_id"),
            type_id: get_i64("type_id"),
            confidence: get_f64("confidence"),
            manual_confirmed: obj
                .and_then(|m| m.get("manual_confirmed"))
                .and_then(|x| x.as_i64())
                .unwrap_or(0)
                == 1,
            raw: v.clone(),
        }
    }
}
