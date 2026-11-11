//! 店铺领域实体：`shops` 表行映射。
//!
//! `raw: Value` 兜底策略（docs/refactor_m4_design.md §3.1 / §7.5）：
//! - `from_value(v)` 解析已建模字段，并把整行作为 `raw` 保存；
//! - `to_value()` 直接返回 `raw`，保证 round-trip 不丢字段。
//! 视图字段 `has_key` 不入库，由服务层根据 `client_id`/`api_key` 是否为空计算。
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Shop {
    pub id: i64,
    pub name: String,
    pub client_id: String,
    pub api_key: String,
    pub created_at: Option<String>,
    /// 未建模列的兜底。
    pub raw: Value,
}

impl Shop {
    pub fn from_value(v: &Value) -> Self {
        let obj = v.as_object();
        let get_str = |k: &str| -> String {
            obj.and_then(|m| m.get(k))
                .and_then(|x| x.as_str())
                .unwrap_or("")
                .to_string()
        };
        let get_opt_str = |k: &str| -> Option<String> {
            obj.and_then(|m| m.get(k))
                .and_then(|x| x.as_str())
                .map(|s| s.to_string())
        };
        Shop {
            id: obj
                .and_then(|m| m.get("id"))
                .and_then(|x| x.as_i64())
                .unwrap_or(0),
            name: get_str("name"),
            client_id: get_str("client_id"),
            api_key: get_str("api_key"),
            created_at: get_opt_str("created_at"),
            raw: v.clone(),
        }
    }

    /// 返回完整行：`raw` 即原始 `SELECT *` 行，M4 阶段直接复用，不丢字段。
    pub fn to_value(&self) -> Value {
        self.raw.clone()
    }
}
