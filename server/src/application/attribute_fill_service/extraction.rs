//! LLM 属性提取与俄文简介生成。
//!
//! 承载第四步（LLM 提取）与 `generate_description`。方法均为 `impl AttributeFillService`，
//! 通过 `self.ai` 调用 LLM 端口，并复用 `super::helpers::parse_json_robust` 解析模型输出。

use std::collections::HashMap;

use serde_json::{json, Value};

use crate::adapter_port::ai_port::{AiError, TextOptimizeRequest};
use crate::ai::prompt::{registry, ID_ATTRIBUTE_FILL};

use super::helpers::parse_json_robust;
use super::AttributeFillService;

impl AttributeFillService {
    /// best-effort 生成俄语商品简介（`description`）。失败/为空返回 None（不阻断主链路）。
    ///
    /// 供 ⑤ 补全段在草稿 description 为空时调用：输入标题/描述/类目/属性，
    /// 走 `ID_DESCRIPTION_GENERATE`（纯俄文 4-6 段简介，非 JSON）。
    pub(crate) async fn generate_description(&self, product_info: &Value) -> Option<String> {
        use crate::ai::prompt::{ID_DESCRIPTION_GENERATE, VAR_CONTEXT, VAR_FIELD, VAR_ORIGINAL};
        let name = product_info
            .get("name")
            .or_else(|| product_info.get("title"))
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim();
        if name.is_empty() {
            return None;
        }
        let original = format!(
            "商品标题：{}\n商品描述：{}\n类目名：{}",
            name,
            product_info
                .get("description")
                .and_then(|v| v.as_str())
                .unwrap_or("无"),
            product_info
                .get("category_name")
                .and_then(|v| v.as_str())
                .unwrap_or("无")
        );
        let context = json!({
            "category": product_info.get("category_name").and_then(|v| v.as_str()).unwrap_or(""),
            "title": name,
            "attributes": product_info.get("attributes").cloned().unwrap_or(json!([])),
            "bullets": product_info.get("bullets").cloned().unwrap_or(json!([])),
        });
        let context_str = context.to_string();
        let mut vars: HashMap<&str, &str> = HashMap::new();
        vars.insert(VAR_FIELD, "description");
        vars.insert(VAR_ORIGINAL, original.as_str());
        vars.insert(VAR_CONTEXT, context_str.as_str());
        let pair = registry()
            .render_pair(ID_DESCRIPTION_GENERATE, &vars)
            .ok()?;
        let req = TextOptimizeRequest {
            original: pair.user,
            field: "description".to_string(),
            context: json!({}),
            system: Some(pair.system),
        };
        // 与本文件 generate_keywords / fill_rich_content 一致：直接调 ai，
        // 埋点由调用方（ListingOptimizeService ⑤ 段）的 with_call_context 包裹。
        let text = self.ai.optimize_text(req).await.ok()?;
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return None;
        }
        Some(trimmed.to_string())
    }

    /// 第四步：LLM 提取。
    pub(crate) async fn extract_via_llm(
        &self,
        product_info: &Value,
        _cat_id: i64,
        _type_id: i64,
        schema: &[Value],
        dictionaries: &HashMap<i64, Vec<(i64, String)>>,
    ) -> Result<Value, String> {
        // 构造属性 schema 描述（含字典选项）
        let mut schema_desc: Vec<String> = Vec::new();
        for a in schema {
            let id = a.get("id").and_then(|v| v.as_i64()).unwrap_or(0);
            let name = a.get("name").and_then(|v| v.as_str()).unwrap_or("");
            // Ozon 复合属性通过 `complex_id` 表达父属性（schema 中直接给出）；
            // 旧字段名为 `category_id`。优先读取 `complex_id`，缺失时回退 `category_id`，
            // 避免复合属性永远被误判为 complex_id=0。
            let complex_id_in_attr = a
                .get("complex_id")
                .and_then(|v| v.as_i64())
                .or_else(|| a.get("category_id").and_then(|v| v.as_i64()))
                .unwrap_or(0);
            let complex_id = if complex_id_in_attr > 0 {
                complex_id_in_attr
            } else {
                0
            };

            let mut line = format!("属性ID={}, 名称={}, complex_id={}", id, name, complex_id);
            if let Some(pairs) = dictionaries.get(&id) {
                let opts: Vec<String> = pairs
                    .iter()
                    .map(|(vid, v)| format!("{{dictionary_value_id:{}, value:\"{}\"}}", vid, v))
                    .collect();
                line.push_str(&format!(
                    ", 字典属性(必须从下列 dictionary_value_id 中选择): [{}]",
                    opts.join("; ")
                ));
            }
            schema_desc.push(line);
        }

        let bullets = product_info
            .get("bullets")
            .and_then(|v| v.as_array())
            .map(|a| {
                a.iter()
                    .filter_map(|x| x.as_str().map(|s| s.to_string()))
                    .collect::<Vec<_>>()
                    .join("; ")
            })
            .unwrap_or_default();
        let images = product_info
            .get("images")
            .and_then(|v| v.as_array())
            .map(|a| {
                a.iter()
                    .filter_map(|x| x.as_str().map(|s| s.to_string()))
                    .collect::<Vec<_>>()
                    .join(", ")
            })
            .unwrap_or_default();

        let name_attr = product_info
            .get("name")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        let desc_attr = product_info
            .get("description")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        let cat_attr = product_info
            .get("category_name")
            .and_then(|v| v.as_str())
            .unwrap_or("");

        // P2：属性提取 prompt 统一收敛到内置 prompt（system 含运行期变量 `{schema}`，user 含商品字段）。
        let mut user_vars: HashMap<&str, &str> = HashMap::new();
        user_vars.insert("name", name_attr);
        user_vars.insert("description", desc_attr);
        user_vars.insert("category_name", cat_attr);
        user_vars.insert("bullets", bullets.as_str());
        user_vars.insert("images", images.as_str());
        let product_text = registry()
            .render(ID_ATTRIBUTE_FILL, &user_vars)
            .expect("内置 prompt ozon.attribute.fill.v1 模板变量缺失");

        let schema_text = schema_desc.join("\n");
        let mut sys_vars: HashMap<&str, &str> = HashMap::new();
        sys_vars.insert("schema", schema_text.as_str());
        let instruction = registry()
            .render_system(ID_ATTRIBUTE_FILL, &sys_vars)
            .expect("内置 prompt ozon.attribute.fill.v1 system 模板变量缺失");

        let req = TextOptimizeRequest {
            original: product_text,
            field: "attribute_extraction".to_string(),
            context: json!({}),
            system: Some(instruction),
        };

        match self.ai.optimize_text(req).await {
            Ok(text) => parse_json_robust(&text).map_err(|e| format!("LLM 返回非 JSON：{}", e)),
            Err(e) => Err(match e {
                AiError::RequestFailed(s) => s,
                AiError::ContentPolicy => "内容安全策略拦截".to_string(),
                AiError::NoImage => "未返回图片".to_string(),
            }),
        }
    }
}
