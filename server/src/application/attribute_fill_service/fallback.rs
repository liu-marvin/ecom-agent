//! 无 schema 降级模式（Plan B）：prompt 构造与 LLM 输出解析。
//!
//! 降级模式下不调用任何 Ozon API，仅让 LLM 凭商品文本归纳 `name/value` 属性对。
//! 承载 `build_fallback_prompt` / `parse_fallback_attributes` 两个纯函数与
//! `fill_attributes_fallback` 方法，纯函数复用 `super::helpers` 的同一实现。

use std::collections::{HashMap, HashSet};

use serde_json::{json, Value};

use crate::adapter_port::ai_port::TextOptimizeRequest;
use crate::ai::prompt::{registry, ID_ATTRIBUTE_FALLBACK};
use crate::application::meta_fill_service::contains_cjk;

use super::helpers::{parse_json_robust, truncate_chars, FALLBACK_MAX_ATTRIBUTES};
use super::AttributeFillService;

/// 拼装降级模式的「商品信息」文本（作为 LLM 的 user content）。
///
/// 只包含商品自身信息（标题 / 描述 / 类目名 / 卖点 / 图片链接），
/// **绝不包含**任何 Ozon 属性 schema —— 这正是「降级」的含义。
pub(crate) fn build_fallback_prompt(product_info: &Value) -> String {
    let str_field = |key: &str| -> String {
        product_info
            .get(key)
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .to_string()
    };

    // 前端传的是 `name`；`title` 作为兼容别名。
    let mut title = str_field("name");
    if title.is_empty() {
        title = str_field("title");
    }
    let description = truncate_chars(&str_field("description"), 800);
    let category_name = str_field("category_name");

    let join_strings = |key: &str, limit: usize| -> String {
        product_info
            .get(key)
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|v| v.as_str())
                    .map(|s| s.trim())
                    .filter(|s| !s.is_empty())
                    .take(limit)
                    .collect::<Vec<_>>()
                    .join(", ")
            })
            .unwrap_or_default()
    };
    let bullets = join_strings("bullets", 10);
    let image_urls = join_strings("images", 3);

    // 缺字段时用「无」占位（与 P2 前逐字一致），再交给 registry 渲染内置模板。
    let none = "无";
    let mut vars: HashMap<&str, &str> = HashMap::new();
    vars.insert(
        "title",
        if title.is_empty() {
            none
        } else {
            title.as_str()
        },
    );
    vars.insert(
        "description",
        if description.is_empty() {
            none
        } else {
            description.as_str()
        },
    );
    vars.insert(
        "category_name",
        if category_name.is_empty() {
            none
        } else {
            category_name.as_str()
        },
    );
    vars.insert(
        "bullets",
        if bullets.is_empty() {
            none
        } else {
            bullets.as_str()
        },
    );
    vars.insert(
        "image_urls",
        if image_urls.is_empty() {
            none
        } else {
            image_urls.as_str()
        },
    );

    registry()
        .render(ID_ATTRIBUTE_FALLBACK, &vars)
        .expect("内置 prompt ozon.attribute.fallback.v1 模板变量缺失（应与 build_fallback_prompt 保持同步）")
}

/// 解析降级模式 LLM 输出，规整为 `[{ "name": String, "value": String }]`。
///
/// 兼容三种形态：
/// - 直接数组 `[{name, value}, ...]`
/// - 包裹对象 `{ "attributes": [...] }`
/// - 扁平对象 `{ "品牌": "Nike", "颜色": "黑色" }`
///
/// 过滤规则：丢弃空名/空值、常见占位词（未知 / 无 / null / n/a），按 name 去重，
/// 最多保留 [`FALLBACK_MAX_ATTRIBUTES`] 条。返回值**不含** id / complex_id。
pub(crate) fn parse_fallback_attributes(text: &str) -> Vec<Value> {
    let parsed = match parse_json_robust(text) {
        Ok(v) => v,
        Err(_) => return Vec::new(),
    };

    let is_placeholder = |s: &str| -> bool {
        let t = s.trim();
        t.is_empty()
            || t == "未知"
            || t == "无"
            || t == "暂无"
            || t.eq_ignore_ascii_case("null")
            || t.eq_ignore_ascii_case("none")
            || t.eq_ignore_ascii_case("n/a")
            || t.eq_ignore_ascii_case("unknown")
    };

    // 把任意标量（字符串 / 数字 / 布尔 / 数组）压成可读文本
    fn scalar_to_string(v: &Value) -> String {
        match v {
            Value::String(s) => s.trim().to_string(),
            Value::Number(n) => n.to_string(),
            Value::Bool(b) => b.to_string(),
            Value::Array(arr) => arr
                .iter()
                .map(scalar_to_string)
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
                .join(", "),
            _ => String::new(),
        }
    }

    // 统一收敛为 (name, value) 序列
    let mut pairs: Vec<(String, String)> = Vec::new();
    let array_source = if parsed.is_array() {
        Some(parsed.clone())
    } else {
        parsed
            .get("attributes")
            .filter(|v| v.is_array())
            .cloned()
            .or_else(|| parsed.get("result").filter(|v| v.is_array()).cloned())
    };

    if let Some(Value::Array(items)) = array_source {
        for item in items {
            let name = item
                .get("name")
                .or_else(|| item.get("key"))
                .or_else(|| item.get("label"))
                .map(scalar_to_string)
                .unwrap_or_default();
            let value = item
                .get("value")
                .or_else(|| item.get("values"))
                .map(scalar_to_string)
                .unwrap_or_default();
            pairs.push((name, value));
        }
    } else if let Some(obj) = parsed.as_object() {
        for (k, v) in obj {
            pairs.push((k.trim().to_string(), scalar_to_string(v)));
        }
    }

    let mut seen: HashSet<String> = HashSet::new();
    let mut result: Vec<Value> = Vec::new();
    for (name, value) in pairs {
        if is_placeholder(&name) || is_placeholder(&value) {
            continue;
        }
        // ★ Ozon 上架合规：属性 name / value 都不得含中文（CJK）。LLM 偶发在中文 source
        //   下原样输出"商品类型/电池规格"等中文标签，直接拒绝整条以免混入 attributes 数组。
        //   这些字段在前端编辑面板里无意义（草稿是给俄罗斯消费者看的）。
        if contains_cjk(&name) || contains_cjk(&value) {
            log::warn!(
                "[AI属性填充] 拒绝含 CJK 的属性条目：name={:?}, value={:?}",
                name,
                value
            );
            continue;
        }
        if !seen.insert(name.clone()) {
            continue;
        }
        result.push(json!({ "name": name, "value": value }));
        if result.len() >= FALLBACK_MAX_ATTRIBUTES {
            break;
        }
    }
    result
}

impl AttributeFillService {
    /// 无 schema 降级模式：当 Ozon 属性 schema 无法获取（类目失效 / 404 等）时，
    /// 直接根据商品信息让 LLM 归纳属性键值对。
    ///
    /// 与正常模式的本质区别：
    /// - prompt 中**不含任何 Ozon schema**（无属性 ID、无字典值）；
    /// - 返回的属性**不含** `id` / `complex_id`，仅有 `name` / `value`；
    /// - 结果标记 `"fallback": true`，由前端以「未映射属性」形态展示供用户确认。
    ///
    /// 返回：
    /// - 成功 `{ ok: true, fallback: true, attributes: [{name, value}], confidence }`
    /// - 失败 `{ ok: false, error: String }`
    ///
    /// 注：与任务描述中的草案签名不同，这里不接收 `shop_config`。
    /// 降级模式完全不调用 Ozon API，AI 端口已在 [`Self::fill`] 中由 `llm` 配置
    /// 通过 `ai::AiModule::port_from_legacy` 构建并注入为 `self.ai`，无需（也不应）用店铺配置重建。
    pub(crate) async fn fill_attributes_fallback(&self, product_info: &Value) -> Value {
        let product_text = build_fallback_prompt(product_info);

        // 商品标题与描述都为空时，LLM 只能凭空编造，直接判定失败。
        let has_title = product_info
            .get("name")
            .or_else(|| product_info.get("title"))
            .and_then(|v| v.as_str())
            .map(|s| !s.trim().is_empty())
            .unwrap_or(false);
        let has_description = product_info
            .get("description")
            .and_then(|v| v.as_str())
            .map(|s| !s.trim().is_empty())
            .unwrap_or(false);
        if !has_title && !has_description {
            return json!({
                "ok": false,
                "error": "降级模式失败：商品标题与描述均为空，无法推断任何属性。"
            });
        }

        let req = TextOptimizeRequest {
            original: product_text,
            field: "attribute_fallback".to_string(),
            context: json!({}),
            system: Some(
                registry()
                    .get(ID_ATTRIBUTE_FALLBACK)
                    .map(|p| p.system.clone())
                    .expect("内置 prompt ozon.attribute.fallback.v1 缺失（启动自检应已拦截）"),
            ),
        };

        match self.ai.optimize_text(req).await {
            Ok(text) => {
                let attributes = parse_fallback_attributes(&text);
                if attributes.is_empty() {
                    return json!({
                        "ok": false,
                        "error": "降级模式失败：LLM 未返回可用的属性键值对。"
                    });
                }
                log::info!(
                    "[AI属性填充] 降级模式成功生成 {} 项属性（未绑定 Ozon 属性 ID）",
                    attributes.len()
                );
                json!({
                    "ok": true,
                    "fallback": true,
                    "attributes": attributes,
                    "complex_attributes": [],
                    "rich_content": [],
                    "keywords": [],
                    "confidence": 0.5
                })
            }
            Err(e) => {
                log::error!("[AI属性填充] 降级模式 LLM 调用失败: {}", e);
                json!({
                    "ok": false,
                    "error": format!("降级模式也失败：{}", e)
                })
            }
        }
    }
}
