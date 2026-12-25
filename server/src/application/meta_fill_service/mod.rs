//! AI 一键填充（型号名称 / 主题标签 / 分类要点）服务。
//!
//! 一次 LLM 调用同时推断三个字段：
//! - `model_name`：型号标识（≤ 80 字符）；
//! - `theme_tags`：俄语主题标签数组（3-8 个，小写、无 `#` 前缀、去重）；
//! - `bullets`：分类要点数组（每项 `{type, text}`，覆盖 卖点 / 优势 / 目标人群 三类）。
//!
//! 流程沿用 `attribute_fill_service::fill_params` 的范式：
//! `AiPort::optimize_text` → 严格 JSON 解析 → 白名单过滤 → 返回结构化结果。
//! `ai_prompt_logs` 埋点由 L2（capability 层）经 [`with_call_context`] 自动写入，
//! 业务字段 `field="meta_fill"`、`prompt_id=ozon.meta.fill.v1`——P3 收口设计，
//! 新增入口天然带埋点（含 token 数与成本估算），无需手动 `insert`。
use std::sync::Arc;

use serde_json::{json, Value};

use crate::adapter_port::ai_port::{AiPort, TextOptimizeRequest};
use crate::ai::capability::{with_call_context, CallContext};
use crate::ai::prompt::{registry, ID_META_FILL, VAR_CONTEXT, VAR_FIELD, VAR_ORIGINAL};

mod sanitize;
// 向上游暴露 `contains_cjk`（旧调用点 `meta_fill_service::contains_cjk` 零改动）。
// `filter_*` 关联方法由下方 impl 门面委托，无需模块级重导出。
pub(crate) use sanitize::contains_cjk;

/// 本服务在 `ai_prompt_logs` 里的业务字段名。
const FIELD_META_FILL: &str = "meta_fill";

/// `bullets.type` 白名单（对应前端「卖点 / 优势 / 目标人群」三段展示）。
/// 定义在门面层，供 `sanitize::filter_bullets` 经全路径引用，且单测经
/// `use super::*` 直接使用，保持调用点零改动。
pub(crate) const BULLET_TYPE_WHITELIST: [&str; 3] =
    ["selling_point", "advantage", "target_audience"];

/// 上下文里 attributes 的最大条数（防止超长属性表撑爆 prompt）。
const MAX_CONTEXT_ATTRIBUTES: usize = 20;

/// AI 一键填充服务。
#[derive(Clone)]
pub struct MetaFillService {
    ai: Arc<dyn AiPort>,
    /// LLM 配置段（provider / text_model 等），用于诊断日志。
    ai_config: Value,
}

impl MetaFillService {
    pub fn new(ai: Arc<dyn AiPort>, ai_config: Value) -> Self {
        Self { ai, ai_config }
    }

    /// 一键填充：分析商品全量信息，回填 `model_name` / `theme_tags` / `bullets`。
    ///
    /// 返回 `{ "ok": true, "result": { model_name?, theme_tags, bullets: [{type,text}] } }`
    /// 或 `{ "ok": false, "error": "..." }`。
    ///
    /// `model_name` 在无法推断 / 超长时**缺省不返回**（前端只覆盖非空字段）；
    /// `theme_tags` / `bullets` 始终返回数组（过滤后可能为空，前端按长度判断）。
    pub async fn fill(&self, product_id: i64, product_info: &Value) -> Value {
        let provider = self
            .ai_config
            .get("provider")
            .and_then(|v| v.as_str())
            .unwrap_or("unknown");
        let model = self
            .ai_config
            .get("text_model")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        log::info!(
            "[AI一键填充] product_id={} provider={} model={}",
            product_id,
            provider,
            model
        );

        let original = Self::build_original(product_info);
        if original.trim().is_empty() {
            return json!({ "ok": false, "error": "商品信息为空，无法进行 AI 一键填充" });
        }
        let context = Self::build_context(product_info);

        let mut vars: std::collections::HashMap<&str, &str> = std::collections::HashMap::new();
        vars.insert(VAR_FIELD, FIELD_META_FILL);
        vars.insert(VAR_ORIGINAL, original.as_str());
        let context_str = context.to_string();
        vars.insert(VAR_CONTEXT, context_str.as_str());

        let rendered = match registry().render_pair(ID_META_FILL, &vars) {
            Ok(pair) => pair,
            Err(e) => return json!({ "ok": false, "error": format!("prompt 渲染失败：{}", e) }),
        };

        let req = TextOptimizeRequest {
            original: rendered.user,
            field: FIELD_META_FILL.to_string(),
            context: json!({}),
            system: Some(rendered.system),
        };

        // 埋点上下文：product_id + field + prompt_id 一并带下去，L2 自动写 ai_prompt_logs。
        let ctx = CallContext::new()
            .with_product_id(product_id)
            .with_field(FIELD_META_FILL)
            .with_prompt_id(ID_META_FILL);
        let text = with_call_context(ctx, self.ai.optimize_text(req)).await;

        let text = match text {
            Ok(t) => t,
            Err(e) => return json!({ "ok": false, "error": format!("AI 调用失败：{}", e) }),
        };

        // 严格 JSON 解析（先尝试整段；`extract_message_content` 通常已返回纯文本）。
        let parsed: Value = match serde_json::from_str(text.trim()) {
            Ok(v) => v,
            Err(e) => return json!({ "ok": false, "error": format!("AI 返回非合法 JSON: {}", e) }),
        };

        // 标题小写副本用于「theme_tags 不得与标题完全重复」过滤。
        let title_lower = product_info
            .get("name")
            .or_else(|| product_info.get("title"))
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .to_lowercase();

        let mut result = json!({
            "theme_tags": Self::filter_theme_tags(parsed.get("theme_tags"), &title_lower),
            "bullets": Self::filter_bullets(parsed.get("bullets")),
        });
        if let Some(model_name) = Self::filter_model_name(parsed.get("model_name")) {
            result["model_name"] = json!(model_name);
        }

        json!({ "ok": true, "result": result })
    }

    /// 构造「原始内容」：商品标题 / 描述 / 类目（供 LLM 直接阅读的文本）。
    fn build_original(product_info: &Value) -> String {
        let name = product_info
            .get("name")
            .or_else(|| product_info.get("title"))
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim();
        let description = product_info
            .get("description")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim();
        let category_name = product_info
            .get("category_name")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim();
        if name.is_empty() && description.is_empty() && category_name.is_empty() {
            return String::new();
        }
        format!(
            "商品标题：{}\n商品描述：{}\n类目名：{}",
            if name.is_empty() { "无" } else { name },
            if description.is_empty() {
                "无"
            } else {
                description
            },
            if category_name.is_empty() {
                "无"
            } else {
                category_name
            }
        )
    }

    /// 构造「上下文」JSON：完整商品信息摘要（attributes / images / enrichment 等）。
    fn build_context(product_info: &Value) -> Value {
        let name = product_info
            .get("name")
            .or_else(|| product_info.get("title"))
            .and_then(|v| v.as_str())
            .unwrap_or("");
        let attributes: Vec<Value> = product_info
            .get("attributes")
            .and_then(|v| v.as_array())
            .map(|arr| arr.iter().take(MAX_CONTEXT_ATTRIBUTES).cloned().collect())
            .unwrap_or_default();
        let bullets = Self::string_array(product_info, "bullets", 10);
        let images = Self::string_array(product_info, "images", 5);

        json!({
            "category_name": product_info.get("category_name").and_then(|v| v.as_str()).unwrap_or(""),
            "title": name,
            "description": product_info.get("description").and_then(|v| v.as_str()).unwrap_or(""),
            "attributes": attributes,
            "bullets": bullets,
            "images": images,
            "enrichment": product_info.get("enrichment").cloned().unwrap_or(Value::Null)
        })
    }

    /// 从 JSON 对象取字符串数组（按字符串元素过滤、去空、限长）。
    fn string_array(product_info: &Value, key: &str, limit: usize) -> Vec<String> {
        product_info
            .get(key)
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|x| x.as_str().map(|s| s.trim().to_string()))
                    .filter(|s| !s.is_empty())
                    .take(limit)
                    .collect()
            })
            .unwrap_or_default()
    }

    // 以下三个关联方法是 `sanitize` 纯过滤器的门面：保持 `fill` 与单测的
    // `Self::` / `MetaFillService::` 调用点零改动，过滤语义全部下沉到 `sanitize`。

    /// 过滤 `model_name`（语义见 `sanitize::filter_model_name`）。
    pub(crate) fn filter_model_name(v: Option<&Value>) -> Option<String> {
        sanitize::filter_model_name(v)
    }

    /// 过滤 `theme_tags`（语义见 `sanitize::filter_theme_tags`）。
    pub(crate) fn filter_theme_tags(v: Option<&Value>, title_lower: &str) -> Vec<String> {
        sanitize::filter_theme_tags(v, title_lower)
    }

    /// 过滤 `bullets`（语义见 `sanitize::filter_bullets`）。
    pub(crate) fn filter_bullets(v: Option<&Value>) -> Vec<Value> {
        sanitize::filter_bullets(v)
    }
}

#[cfg(test)]
#[path = "tests_meta_fill_service.rs"]
mod tests_meta_fill_service;
