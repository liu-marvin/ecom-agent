//! 货源领域实体：`product_sources` 表行映射。
//!
//! `raw: Value` 兜底策略（docs/refactor_m4_design.md §3.1 / §7.5）：
//! - `from_value(v)` 解析已建模字段，并把整行作为 `raw` 保存；
//! - `to_value()` 直接返回 `raw`，保证 round-trip 不丢字段。
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// 货源 SKU 明细：从 1688 详情页 SKU 表格/全局数据抽取的每个规格行的
/// 规格名、具体采购价、具体起批数量（MOQ）。`product_sources.sku_prices` 以 JSON 数组存储。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SourceSku {
    pub spec: String,
    pub price: f64,
    pub moq: i64,
    /// 本次选价是否采用该 SKU 作为主规格（配件/耗材 SKU 不会被选中）。
    /// serde(default) 保证历史 sku_prices 行反序列化为 false，零迁移兼容。
    #[serde(default)]
    pub selected: bool,
    /// 规格行独立库存；历史数据缺失不能套用其他颜色的库存。
    #[serde(default)]
    pub stock: Option<i64>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Source {
    pub id: i64,
    pub product_id: i64,
    pub image: String,
    pub description: String,
    pub images: Vec<String>,
    pub product_name: String,
    pub spec: String,
    pub monthly_sales: i64,
    pub price: f64,
    pub stock: i64,
    pub moq: i64,
    pub link: String,
    pub selected: i32,
    /// 货源平台：1688 / pdd。历史行该字段为空，不回填，由新一轮采集写入。
    pub platform: String,
    pub freight_price: Option<f64>,
    pub weight_kg: Option<f64>,
    pub length_cm: Option<f64>,
    pub width_cm: Option<f64>,
    pub height_cm: Option<f64>,
    pub shipping_time: String,
    pub reference_images: Vec<String>,
    /// 每个 SKU 的具体价格与起批数（1688 详情页 SKU 表格抽取）。空数组表示未解析到。
    pub skus: Vec<SourceSku>,
    /// 未建模列的兜底。
    pub raw: Value,
}

impl Source {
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
        let get_opt_f64 =
            |k: &str| -> Option<f64> { obj.and_then(|m| m.get(k)).and_then(|x| x.as_f64()) };
        Source {
            id: get_i64("id"),
            product_id: get_i64("product_id"),
            image: get_str("image"),
            description: get_str("description"),
            images: obj
                .and_then(|m| m.get("images"))
                .and_then(|x| x.as_str())
                .and_then(|s| serde_json::from_str::<Vec<String>>(s).ok())
                .unwrap_or_default(),
            product_name: get_str("product_name"),
            spec: get_str("spec"),
            monthly_sales: get_i64("monthly_sales"),
            price: get_f64("price"),
            stock: get_i64("stock"),
            moq: get_i64("moq"),
            link: get_str("link"),
            selected: get_i64("selected") as i32,
            platform: get_str("platform"),
            freight_price: get_opt_f64("freight_price"),
            weight_kg: get_opt_f64("weight_kg"),
            length_cm: get_opt_f64("length_cm"),
            width_cm: get_opt_f64("width_cm"),
            height_cm: get_opt_f64("height_cm"),
            shipping_time: get_str("shipping_time"),
            reference_images: obj
                .and_then(|m| m.get("reference_images"))
                .and_then(|x| x.as_str())
                .and_then(|s| serde_json::from_str::<Vec<String>>(s).ok())
                .unwrap_or_default(),
            skus: obj
                .and_then(|m| m.get("sku_prices"))
                // 查询层会展开 JSON 数组；旧接口仍可能传入字符串。
                .and_then(|x| match x {
                    Value::Array(_) => serde_json::from_value::<Vec<SourceSku>>(x.clone()).ok(),
                    Value::String(s) => serde_json::from_str::<Vec<SourceSku>>(s).ok(),
                    _ => None,
                })
                .unwrap_or_default(),
            raw: v.clone(),
        }
    }

    /// 返回完整行：`raw` 即原始 `SELECT *` 行，M4 阶段直接复用，不丢字段。
    pub fn to_value(&self) -> Value {
        self.raw.clone()
    }
}
