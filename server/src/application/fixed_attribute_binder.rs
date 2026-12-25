//! Ozon 跨类目固定属性 ID 绑定器（轨道 A）。
//!
//! # 这些 ID 从哪来、能干什么
//!
//! ID 表抄自极掌插件 `shared-utils.js`（`jzExtractCatalogFromSv` 与 `jzSvWeightG`），
//! 是 Ozon 商品属性体系里**跨类目固定**的一批 ID。
//!
//! **但必须先说清它们的原始用途**，否则会误用：
//!
//! | ID | 含义 | 插件用途 | 能否用于 `/v3/product/import` |
//! |----|------|----------|------------------------------|
//! | 85 | 品牌 | 数据卡片展示 | ✅ 可提交（品牌无顶层字段，必须走 attributes） |
//! | 4180 | 商品名称 | 数据卡片展示 | ❌ 已有顶层 `name`，重复提交会冲突 |
//! | 8229 | 类目路径 | 数据卡片展示 | ❌ 非 import 属性 |
//! | 7822 | GTIN | 数据卡片展示 | ❌ 已有顶层 `barcode`（本项目用 4179） |
//! | 9454/9455/9456 | 长/宽/高(mm) | 物流体积核算 | ❌ 已有顶层 `depth/width/height` |
//! | 4497/4383 | 重量(g)/(kg) | 物流体积核算 | ❌ 已有顶层 `weight` |
//!
//! 插件读这批 ID 是为了**面板展示和头程运费核算**（`reportSkuDims` / `jzUpdateHeadroom`），
//! 不是为 import 组装 payload。所以本模块**只把 85 用于提交**，其余仅作为
//! 「已知 ID 标注」供人工核对 —— 硬编码一个该类目不接受的 ID 会被 Ozon 拒绝，
//! 比留空的危害大得多。
//!
//! # 本模块解决什么
//!
//! AI 填充服务（`attribute_fill_service`）在没有类目 / 拉不到 schema 时，
//! 会退化成 `_fallback` 产物：`id` 为 -1、-2…-6，`_fallback: true`。
//! 这类属性**提交必被 Ozon 拒**（`id` 必须是正整数）。
//! 现有草稿里 6 条属性全是这种。
//!
//! 本模块做两件事：
//! 1. 用固定 ID 把采集值组装成**真属性**（目前只有品牌 85）；
//! 2. 把 AI fallback 属性**按名称绑回真 ID**（`Бренд` / `品牌` → 85），
//!    命中即转为可提交，未命中的保留原样但打 `_unbound: true` 标记，
//!    由 [`crate::application::listing_draft_service::build_ozon_items`] 在提交前剥离。
//!
//! # 纪律
//!
//! - **不猜 ID**。表里每一项都必须有插件或文档的实据。宁可让属性留空。
//! - **不覆盖**。已有的真属性（`id > 0`）优先级最高，绑定器只补空缺。
//! - 品牌值必须是原文（俄文/拉丁），不翻译。Ozon 品牌词典按原文匹配。

use serde_json::{json, Value};

/// Ozon 跨类目固定属性 ID。
pub mod attr_id {
    /// 品牌（Бренд）。跨类目固定，且**没有顶层字段**，必须走 attributes。
    pub const BRAND: i64 = 85;
    /// 商品名称（Название товара）—— 已有顶层 `name`，仅用于展示/核对。
    pub const NAME: i64 = 4180;
    /// 类目路径（Категория）—— 非 import 属性。
    pub const CATEGORY_PATH: i64 = 8229;
    /// GTIN —— 已有顶层 `barcode`。
    pub const GTIN: i64 = 7822;
    /// 长/深（mm）—— 已有顶层 `depth`。
    pub const LENGTH_MM: i64 = 9454;
    /// 宽（mm）—— 已有顶层 `width`。
    pub const WIDTH_MM: i64 = 9455;
    /// 高（mm）—— 已有顶层 `height`。
    pub const HEIGHT_MM: i64 = 9456;
    /// 重量（g）—— 已有顶层 `weight`。
    pub const WEIGHT_G: i64 = 4497;
    /// 重量（kg）—— 已有顶层 `weight`。
    pub const WEIGHT_KG: i64 = 4383;
}

/// 当前**允许写入提交 payload**的固定 ID。
///
/// 只放 85：品牌在 Ozon 几乎所有类目都是必填属性，且没有顶层字段承载。
/// 其余 ID 要么有顶层字段，要么不是 import 属性，写进去只会引发冲突或拒绝。
const SUBMITTABLE: &[i64] = &[attr_id::BRAND];

/// 属性名 → 固定 ID 的匹配表（用于把 AI fallback 绑回真 ID）。
///
/// 键为小写后的属性名，覆盖 Ozon 侧俄文名、采集中文名与英文。
const NAME_TO_ID: &[(&str, i64)] = &[
    ("бренд", attr_id::BRAND),
    ("бренд товара", attr_id::BRAND),
    ("brand", attr_id::BRAND),
    (" marca", attr_id::BRAND), // 西语/葡语站点偶现，留作兼容
    ("品牌", attr_id::BRAND),
    ("服装和鞋类品牌", attr_id::BRAND),
    ("название товара", attr_id::NAME),
    ("商品名称", attr_id::NAME),
    ("название модели", attr_id::NAME),
];

/// 品牌在 Ozon 属性体系中的标准名（用于前端展示与去重）。
pub const BRAND_LABEL: &str = "Бренд";

/// 属性是否可直接提交：`id` 必须是正整数。
pub fn is_bound(a: &Value) -> bool {
    a.get("id").and_then(|v| v.as_i64()).unwrap_or(0) > 0
}

/// 从商品对象中取品牌值。
///
/// 取值顺序（先结构化采集，后特性映射兜底）：
/// 1. `brand` —— 详情页 `webBrand` widget 采集列；
/// 2. `characteristics_mapped.brand` —— `characteristics.raw` 中文键映射结果。
fn pick_brand(product: &Value) -> Option<String> {
    let direct = product
        .get("brand")
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    if direct.is_some() {
        return direct;
    }
    product
        .get("characteristics_mapped")
        .and_then(|m| m.get("brand"))
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

/// 构造一条 Ozon 属性：`{ id, complex_id, values: [{ value }] }`。
fn make_attr(id: i64, value: &str) -> Value {
    json!({
        "id": id,
        "complex_id": 0,
        "values": [{ "value": value }],
        "_fixed_id": true,
    })
}

/// 按属性名查固定 ID（找不到返回 None）。
fn id_by_name(name: &str) -> Option<i64> {
    let key = name.trim().to_lowercase();
    if key.is_empty() {
        return None;
    }
    NAME_TO_ID
        .iter()
        .find(|(n, _)| *n == key.as_str())
        .map(|(_, id)| *id)
}

/// 取属性的可读名称（兼容 `_fallback_name` 与 `name`）。
fn attr_name(a: &Value) -> String {
    a.get("name")
        .or_else(|| a.get("_fallback_name"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string()
}

/// 取属性的展示值。
fn attr_value(a: &Value) -> Option<String> {
    let v = a.get("values").and_then(|x| x.as_array())?;
    v.first()
        .and_then(|x| x.get("value").or_else(|| x.get("values")))
        .and_then(|x| x.as_str())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

/// 把固定 ID 真属性与 AI 产物合并。
///
/// # 合并规则
///
/// 1. **已有真属性（`id > 0`）原样保留**，优先级最高 —— 不覆盖人工/AI 已绑定的结果。
/// 2. 固定 ID 属性（品牌 85）在**同 ID 未被占用**时插入。
/// 3. AI fallback（`id <= 0`）按名称尝试绑回真 ID：
///    - 命中且该 ID 未被占用 → 转成真属性；
///    - 未命中 → 保留原值，但打 `_unbound: true`，提交前由调用方剥离。
///
/// 返回 `(属性数组, 统计)` —— 统计用于前端提示「N 条未绑定」。
pub fn bind(product: &Value, ai_attributes: &[Value]) -> (Vec<Value>, BindStat) {
    let mut out: Vec<Value> = Vec::new();
    let mut used_ids: Vec<i64> = Vec::new();
    let mut stat = BindStat::default();

    // 1) 已有真属性优先
    for a in ai_attributes {
        if is_bound(a) {
            if let Some(id) = a.get("id").and_then(|v| v.as_i64()) {
                used_ids.push(id);
            }
            stat.kept += 1;
            out.push(a.clone());
        }
    }

    // 2) 固定 ID 属性：品牌
    if let Some(brand) = pick_brand(product) {
        if SUBMITTABLE.contains(&attr_id::BRAND) && !used_ids.contains(&attr_id::BRAND) {
            out.push(make_attr(attr_id::BRAND, &brand));
            used_ids.push(attr_id::BRAND);
            stat.bound_fixed += 1;
        }
    }

    // 3) AI fallback 按名称绑回
    for a in ai_attributes {
        if is_bound(a) {
            continue;
        }
        let name = attr_name(a);
        let value = attr_value(a);
        match (id_by_name(&name), value) {
            (Some(id), Some(v)) if SUBMITTABLE.contains(&id) && !used_ids.contains(&id) => {
                out.push(make_attr(id, &v));
                used_ids.push(id);
                stat.bound_by_name += 1;
            }
            _ => {
                // 绑不上：保留原值供人工参考，但标记为不可提交
                let mut a2 = a.clone();
                if let Some(o) = a2.as_object_mut() {
                    o.insert("_unbound".to_string(), json!(true));
                }
                stat.unbound += 1;
                out.push(a2);
            }
        }
    }

    (out, stat)
}

/// 绑定结果统计，用于前端提示。
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct BindStat {
    /// 原本就带真 ID、原样保留的条数
    pub kept: usize,
    /// 由固定 ID 表直接构造的条数
    pub bound_fixed: usize,
    /// AI fallback 按名称绑回真 ID 的条数
    pub bound_by_name: usize,
    /// 仍未绑定（不可提交）的条数
    pub unbound: usize,
}

impl BindStat {
    /// 可提交的条数 = 保留 + 固定构造 + 名称绑回。
    pub fn submittable(&self) -> usize {
        self.kept + self.bound_fixed + self.bound_by_name
    }
}

/// 从属性数组中剥离未绑定项（`id <= 0` 或 `_unbound`），仅保留可提交的。
///
/// 提交前必须调用：Ozon 对 `id <= 0` 直接拒。
pub fn strip_unbound(attributes: &[Value]) -> Vec<Value> {
    attributes
        .iter()
        .filter(|a| is_bound(a) && !a.get("_unbound").and_then(|v| v.as_bool()).unwrap_or(false))
        .cloned()
        .collect()
}

#[cfg(test)]
#[path = "tests_fixed_attribute_binder.rs"]
mod tests_fixed_attribute_binder;
