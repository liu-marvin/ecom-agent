//! Ozon 类目目录的**统一数据模型**：树节点与属性的归一化结构。
//!
//! # 为什么需要归一化层
//!
//! 两个数据源返回的 JSON 结构完全不同，字段名、类型、粒度都对不上：
//!
//! | | Seller API | Cookie（seller-ui 登录态） |
//! |---|---|---|
//! | 类目树端点 | `/v1/description-category/tree` | `/api/v1/seller-tree/get-by-company-id` |
//! | 中间节点 | `{description_category_id, category_name, children}` | `{descriptionCategoryId, descriptionCategoryName, nodes}` |
//! | 叶子节点 | `{type_name, type_id, children:[]}`（**无 cid**） | `{descriptionCategoryId, descriptionTypeId, nodes:{}}`（cid+tid 都有） |
//! | 属性端点 | `/v1/description-category/attribute` | `/api/v1/get-item-attribute-model` |
//! | 属性粒度 | 按 `(cid, type_id)` | 按 `cid`（请求体无 type_id） |
//! | 数值字段 | JSON number | **JSON string**（`id="8292"`、`sort_order="40"`） |
//! | 独有字段 | `is_important`、`complex_id` | `bool_flags`、`valid_symbols_mask` |
//!
//! 本模块把两者收敛为 [`CatalogNode`] / [`CatalogAttribute`]，落库时结构完全一致，
//! 仅 `source` 字段区分数据来源。
//!
//! # 字符串数值陷阱
//!
//! Cookie 源的数值字段以字符串返回，直接 `as_i64()` 会拿到 `None` 并静默变 0。
//! [`as_i64_loose`] 统一处理 number / string 两种形态，避免属性 id 被吞成 0。

use serde_json::{json, Value};

/// 数据来源标识（写入 `ozon_category_catalog.source`）。
pub const SOURCE_SELLER_API: &str = "seller_api";
/// 数据来源标识：Cookie / EgoLite 登录态抓取。
pub const SOURCE_SELLER_COOKIE: &str = "seller_cookie";

/// 宽松取 i64：兼容 JSON number 与数字字符串。
///
/// Cookie 源大量字段以字符串返回（`"8292"`），严格 `as_i64()` 会静默失败。
/// 非数字、布尔、null 一律返回 `None`，由调用方决定默认值。
pub fn as_i64_loose(v: Option<&Value>) -> Option<i64> {
    match v? {
        Value::Number(n) => n.as_i64(),
        Value::String(s) => s.trim().parse::<i64>().ok(),
        _ => None,
    }
}

/// 宽松取 f64：兼容 JSON number 与数字字符串（允许逗号小数点）。
pub fn as_f64_loose(v: Option<&Value>) -> Option<f64> {
    match v? {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().replace(',', ".").parse::<f64>().ok(),
        _ => None,
    }
}

/// 宽松取 bool：兼容 JSON bool、数字（0/1）与字符串（"true"/"1"）。
pub fn as_bool_loose(v: Option<&Value>) -> Option<bool> {
    match v? {
        Value::Bool(b) => Some(*b),
        Value::Number(n) => n.as_i64().map(|i| i != 0),
        Value::String(s) => match s.trim().to_ascii_lowercase().as_str() {
            "true" | "1" | "yes" => Some(true),
            "false" | "0" | "no" => Some(false),
            _ => None,
        },
        _ => None,
    }
}

/// 宽松取字符串：number/bool 也转成文本，避免字段丢失。
pub fn as_string_loose(v: Option<&Value>) -> String {
    match v {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        Some(Value::Bool(b)) => b.to_string(),
        _ => String::new(),
    }
}

/// 归一化后的类目树节点（一行 `ozon_category_catalog`）。
///
/// 复合主键是 `(description_category_id, type_id)`：Ozon 上架要求两者成对提交，
/// 且同一 cid 下可挂多个 type_id（实测 693 个 cid 有多个）。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CatalogNode {
    pub description_category_id: i64,
    /// 0 表示中间节点（不可挂商品）。
    pub type_id: i64,
    pub parent_category_id: i64,
    pub depth: i32,
    pub is_leaf: bool,
    pub disabled: bool,
    pub name_ru: String,
    pub name_zh: String,
    pub path_ru: String,
    pub path_zh: String,
    pub source: String,
}

impl CatalogNode {
    /// 是否为可挂商品的叶子（`type_id > 0`）。
    pub fn is_selectable(&self) -> bool {
        self.type_id > 0
    }

    /// 节点显示名（按语言回退：zh 缺失时回退 ru，反之亦然）。
    pub fn display_name(&self, lang: &str) -> &str {
        if lang == "zh" {
            if !self.name_zh.is_empty() {
                &self.name_zh
            } else {
                &self.name_ru
            }
        } else if !self.name_ru.is_empty() {
            &self.name_ru
        } else {
            &self.name_zh
        }
    }

    /// 节点路径（按语言回退）。
    pub fn display_path(&self, lang: &str) -> &str {
        if lang == "zh" {
            if !self.path_zh.is_empty() {
                &self.path_zh
            } else {
                &self.path_ru
            }
        } else if !self.path_ru.is_empty() {
            &self.path_ru
        } else {
            &self.path_zh
        }
    }
}

/// 归一化后的类目属性。
///
/// 字段集是两源并集：Seller API 独有的 `is_important` 在 Cookie 源填 false，
/// Cookie 独有的 `bool_flags` / `valid_symbols_mask` 在 Seller API 源填默认值。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CatalogAttribute {
    pub id: i64,
    pub name: String,
    pub key: String,
    /// 原始 `type` 字段（`String` / `Integer` / `Boolean` 等）。
    pub attr_type: String,
    pub is_required: bool,
    pub is_collection: bool,
    pub is_aspect: bool,
    /// 仅 Seller API 提供；Cookie 源恒为 false。
    pub is_important: bool,
    pub dictionary_id: i64,
    /// 字典值：`[{id, value}]`。
    pub dictionary_values: Vec<Value>,
    /// Seller API 叫 `complex_id`，Cookie 叫 `attribute_complex_id`。
    pub complex_id: i64,
    pub complex_name: String,
    pub group_id: i64,
    pub group_name: String,
    pub unit_id: i64,
    pub unit_name: String,
    pub min: f64,
    pub max: f64,
    pub min_length: i64,
    pub max_length: i64,
    pub max_value_count: i64,
    pub sort_order: i64,
    pub hint: String,
    pub tooltip: String,
    pub display_type: String,
    pub category_dependent: bool,
    pub is_model_attribute: bool,
    pub is_oversized: bool,
    pub is_fake_aspect: bool,
    pub is_main_aspect: bool,
    pub is_min_inclusive: bool,
    pub is_max_exclusive: bool,
    pub valid_symbols_mask: String,
    /// 保留原始 bool_flags 对象（Cookie 源独有），其余源为 `{}`。
    pub bool_flags: Value,
}

impl CatalogAttribute {
    /// 从 Seller API `/v1/description-category/attribute` 的单个属性对象归一化。
    pub fn from_seller_api(raw: &Value) -> Self {
        let mut a = Self::base(raw);
        a.complex_id = as_i64_loose(raw.get("complex_id"))
            .or_else(|| as_i64_loose(raw.get("attribute_complex_id")))
            .unwrap_or(0);
        a.is_important = as_bool_loose(raw.get("is_important")).unwrap_or(false);
        a
    }

    /// 从 Cookie `/api/v1/get-item-attribute-model` 的单个属性对象归一化。
    pub fn from_seller_cookie(raw: &Value) -> Self {
        let mut a = Self::base(raw);
        a.complex_id = as_i64_loose(raw.get("attribute_complex_id"))
            .or_else(|| as_i64_loose(raw.get("complex_id")))
            .unwrap_or(0);
        // Cookie 源无 is_important；保留字段但恒 false，读方不得据此判定「重要」。
        a.is_important = false;
        a
    }

    /// 两源共有的字段解析。
    fn base(raw: &Value) -> Self {
        Self {
            id: as_i64_loose(raw.get("id")).unwrap_or(0),
            name: as_string_loose(raw.get("name")),
            key: as_string_loose(raw.get("key")),
            attr_type: as_string_loose(raw.get("type")),
            is_required: as_bool_loose(raw.get("is_required")).unwrap_or(false),
            is_collection: as_bool_loose(raw.get("is_collection")).unwrap_or(false),
            is_aspect: as_bool_loose(raw.get("is_aspect")).unwrap_or(false),
            is_important: false,
            dictionary_id: as_i64_loose(raw.get("dictionary_id")).unwrap_or(0),
            dictionary_values: normalize_dictionary_values(raw.get("dictionary_values")),
            complex_id: 0,
            complex_name: as_string_loose(raw.get("complex_name")),
            group_id: as_i64_loose(raw.get("group_id")).unwrap_or(0),
            group_name: as_string_loose(raw.get("group_name")),
            unit_id: as_i64_loose(raw.get("unit_id")).unwrap_or(0),
            unit_name: as_string_loose(raw.get("unit_name")),
            min: as_f64_loose(raw.get("min")).unwrap_or(0.0),
            max: as_f64_loose(raw.get("max")).unwrap_or(0.0),
            min_length: as_i64_loose(raw.get("min_length")).unwrap_or(0),
            max_length: as_i64_loose(raw.get("max_length")).unwrap_or(0),
            max_value_count: as_i64_loose(raw.get("max_value_count")).unwrap_or(0),
            sort_order: as_i64_loose(raw.get("sort_order")).unwrap_or(0),
            hint: as_string_loose(raw.get("hint")),
            tooltip: as_string_loose(raw.get("tooltip")),
            display_type: as_string_loose(raw.get("display_type")),
            category_dependent: as_bool_loose(raw.get("category_dependent")).unwrap_or(false),
            is_model_attribute: as_bool_loose(raw.get("is_model_attribute")).unwrap_or(false),
            is_oversized: as_bool_loose(raw.get("is_oversized")).unwrap_or(false),
            is_fake_aspect: as_bool_loose(raw.get("is_fake_aspect")).unwrap_or(false),
            is_main_aspect: as_bool_loose(raw.get("is_main_aspect")).unwrap_or(false),
            is_min_inclusive: as_bool_loose(raw.get("is_min_inclusive")).unwrap_or(false),
            is_max_exclusive: as_bool_loose(raw.get("is_max_exclusive")).unwrap_or(false),
            valid_symbols_mask: as_string_loose(raw.get("valid_symbols_mask")),
            bool_flags: raw.get("bool_flags").cloned().unwrap_or_else(|| json!({})),
        }
    }

    /// 序列化为落库 / 传给映射服务的 JSON。
    ///
    /// 字段名与现有消费方对齐：`attribute_mapping_service` 读 `attribute_complex_id`，
    /// `api_client` 读 `is_required` / `is_important` / `dictionary_id`。这里同时输出
    /// `complex_id` 与 `attribute_complex_id` 两个别名，避免改动既有读方。
    pub fn to_value(&self) -> Value {
        json!({
            "id": self.id,
            "name": self.name,
            "key": self.key,
            "type": self.attr_type,
            "is_required": self.is_required,
            "is_collection": self.is_collection,
            "is_aspect": self.is_aspect,
            "is_important": self.is_important,
            "dictionary_id": self.dictionary_id,
            "dictionary_values": self.dictionary_values,
            "complex_id": self.complex_id,
            "attribute_complex_id": self.complex_id,
            "complex_name": self.complex_name,
            "group_id": self.group_id,
            "group_name": self.group_name,
            "unit_id": self.unit_id,
            "unit_name": self.unit_name,
            "min": self.min,
            "max": self.max,
            "min_length": self.min_length,
            "max_length": self.max_length,
            "max_value_count": self.max_value_count,
            "sort_order": self.sort_order,
            "hint": self.hint,
            "tooltip": self.tooltip,
            "display_type": self.display_type,
            "category_dependent": self.category_dependent,
            "is_model_attribute": self.is_model_attribute,
            "is_oversized": self.is_oversized,
            "is_fake_aspect": self.is_fake_aspect,
            "is_main_aspect": self.is_main_aspect,
            "is_min_inclusive": self.is_min_inclusive,
            "is_max_exclusive": self.is_max_exclusive,
            "valid_symbols_mask": self.valid_symbols_mask,
            "bool_flags": self.bool_flags,
        })
    }
}

/// 归一化字典值数组：统一成 `[{id: i64, value: String}]`。
///
/// Cookie 源的 `id` 是字符串，Seller API 是数字；两源都可能有 `value` 之外的扩展字段，
/// 这里只保留映射服务需要的两项。
fn normalize_dictionary_values(raw: Option<&Value>) -> Vec<Value> {
    let Some(Value::Array(arr)) = raw else {
        return Vec::new();
    };
    arr.iter()
        .filter_map(|d| {
            let id = as_i64_loose(d.get("id"))?;
            let value = as_string_loose(d.get("value"));
            Some(json!({ "id": id, "value": value }))
        })
        .collect()
}

/// 从属性响应中稳健提取属性数组（两源返回形态不同）。
///
/// 兼容：
/// - `{result: {attributes: [...]}}`
/// - `{result: [{attributes: [...]}, ...]}`
/// - `{result: [{...attribute...}, ...]}`
/// - `{attributes: [...]}`（Cookie 探针已解一层）
pub fn extract_attributes(resp: &Value) -> Vec<Value> {
    if let Some(arr) = resp.get("attributes").and_then(|v| v.as_array()) {
        return arr.clone();
    }
    let Some(result) = resp.get("result") else {
        return Vec::new();
    };
    if let Some(arr) = result.get("attributes").and_then(|v| v.as_array()) {
        return arr.clone();
    }
    if let Some(arr) = result.as_array() {
        let mut out = Vec::new();
        for item in arr {
            if let Some(sub) = item.get("attributes").and_then(|v| v.as_array()) {
                out.extend(sub.iter().cloned());
            } else if item.get("id").is_some() {
                out.push(item.clone());
            }
        }
        return out;
    }
    Vec::new()
}

#[cfg(test)]
#[path = "tests_catalog_model.rs"]
mod tests_catalog_model;
