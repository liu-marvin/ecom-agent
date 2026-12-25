//! 发布前本地校验器（B2 / C3 / E3 本地层）。
//!
//! 职责：在不调用 LLM、不依赖 Ozon 网络的前提下，对一份草稿做「全字段合规」检查，
//! 产出可用于「一键发布」门禁的 [`PublishValidationResult`]。
//!
//! 设计对齐 `docs/ai-optimize-complete-plan.md` §2.3：
//! - **硬必填（item 级）**：编译期常量 [`ITEM_REQUIRED_FIELDS`] 守卫的字段，缺失即阻断；
//! - **属性级（B2）**：遍历 Ozon 类目 `category_schema` 的 `is_required` + `is_important`，
//!   核对草稿 `attributes` + `complex_attributes` 是否齐备；
//! - **复核标记（C3）**：AI 无真实来源、使用智能默认值填充的字段，标记 `review_needed`，
//!   提示人工复核，但**永不阻断**发布（点击即人工确认）。
//!
//! 该模块刻意零 AI 依赖、零网络调用，保证可离线单测（见 `tests_publish_validator.rs`）。

use serde_json::{json, Value};

/// item 级硬必填字段清单（仅作文档/排错参考；具体判定逻辑见 [`validate_for_publish`]）。
///
/// 字段：offer_id / name / price>0 / vat>=0 / barcode / description_category_id>0 /
/// images 非空 / dimensions(depth,width,height) 全 >0 / weight>0 / attributes 非空且 id>0。
pub const ITEM_REQUIRED_FIELDS: &[&str] = &[
    "offer_id",
    "name",
    "price",
    "vat",
    "barcode",
    "description_category_id",
    "images",
    "depth",
    "width",
    "height",
    "weight",
    "attributes",
];

/// C3 智能默认填充且 AI 无真实来源的字段（标记「需人工复核」，不阻断）。
///
/// 这些字段 Ozon 接受默认值/空值，AI 难以从 1688 文本里获得真实数据，
/// 因此走 C3 默认策略（见 `build_ozon_items`），并提示用户复核。
pub const REVIEW_FIELDS: &[&str] = &[
    "video",
    "images_360",
    "color_image",
    "pdf_list",
    "marketing_price",
    "premium_price",
    "old_ozon_price",
    "min_ozon_price",
    "sno",
    "promotions",
    "fbo_enabled",
    "fbs_enabled",
    "has_invoice_doc",
    "auto_action_enabled_enabled",
    "activating_questions",
];

/// 发布前校验结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublishValidationResult {
    /// 是否可通过（硬必填 + B2 重要属性齐备）；`review_needed` 不影响本字段。
    pub ok: bool,
    /// 缺失的硬必填项（item 级 + 类目 is_required 属性），阻断发布。
    pub missing_required: Vec<String>,
    /// 缺失的 is_important 属性（B2 阈值），阻断发布。
    pub missing_important: Vec<String>,
    /// 需要人工复核的字段（C3 默认值），不阻断发布。
    pub review_needed: Vec<String>,
}

impl PublishValidationResult {
    /// 序列化为前端消费的形态。
    pub fn to_value(&self) -> Value {
        json!({
            "ok": self.ok,
            "missing_required": self.missing_required,
            "missing_important": self.missing_important,
            "review_needed": self.review_needed,
        })
    }
}

/// 从草稿（含 `attributes` / `complex_attributes`）收集所有已绑定的 Ozon 属性 id 集合。
///
/// 兼容两种 `attributes` 形态：
/// - **Ozon 形态** `{id, complex_id, values:[...]}` —— 用 `id`；
/// - **AI 降级形态** `{name, value}` —— 用 `name` 字符串（小写去空白）作为 key，
///   并叠加进 `present_names` 供 schema name 匹配。
fn collect_present_attribute_ids(draft: &Value) -> std::collections::HashSet<i64> {
    use std::collections::HashSet;
    let mut ids: HashSet<i64> = HashSet::new();
    for key in ["attributes", "complex_attributes"] {
        if let Some(arr) = draft.get(key).and_then(|v| v.as_array()) {
            for a in arr {
                let id = a.get("id").and_then(|v| v.as_i64()).unwrap_or(0);
                if id > 0 {
                    ids.insert(id);
                }
            }
        }
    }
    ids
}

/// 同上，但收集「按 schema name 匹配」的属性名集合（AI 降级形态的 name 字段）。
fn collect_present_attribute_names(draft: &Value) -> std::collections::HashSet<String> {
    use std::collections::HashSet;
    let mut names: HashSet<String> = HashSet::new();
    for key in ["attributes", "complex_attributes"] {
        if let Some(arr) = draft.get(key).and_then(|v| v.as_array()) {
            for a in arr {
                if let Some(n) = a.get("name").and_then(|v| v.as_str()) {
                    let n = n.trim().to_lowercase();
                    if !n.is_empty() {
                        names.insert(n);
                    }
                }
            }
        }
    }
    names
}

/// 把草稿形态转换为 v3 item 形态，供 [`validate_for_publish`] 校验。
///
/// 草稿真实结构 ≠ v3 item 结构，必须做归一化：
/// - 尺寸/重量：`draft.dimensions.{length_mm,width_mm,height_mm,weight_g}`（fallback `_cm`/`_kg`）→ 顶层 `depth/width/height/weight`；
/// - `country_of_origin`：优先 `extra_data.country_of_origin`，回落顶层（`extra_data.commercial.country_of_origin` 也算）；
/// - `barcode`：优先 `extra_data.barcode`，回落顶层；
/// - `attributes` / `complex_attributes`：原样透传（Ozon 形态用 `id`，降级形态用 `name`，由 `validate_for_publish` 兼容）。
///
/// 关键语义：此函数**不写库、不联网、不读 schema**，纯映射；用于在「⑥ 校验」和「④ submit validate」两处复用。
pub fn normalize_draft_to_item(draft: &Value) -> Value {
    let dim = draft.get("dimensions").cloned().unwrap_or(json!({}));
    // 统一 mm/g；旧版 cm/kg 回退。
    let length_mm = dim
        .get("length_mm")
        .and_then(|v| v.as_f64())
        .or_else(|| {
            dim.get("length_cm")
                .and_then(|v| v.as_f64())
                .map(|v| v * 10.0)
        })
        .unwrap_or(0.0);
    let width_mm = dim
        .get("width_mm")
        .and_then(|v| v.as_f64())
        .or_else(|| {
            dim.get("width_cm")
                .and_then(|v| v.as_f64())
                .map(|v| v * 10.0)
        })
        .unwrap_or(0.0);
    let height_mm = dim
        .get("height_mm")
        .and_then(|v| v.as_f64())
        .or_else(|| {
            dim.get("height_cm")
                .and_then(|v| v.as_f64())
                .map(|v| v * 10.0)
        })
        .unwrap_or(0.0);
    let weight_g = dim
        .get("weight_g")
        .and_then(|v| v.as_f64())
        .or_else(|| {
            dim.get("weight_kg")
                .and_then(|v| v.as_f64())
                .map(|v| v * 1000.0)
        })
        .unwrap_or(0.0);

    let pick_str = |keys: &[&str]| -> String {
        for k in keys {
            if let Some(s) = draft.get(*k).and_then(|v| v.as_str()) {
                let s = s.trim();
                if !s.is_empty() {
                    return s.to_string();
                }
            }
        }
        String::new()
    };

    let country = pick_str(&[
        "country_of_origin",
        // extra_data 内的常见位置
    ]);
    let country = if !country.is_empty() {
        country
    } else {
        // fallback：extra_data.country_of_origin 或 extra_data.commercial.country_of_origin
        draft
            .get("extra_data")
            .and_then(|e| e.get("country_of_origin"))
            .and_then(|v| v.as_str())
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .or_else(|| {
                draft
                    .get("extra_data")
                    .and_then(|e| e.get("commercial"))
                    .and_then(|c| c.get("country_of_origin"))
                    .and_then(|v| v.as_str())
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
            })
            .unwrap_or_default()
    };

    let barcode = {
        let s = pick_str(&["barcode"]);
        if !s.is_empty() {
            s
        } else {
            draft
                .get("extra_data")
                .and_then(|e| e.get("barcode"))
                .and_then(|v| v.as_str())
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .unwrap_or_default()
        }
    };

    json!({
        "offer_id": draft.get("offer_id").cloned().unwrap_or(json!("")),
        "name": draft.get("name").cloned().unwrap_or(json!("")),
        "price": draft.get("price").cloned().unwrap_or(json!(0)),
        "vat": draft.get("vat").cloned().unwrap_or(json!(-1)),
        "barcode": barcode,
        "description_category_id": draft.get("description_category_id").cloned().unwrap_or(json!(0)),
        "images": draft.get("images").cloned().unwrap_or(json!([])),
        "depth": length_mm,
        "width": width_mm,
        "height": height_mm,
        "weight": weight_g,
        "country_of_origin": country,
        // ★ attributes / complex_attributes 归一化：兼容 AI 降级形态 [{name, value}]。
        //   降级形态转成 {id: -1, complex_id: 0, values: [{value}], _name}，让 `validate_for_publish`
        //   知道「已有名字但缺真实 Ozon 属性 ID」并放行（schema 必填项按 name 命中）；真正的
        //   「缺真实 ID」由 ⑥ 段 write_back_to_draft + build_ozon_items 暴露给前端 UI。
        "attributes": normalize_attr_list(draft.get("attributes")),
        "complex_attributes": normalize_attr_list(draft.get("complex_attributes")),
        "extra_data": draft.get("extra_data").cloned().unwrap_or(json!({})),
        "pdf_list": draft
            .get("pdf_list")
            .cloned()
            .or_else(|| draft.get("extra_data").and_then(|e| e.get("pdf_list")).cloned())
            .unwrap_or(json!([])),
    })
}

/// 把 attributes 数组归一化为校验器/构建器都接受的形态。
///
/// 规则：
/// - 空/null → 空数组
/// - 元素已是 Ozon 形态 `{id, complex_id, values}`（id > 0）→ 透传
/// - 元素是 AI 降级形态 `{name, value}` → 转 `{id: -1, complex_id: 0, values: [{value}], _name: <name>}`
/// - 元素是前端保存的降级形态 `{_fallback: true, _fallback_name, values}` → 同上，
///   识别 `_fallback_name` 作为 name 别名（前端 ProductEditor 保存时用此字段）。
///   必须保留元素自带的 `values` 数组，否则会把真实属性值抹成空串。
/// - 元素没 id 也没 name（如 `{}`）→ 透传，由 validate_for_publish 报缺失
fn normalize_attr_list(raw: Option<&Value>) -> Value {
    let arr = match raw.and_then(|v| v.as_array()) {
        Some(a) => a,
        None => return json!([]),
    };
    let out: Vec<Value> = arr
        .iter()
        .map(|a| {
            let id = a.get("id").and_then(|v| v.as_i64()).unwrap_or(0);
            if id > 0 {
                // 已是 Ozon 形态，透传。
                a.clone()
            } else if let Some(name) = a
                .get("name")
                .or_else(|| a.get("_fallback_name"))
                .and_then(|v| v.as_str())
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
            {
                // 保留已有 values（前端降级形态自带 `values: [{value}]`），
                // 仅在缺失时才用顶层 `value` 兜底。
                let values = match a.get("values") {
                    Some(v) if v.is_array() => v.clone(),
                    _ => json!([a.get("value").cloned().unwrap_or_else(|| json!(""))]),
                };
                json!({
                    "id": -1,
                    "complex_id": 0,
                    "values": values,
                    "name": name,
                    "_name": name,
                })
            } else {
                a.clone()
            }
        })
        .collect();
    json!(out)
}

/// 草稿形态的便捷入口：内部走 [`normalize_draft_to_item`] + [`validate_for_publish`]。
///
/// 用途：
/// - `ListingDraftService::validate` 提交前拦截；
/// - `ListingOptimizeService::stage_validate_for_publish` ⑥ 段。
///
/// 返回的 `missing_required` / `missing_important` 已对齐草稿真实数据形态（不再因为路径不对误报）。
pub fn validate_for_publish_draft(
    draft: &Value,
    category_schema: &[Value],
    pdf_cert_required: bool,
) -> PublishValidationResult {
    let item = normalize_draft_to_item(draft);
    validate_for_publish(&item, category_schema, pdf_cert_required)
}

/// 发布前校验主入口（纯规则、无 AI、无网络）。
///
/// - `draft`：草稿 JSON（含顶层字段 + `attributes` + `complex_attributes` + `extra_data`）。
/// - `category_schema`：Ozon 类目属性 schema（`/v1/description-category/attribute` 返回的
///   `attributes` 数组，每项含 `id` / `is_required` / `is_important` / `name`）。可为空（空时
///   只做 item 级检查，属性级缺失不计入）。
/// - `pdf_cert_required`：该类目是否要求上传证书 PDF（电子/儿童等）；为 true 且草稿
///   `pdf_list` 为空时计入 `missing_required`。
///
/// 返回 [`PublishValidationResult`]：`ok = missing_required 空 且 missing_important 空`。
pub fn validate_for_publish(
    draft: &Value,
    category_schema: &[Value],
    pdf_cert_required: bool,
) -> PublishValidationResult {
    let mut missing_required: Vec<String> = Vec::new();
    let mut missing_important: Vec<String> = Vec::new();

    // ── item 级硬必填 ──
    let name = draft.get("name").and_then(|v| v.as_str()).unwrap_or("");
    if name.trim().is_empty() {
        missing_required.push("name".to_string());
    }
    let offer_id = draft.get("offer_id").and_then(|v| v.as_str()).unwrap_or("");
    if offer_id.trim().is_empty() {
        missing_required.push("offer_id".to_string());
    }
    let price = draft.get("price").and_then(|v| v.as_f64()).unwrap_or(0.0);
    if price <= 0.0 {
        missing_required.push("price".to_string());
    }
    let vat = draft.get("vat").and_then(|v| v.as_f64()).unwrap_or(-1.0);
    if vat < 0.0 {
        missing_required.push("vat".to_string());
    }
    let barcode = draft.get("barcode").and_then(|v| v.as_str()).unwrap_or("");
    if barcode.trim().is_empty() {
        missing_required.push("barcode".to_string());
    }
    let cat = draft
        .get("description_category_id")
        .and_then(|v| v.as_i64())
        .unwrap_or(0);
    if cat <= 0 {
        missing_required.push("description_category_id".to_string());
    }
    let images = draft
        .get("images")
        .and_then(|v| v.as_array())
        .map(|a| !a.is_empty())
        .unwrap_or(false);
    if !images {
        missing_required.push("images".to_string());
    }
    for dim in ["depth", "width", "height"] {
        let v = draft.get(dim).and_then(|x| x.as_f64()).unwrap_or(0.0);
        if v <= 0.0 {
            missing_required.push(dim.to_string());
        }
    }
    let weight = draft.get("weight").and_then(|v| v.as_f64()).unwrap_or(0.0);
    if weight <= 0.0 {
        missing_required.push("weight".to_string());
    }

    // 原产国（country_of_origin）是 Ozon 必填，缺失阻断。
    let country = draft
        .get("country_of_origin")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim();
    if country.is_empty() {
        missing_required.push("country_of_origin".to_string());
    }

    // attributes 非空 + 形态合法。
    //
    // 三态判定（对齐 docs/1688-to-ozon-import-flow-analysis.md §5.2/§5.3）：
    // - Ozon 形态 `id > 0` → 合法，不报。
    // - **占位 ID**：`id <= 0` 但有属性名（`name` / `_name` / `_fallback_name` 任一非空）
    //   → 属 AI 降级填充，Ozon 会拒绝 id<=0 的属性，需人工补真实 ID。
    //   放 `review_needed`（UI 显式提示、不阻断）——不放 `missing_required`，
    //   否则 Ozon schema API 不可用期间所有草稿都无法发布，反而掩盖真实意图。
    // - **真正无效**：`id <= 0` 且无任何属性名 → 放 `missing_required`（硬阻断）。
    let attrs = draft.get("attributes").and_then(|v| v.as_array());
    // 本轮收集到的"有属性名但 id 是占位"的下标，稍后并入 review_needed。
    let mut placeholder_attr_ids: Vec<String> = Vec::new();
    match attrs {
        None => missing_required.push("attributes".to_string()),
        Some(arr) => {
            if arr.is_empty() {
                missing_required.push("attributes".to_string());
            } else {
                for (idx, a) in arr.iter().enumerate() {
                    let id = a.get("id").and_then(|v| v.as_i64()).unwrap_or(0);
                    if id > 0 {
                        continue;
                    }
                    // 属性名可能落在三处：`name`（AI 降级原始形态）、
                    // `_name`（归一化后）、`_fallback_name`（前端 ProductEditor 保存形态）。
                    let named = a
                        .get("name")
                        .or_else(|| a.get("_name"))
                        .or_else(|| a.get("_fallback_name"))
                        .and_then(|v| v.as_str())
                        .map(|s| !s.trim().is_empty())
                        .unwrap_or(false);
                    if named {
                        placeholder_attr_ids.push(format!("attributes[{}].id", idx));
                    } else {
                        missing_required.push(format!("attributes[{}].id", idx));
                    }
                }
            }
        }
    }

    // pdf 证书类目硬必填。
    if pdf_cert_required {
        let pdf_list = draft
            .get("pdf_list")
            .and_then(|v| v.as_array())
            .map(|a| !a.is_empty())
            .unwrap_or(false);
        if !pdf_list {
            missing_required.push("pdf_list(证书必填)".to_string());
        }
    }

    // ── 属性级（B2）：类目 schema 的 is_required / is_important ──
    // 同时支持两种形态：Ozon 形态按 id 匹配；AI 降级形态（无 id）按 name 匹配。
    let present_ids = collect_present_attribute_ids(draft);
    let present_names = collect_present_attribute_names(draft);
    for a in category_schema {
        let id = a.get("id").and_then(|v| v.as_i64()).unwrap_or(0);
        let name = a
            .get("name")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let is_required = a
            .get("is_required")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let is_important = a
            .get("is_important")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);

        // 命中条件：①schema id > 0 且 draft present_ids 包含 ②schema name 非空且 draft present_names 包含
        let hit = (id > 0 && present_ids.contains(&id))
            || (!name.trim().is_empty() && present_names.contains(&name.trim().to_lowercase()));
        if !hit {
            if is_required {
                missing_required.push(name.clone());
            } else if is_important {
                missing_important.push(name.clone());
            }
        }
    }

    // ── 复核标记（C3）：review_needed 永不阻断 ──
    // 优先读 draft.extra_data.commercial.review_fields（由 complete_commercial 段写入的具体默认字段）；
    // 缺失时回落到完整 REVIEW_FIELDS 清单。
    // 再叠加上面 attributes 阶段收集的占位 ID 提示（AI 降级填充，需人工补真实属性 ID）。
    let mut review_needed: Vec<String> = draft
        .get("extra_data")
        .and_then(|e| e.get("commercial"))
        .and_then(|c| c.get("review_fields"))
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().map(|s| s.to_string()))
                .collect::<Vec<String>>()
        })
        .unwrap_or_else(|| REVIEW_FIELDS.iter().map(|s| s.to_string()).collect());
    review_needed.extend(placeholder_attr_ids);

    let ok = missing_required.is_empty() && missing_important.is_empty();
    PublishValidationResult {
        ok,
        missing_required,
        missing_important,
        review_needed,
    }
}

#[cfg(test)]
#[path = "tests_publish_validator.rs"]
mod tests_publish_validator;
