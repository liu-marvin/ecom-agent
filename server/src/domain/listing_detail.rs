//! 商品详情扩展值对象：用于"补全 Ozon / TK 等平台详情"而不撑宽 `collected_products` 宽表。
//!
//! 痛点（R3）：当前补全详情就往 `Product` 加列，再由 `db.rs::ensure_columns` 手写
//! `ALTER TABLE` 补列（`docs/EXTENSIBILITY-PLAN.md` §3）。本对象把平台相关详情按
//! `(product_id, platform)` 挂接，结构化字段放 `data`，未建模字段放 `raw` 兜底。
//! 新增平台详情或补全字段时，只改映射逻辑，不动 `Product` 与 schema。
//!
//! 持久化见 `persistence::repositories::ListingDetailRepository`（`listing_details` 表）。
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ListingDetail {
    pub product_id: i64,
    /// 平台标识："ozon" / "tk" / "noon" ...
    pub platform: String,
    /// 平台相关详情（品牌、类目、属性、图文、视频、面包屑等结构化字段）。
    pub data: Value,
    /// 未建模字段兜底，保证 round-trip 不丢字段。
    pub raw: Value,
}

impl ListingDetail {
    pub fn from_value(v: &Value) -> Self {
        let obj = v.as_object();
        let get_i64 = |k: &str| -> i64 {
            obj.and_then(|m| m.get(k))
                .and_then(|x| x.as_i64())
                .unwrap_or(0)
        };
        let get_str = |k: &str| -> String {
            obj.and_then(|m| m.get(k))
                .and_then(|x| x.as_str())
                .unwrap_or("")
                .to_string()
        };
        ListingDetail {
            product_id: get_i64("product_id"),
            platform: get_str("platform"),
            data: obj
                .and_then(|m| m.get("data"))
                .cloned()
                .unwrap_or(Value::Object(Map::new())),
            raw: obj
                .and_then(|m| m.get("raw"))
                .cloned()
                .unwrap_or(v.clone()),
        }
    }

    /// 返回完整行对象（与 `listing_details` 表列对应）。
    pub fn to_value(&self) -> Value {
        let mut m = Map::new();
        m.insert("product_id".into(), serde_json::json!(self.product_id));
        m.insert("platform".into(), Value::String(self.platform.clone()));
        m.insert(
            "data".into(),
            Value::String(serde_json::to_string(&self.data).unwrap_or_else(|_| "{}".into())),
        );
        m.insert("raw".into(), self.raw.clone());
        Value::Object(m)
    }
}

impl Default for ListingDetail {
    fn default() -> Self {
        ListingDetail {
            product_id: 0,
            platform: String::new(),
            data: Value::Object(Map::new()),
            raw: Value::Object(Map::new()),
        }
    }
}

#[cfg(test)]
#[path = "tests_listing_detail.rs"]
mod tests_listing_detail;
