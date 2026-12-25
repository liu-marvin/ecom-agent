//! 采集特征 → Ozon 属性映射（Seller API 被封的替代路径）。
//!
//! 输入：采集商品（characteristics_all / characteristics_mapped 俄语 KV）+ 目标类目属性库行
//! （attributes_json）。输出 `MappedAttribute {id, complex_id, values}`，可直接写入
//! `draft.attributes` 并经现有 `guard_attributes`/`fixed_attribute_binder` 守卫提交。
//!
//! 四步顺序（用户拍板方案第四节）：
//! 1. 清洗：丢弃买家端 `Артикул`(货号)/`Бренд`(原品牌)/`Партномер` 与已有专用字段的 target；
//! 2. 规则直写：品牌 85 / 原产国 4389 / VAT（按真实 id 查）；
//! 3. 本地俄语 KV 对齐：精确 + jaro_winkler ≥ 0.88，is_collection 决定单/多值，单位换算；
//! 4. AI 补缺：仅剩余 is_required=true 的属性，id/字典值禁止编造。

use std::collections::HashMap;

use serde_json::{json, Value};

use crate::adapter_port::ai_port::{AiPort, TextOptimizeRequest};
use crate::ai::capability::{with_call_context, CallContext};
use crate::ai::error::{AiError, AiResult};
use crate::ai::prompt::{registry, ID_ATTRIBUTE_MAP_FILL};
use crate::application::category_name_matcher::{normalize_ru, FUZZY_MIN_SCORE};

#[cfg(test)]
#[path = "tests_attribute_mapping_service.rs"]
mod tests_attribute_mapping_service;

const FIELD: &str = "attribute_map_fill";

/// 映射结果一项。序列化后带 `_source/_confidence/_name_ru/_required` 供前端确认面板展示。
#[derive(Debug, Clone)]
pub struct MappedAttribute {
    pub id: i64,
    pub complex_id: i64,
    pub values: Vec<Value>,
    pub source: String,
    pub confidence: f64,
    pub name_ru: String,
    pub required: bool,
}

impl MappedAttribute {
    pub fn to_value(&self) -> Value {
        let mut v = json!({
            "id": self.id,
            "complex_id": self.complex_id,
            "values": self.values,
        });
        v["_source"] = json!(self.source);
        v["_confidence"] = json!(self.confidence);
        v["_name_ru"] = json!(self.name_ru);
        v["_required"] = json!(self.required);
        v
    }
}

#[derive(Debug, Clone, Default)]
pub struct AttrBuildStat {
    pub rule: usize,
    pub exact: usize,
    pub fuzzy: usize,
    pub ai: usize,
    pub unfilled_required: usize,
}

/// 买家端特征黑名单：这些 KV 是展示用/已有专用字段，不能映射为上架属性。
const SKIP_NAMES: &[&str] = &[
    "артикул",   // 货号（Ozon 内部 sku）
    "бренд",     // 原品牌（跨境不可沿用）
    "партномер", // 零件号
    "partner number",
];

/// 后台非提交项：属性库里存在但 /v3/product/import 不该填的字段（外链/视频/文档/税务/顶层图题字段等）。
/// 注意：**不要**把 material/保修期/原产国等放进这里——它们是合法的 Ozon 属性，
/// 只是同时也有表单专用字段；本地 KV 对齐仍应映射它们。
const SKIP_TARGETS: &[&str] = &[
    "pdf_file",
    "pdf_file_name",
    "name_pdf",
    "ozon_video",
    "ozon_video_name",
    "ozon_video_url",
    "ozon_video_products_on_video",
    "ozon_videocover_url",
    "hashtag",
    "tnved_code",
    "feacn",
    "is_marking",
    "rich_content_json",
    "uv_feature",
    "dangerous_goods_class",
    "picture",
    "images",
    "color_sample",
    "name",
];

/// 顶层字段承载的属性 ID（不进 attributes 数组）：
/// 4194=Picture(主图), 4195=Images(附图), 10098=ColorSample(颜色样本图), 4180=Name(商品标题)。
const SKIP_ATTR_IDS: &[i64] = &[4194, 4195, 10098, 4180];

/// 将 key 折叠为仅含字母和数字的小写串，统一匹配蛇形（pdf_file）与 PascalCase（PdfFile / Ozon.Video_URL）。
fn compact_key(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(|c| c.to_lowercase())
        .collect()
}

/// 常见中文/英文国家名归一化为 Ozon 俄语标准字典值（未命中保留原文）。
fn normalize_country_ru(raw: &str) -> String {
    let trimmed = raw.trim();
    match trimmed.to_lowercase().as_str() {
        "中国" | "中国大陆" | "китай" | "china" | "cn" | "chn" | "prc" => {
            "Китай".to_string()
        }
        "俄罗斯" | "россия" | "russia" | "ru" => "Россия".to_string(),
        _ => trimmed.to_string(),
    }
}

/// 解析 attributes_json 中的 attribute_complex_id（兼容字符串与整数，缺失回退 0）。
fn attr_complex_id(attr: &Value) -> i64 {
    attr.get("attribute_complex_id")
        .and_then(|v| v.as_str())
        .and_then(|s| s.parse().ok())
        .or_else(|| attr.get("attribute_complex_id").and_then(|v| v.as_i64()))
        .unwrap_or(0)
}

/// 从商品对象提取俄语 KV：兼容 characteristics_all(数组) 与 characteristics.raw(对象)。
fn collected_kv(product: &Value) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    if let Some(arr) = product
        .get("characteristics_all")
        .and_then(|v| v.as_array())
    {
        for item in arr {
            let name = item
                .get("name")
                .or_else(|| item.get("key"))
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim();
            let value = item
                .get("value")
                .or_else(|| item.get("val"))
                .map(|v| match v {
                    Value::String(s) => s.clone(),
                    other => other.to_string(),
                })
                .unwrap_or_default();
            let n = normalize_ru(name);
            if !n.is_empty()
                && !value.is_empty()
                && !SKIP_NAMES.iter().any(|skip| n == normalize_ru(skip))
            {
                out.push((name.to_string(), value));
            }
        }
    }
    // characteristics 字段可能是字符串化 JSON，先还原
    let chars_val = match product.get("characteristics") {
        Some(Value::String(s)) => serde_json::from_str::<Value>(s).unwrap_or(Value::Null),
        Some(v) => v.clone(),
        None => Value::Null,
    };
    if let Some(raw) = chars_val.get("raw").and_then(|v| v.as_object()) {
        for (k, v) in raw {
            let value = match v {
                Value::String(s) => s.clone(),
                other => other.to_string(),
            };
            let n = normalize_ru(k);
            if !value.is_empty() && !SKIP_NAMES.iter().any(|skip| n == normalize_ru(skip)) {
                out.push((k.clone(), value));
            }
        }
    }
    // 去重（按规范化名，保留首个）
    let mut seen = std::collections::HashSet::new();
    out.retain(|(k, _)| seen.insert(normalize_ru(k)));
    out
}

/// 解析类目属性库行中的 attributes_json。
pub fn category_attrs(category: &Value) -> Vec<Value> {
    match category
        .get("attributes_json")
        .or_else(|| category.get("attributes"))
    {
        Some(Value::String(s)) => serde_json::from_str::<Vec<Value>>(s).unwrap_or_default(),
        Some(Value::Array(a)) => a.clone(),
        _ => Vec::new(),
    }
}

/// 判断属性是否应跳过（顶层字段、图片 URL 类型、或非 import 后台项）。
fn is_skip_target(attr: &Value) -> bool {
    let id = attr_id(attr);
    if SKIP_ATTR_IDS.contains(&id) {
        return true;
    }
    let attr_type = attr.get("type").and_then(|v| v.as_str()).unwrap_or("");
    if attr_type.eq_ignore_ascii_case("ImageURL") {
        return true;
    }
    let key = compact_key(attr.get("key").and_then(|v| v.as_str()).unwrap_or(""));
    !key.is_empty() && SKIP_TARGETS.iter().any(|t| key == compact_key(t))
}

fn attr_id(attr: &Value) -> i64 {
    attr.get("id")
        .and_then(|v| v.as_str())
        .and_then(|s| s.parse().ok())
        .or_else(|| attr.get("id").and_then(|v| v.as_i64()))
        .unwrap_or(0)
}

fn attr_name(attr: &Value) -> String {
    attr.get("name")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string()
}

/// 构建规范化俄语字典值 -> dictionary_value_id 的查表映射。
fn build_dict_map(attr: &Value) -> HashMap<String, i64> {
    attr.get("dictionary_values")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|d| {
                    let text = d.get("value").and_then(|v| v.as_str())?.to_string();
                    let id = d
                        .get("id")
                        .and_then(|v| v.as_str())
                        .and_then(|s| s.parse().ok())
                        .or_else(|| d.get("id").and_then(|v| v.as_i64()))?;
                    Some((normalize_ru(&text), id))
                })
                .collect()
        })
        .unwrap_or_default()
}

/// 为缺少有效 dictionary_value_id 的值对象按 schema 字典补齐 ID。
fn attach_dictionary_ids(attr: &Value, values: Vec<Value>) -> Vec<Value> {
    let dict = build_dict_map(attr);
    if dict.is_empty() {
        return values;
    }
    values
        .into_iter()
        .map(|mut val| {
            let has_valid_id = val
                .get("dictionary_value_id")
                .and_then(|v| v.as_i64())
                .unwrap_or(0)
                > 0;
            if !has_valid_id {
                if let Some(text) = val.get("value").and_then(|v| v.as_str()) {
                    if let Some(did) = dict.get(&normalize_ru(text)) {
                        if let Some(obj) = val.as_object_mut() {
                            obj.insert("dictionary_value_id".to_string(), json!(did));
                        }
                    }
                }
            }
            val
        })
        .collect()
}

fn make_values(attr: &Value, raw: &str) -> Vec<Value> {
    let is_collection = attr
        .get("is_collection")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);

    let pieces: Vec<String> = if is_collection {
        raw.split([',', ';', '；', '，'])
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect()
    } else {
        vec![raw.trim().to_string()]
    };

    let dict = build_dict_map(attr);

    pieces
        .into_iter()
        .filter(|p| !p.is_empty())
        .map(|p| {
            let mut val = json!({ "value": p });
            if let Some(did) = dict.get(&normalize_ru(&p)) {
                val["dictionary_value_id"] = json!(did);
            }
            val
        })
        .collect()
}

/// 单位换算：从文本提取毫米数（мм/м/см）。输入已是数字文本时原样返回。
pub fn to_mm(s: &str) -> Option<f64> {
    let lower = s.to_lowercase();
    let num: f64 = s
        .chars()
        .take_while(|c| c.is_ascii_digit() || *c == '.' || *c == ',')
        .collect::<String>()
        .replace(',', ".")
        .parse()
        .ok()?;
    if lower.contains("мм") || lower.contains("mm") {
        Some(num)
    } else if lower.contains("см") || lower.contains("cm") {
        Some(num * 10.0)
    } else if lower.contains(" м") || lower.trim_end().ends_with('м') || lower.contains('m') {
        Some(num * 1000.0)
    } else {
        Some(num)
    }
}

/// 单位换算：从文本提取克数（г/кг/kg/g）。
pub fn to_gram(s: &str) -> Option<f64> {
    let lower = s.to_lowercase();
    let num: f64 = s
        .chars()
        .take_while(|c| c.is_ascii_digit() || *c == '.' || *c == ',')
        .collect::<String>()
        .replace(',', ".")
        .parse()
        .ok()?;
    if lower.contains("кг") || lower.contains("kg") {
        Some(num * 1000.0)
    } else {
        Some(num) // г / g / 纯数字
    }
}

/// 规则直写 + 本地俄语 KV 对齐（纯函数，可单测；不调 AI）。
pub fn build_local(product: &Value, category: &Value) -> (Vec<MappedAttribute>, AttrBuildStat) {
    let attrs = category_attrs(category);
    let kv = collected_kv(product);
    let mut out: Vec<MappedAttribute> = Vec::new();
    let mut stat = AttrBuildStat::default();
    let mut consumed: std::collections::HashSet<usize> = std::collections::HashSet::new();

    // ② 规则直写：品牌 85 / 原产国 4389（真 ID 固定，跨类目通用）
    let brand = product
        .get("brand")
        .and_then(|v| v.as_str())
        .filter(|s| !s.trim().is_empty())
        .map(str::to_string)
        .or_else(|| {
            product
                .get("characteristics_mapped")
                .and_then(|m| m.get("brand"))
                .and_then(|v| v.as_str())
                .filter(|s| !s.trim().is_empty())
                .map(str::to_string)
        })
        .unwrap_or_else(|| "Нет бренда".to_string());
    if let Some(attr85) = attrs.iter().find(|a| attr_id(a) == 85) {
        let mut values = make_values(attr85, &brand);
        if values.is_empty() {
            values = vec![json!({"value": brand})];
        }
        out.push(MappedAttribute {
            id: 85,
            complex_id: attr_complex_id(attr85),
            values,
            source: "rule".into(),
            confidence: 1.0,
            name_ru: "Бренд".into(),
            required: attr85
                .get("is_required")
                .and_then(|v| v.as_bool())
                .unwrap_or(false),
        });
        stat.rule += 1;
    }
    let country = product
        .get("country_of_origin")
        .and_then(|v| v.as_str())
        .filter(|s| !s.trim().is_empty())
        .map(normalize_country_ru)
        .unwrap_or_else(|| "Китай".to_string());
    if let Some(attr4389) = attrs.iter().find(|a| attr_id(a) == 4389) {
        let mut values = make_values(attr4389, &country);
        if values.is_empty() {
            values = vec![json!({"value": country})];
        }
        out.push(MappedAttribute {
            id: 4389,
            complex_id: attr_complex_id(attr4389),
            values,
            source: "rule".into(),
            confidence: 1.0,
            name_ru: "Страна-изготовитель".into(),
            required: attr4389
                .get("is_required")
                .and_then(|v| v.as_bool())
                .unwrap_or(false),
        });
        stat.rule += 1;
    }
    // VAT：按真实 id 查（key/name 含 НДС），不硬编码
    for a in &attrs {
        let nm = normalize_ru(&attr_name(a));
        let key = normalize_ru(a.get("key").and_then(|v| v.as_str()).unwrap_or(""));
        if nm.contains("ндс") || key.contains("nds") || key.contains("vat") {
            let id = attr_id(a);
            if id > 0 && !out.iter().any(|m| m.id == id) {
                out.push(MappedAttribute {
                    id,
                    complex_id: a
                        .get("attribute_complex_id")
                        .and_then(|v| v.as_str())
                        .and_then(|s| s.parse().ok())
                        .unwrap_or(0),
                    values: vec![json!({"value": "0"})],
                    source: "rule".into(),
                    confidence: 1.0,
                    name_ru: attr_name(a),
                    required: a
                        .get("is_required")
                        .and_then(|v| v.as_bool())
                        .unwrap_or(false),
                });
                stat.rule += 1;
            }
        }
    }

    // ③ 本地俄语 KV 对齐
    for (idx, a) in attrs.iter().enumerate() {
        let id = attr_id(a);
        if id <= 0 || out.iter().any(|m| m.id == id) || is_skip_target(a) {
            continue;
        }
        let a_name = normalize_ru(&attr_name(a));
        let a_key = normalize_ru(a.get("key").and_then(|v| v.as_str()).unwrap_or(""));
        if a_name.is_empty() && a_key.is_empty() {
            continue;
        }
        let mut best: Option<(usize, f64, String)> = None;
        for (k, (src_name, _)) in kv.iter().enumerate() {
            if consumed.contains(&k) {
                continue;
            }
            let n = normalize_ru(src_name);
            // 精确 / key 精确 / 词边界包含（源名以属性名为词开头或包含其为独立词）→ 视为精确；
            // 否则用 Jaro-Winkler ≥ 0.88 作为模糊。Ozon 特性常带限定词（"Материал изделия"），
            // 纯 JW 会低于 0.88，故词边界包含必须覆盖。
            let contains = |hay: &str, needle: &str| -> bool {
                !needle.is_empty()
                    && hay
                        .split(|c: char| !c.is_alphanumeric())
                        .any(|w| w == needle)
            };
            let score = if n == a_name || (!a_key.is_empty() && n == a_key) {
                1.0
            } else if contains(&n, &a_name) || (!a_key.is_empty() && contains(&n, &a_key)) {
                0.99
            } else {
                strsim::jaro_winkler(&n, &a_name).max(strsim::jaro_winkler(&n, &a_key))
            };
            if score >= FUZZY_MIN_SCORE && best.as_ref().map(|b| score > b.1).unwrap_or(true) {
                best = Some((k, score, src_name.clone()));
            }
        }
        if let Some((k, sc, _name)) = best {
            let raw = kv[k].1.clone();
            consumed.insert(k);
            let mut values = make_values(a, &raw);
            // 单位换算：仅当属性带明确单位时
            let unit = normalize_ru(a.get("unit_name").and_then(|v| v.as_str()).unwrap_or(""));
            if !unit.is_empty() {
                for value in &mut values {
                    if let Some(text) = value.get("value").and_then(|v| v.as_str()) {
                        let converted =
                            if unit.contains('м') || unit.contains("mm") || unit.contains("cm") {
                                to_mm(text)
                            } else if unit.contains('г') || unit.contains("kg") {
                                to_gram(text)
                            } else {
                                None
                            };
                        if let Some(num) = converted {
                            value["value"] = json!(num.to_string());
                        }
                    }
                }
            }
            out.push(MappedAttribute {
                id,
                complex_id: a
                    .get("attribute_complex_id")
                    .and_then(|v| v.as_str())
                    .and_then(|s| s.parse().ok())
                    .unwrap_or(0),
                values,
                source: if sc >= 1.0 {
                    "exact".into()
                } else {
                    "fuzzy".into()
                },
                confidence: sc,
                name_ru: attr_name(a),
                required: a
                    .get("is_required")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false),
            });
            if sc >= 1.0 {
                stat.exact += 1
            } else {
                stat.fuzzy += 1
            }
            let _ = idx;
        }
    }

    (out, stat)
}

/// 剩余必填项（无值）清单，供 AI 补缺（排除顶层/图片等非 import 项）。
pub fn remaining_required(category: &Value, mapped: &[MappedAttribute]) -> Vec<Value> {
    let ids: std::collections::HashSet<i64> = mapped.iter().map(|m| m.id).collect();
    category_attrs(category)
        .into_iter()
        .filter(|a| {
            a.get("is_required")
                .and_then(|v| v.as_bool())
                .unwrap_or(false)
                && attr_id(a) > 0
                && !is_skip_target(a)
                && !ids.contains(&attr_id(a))
        })
        .map(|a| {
            json!({
                "id": attr_id(&a),
                "name": attr_name(&a),
                "dictionary_values": a.get("dictionary_values").cloned().unwrap_or(json!([])),
            })
        })
        .collect()
}

/// 主入口：本地映射 →（可选）AI 补缺。
pub async fn build_mapped_attributes(
    product: &Value,
    category: &Value,
    ai: Option<&dyn AiPort>,
) -> AiResult<(Vec<MappedAttribute>, AttrBuildStat)> {
    let (mut out, mut stat) = build_local(product, category);
    let required = remaining_required(category, &out);
    stat.unfilled_required = required.len();
    if required.is_empty() || ai.is_none() {
        return Ok((out, stat));
    }

    let kv = collected_kv(product);
    let kv_text = kv
        .iter()
        .map(|(k, v)| format!("{k}: {v}"))
        .collect::<Vec<_>>()
        .join("\n");
    let product_json = product.to_string();
    let required_json = serde_json::to_string(&required)
        .map_err(|e| AiError::Config(format!("必填项序列化失败: {e}")))?;
    let vars: HashMap<&str, &str> = HashMap::from([
        ("product_info", product_json.as_str()),
        ("collected_characteristics", kv_text.as_str()),
        ("required_attributes", required_json.as_str()),
    ]);
    let rendered = registry().render_pair(ID_ATTRIBUTE_MAP_FILL, &vars)?;
    let req = TextOptimizeRequest {
        original: rendered.user,
        field: FIELD.to_string(),
        context: json!({}),
        system: Some(rendered.system),
    };
    let ctx = CallContext::new()
        .with_field(FIELD)
        .with_prompt_id(ID_ATTRIBUTE_MAP_FILL);
    // AI 补缺只是增强（鉴权 401 / 网络 / 额度失败很常见）。失败时保留已完成的
    // 本地规则 / 精确 / 模糊匹配结果，不中断整个映射——否则采集特征一个都填不进去。
    let text = match with_call_context(ctx, ai.unwrap().optimize_text(req)).await {
        Ok(t) => t,
        Err(e) => {
            log::warn!("[attribute_map] AI 补缺失败，保留本地匹配结果: {e}");
            return Ok((out, stat));
        }
    };

    let cleaned = strip_json_fence(&text);
    let filled: Value = serde_json::from_str(cleaned).unwrap_or(json!([]));
    let allowed: std::collections::HashSet<i64> = required
        .iter()
        .filter_map(|r| r.get("id").and_then(|v| v.as_i64()))
        .collect();
    let all_attrs = category_attrs(category);
    if let Some(arr) = filled.as_array() {
        for item in arr {
            let id = item.get("id").and_then(|v| v.as_i64()).unwrap_or(0);
            if !allowed.contains(&id) {
                continue; // 编造 id 丢弃
            }
            let raw_values = item
                .get("values")
                .and_then(|v| v.as_array())
                .cloned()
                .unwrap_or_default();
            if raw_values.is_empty() {
                continue;
            }
            let req_attr = all_attrs.iter().find(|a| attr_id(a) == id);
            let values = match req_attr {
                Some(attr) => attach_dictionary_ids(attr, raw_values),
                None => raw_values,
            };
            out.push(MappedAttribute {
                id,
                complex_id: req_attr.map(attr_complex_id).unwrap_or(0),
                values,
                source: "ai".into(),
                confidence: 0.7,
                name_ru: req_attr.map(attr_name).unwrap_or_default(),
                required: true,
            });
            stat.ai += 1;
        }
    }
    // AI 补缺完成后重算剩余必填未填数，避免前端展示与实际已补项冲突。
    stat.unfilled_required = remaining_required(category, &out).len();
    Ok((out, stat))
}

fn strip_json_fence(s: &str) -> &str {
    let t = s.trim();
    if let Some(rest) = t.strip_prefix("```json") {
        return rest.strip_suffix("```").unwrap_or(rest).trim();
    }
    if let Some(rest) = t.strip_prefix("```") {
        return rest.strip_suffix("```").unwrap_or(rest).trim();
    }
    t
}
