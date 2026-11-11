//! 属性参数推断：根据 LLM 输出推断草稿补充参数（目标受众 / 保质期 / 重量 / 材料等）。
//!
//! 承载 `fill_params` 与参数白名单常量。方法为 `impl AttributeFillService`，
//! 复用 `super::helpers` 的纯函数做字符截断与数值/受众归一。

use std::collections::HashMap;

use serde_json::{json, Value};

use crate::adapter_port::ai_port::{AiError, TextOptimizeRequest};
use crate::ai::prompt::{registry, ID_ATTRIBUTE_PARAMS};

use super::AttributeFillService;
use super::helpers::{coerce_number, normalize_target_audience, parse_json_robust, truncate_chars};

impl AttributeFillService {
    /// 数值型参数字段白名单（对应前端 `type="number"` 输入框）。
    ///
    /// P2 增补 `dangerous_goods_class`（Ozon 危险品等级 1-9，LLM 推断）。
    pub const PARAM_NUMERIC_FIELDS: [&'static str; 8] = [
        "shelf_life_days",
        "product_weight_g",
        "items_per_package",
        "original_factory_quantity",
        "uei_quantity",
        "child_min_age",
        "child_max_age",
        "dangerous_goods_class",
    ];

    /// 文本型参数字段白名单（对应前端 `type="text"` 输入框）。
    pub const PARAM_TEXT_FIELDS: [&'static str; 6] = [
        "warranty_period",
        "configuration",
        "material",
        "group_name",
        "country_of_origin",
        "tnved_code",
    ];

    /// 根据 LLM 推断商品的补充属性参数（目标受众、保质期、重量、材料等）。
    ///
    /// 返回一个 JSON 对象：key 为草稿字段名，value 为推断值；
    /// 无法推断的字段不会出现在结果中（前端据此只覆盖有值的字段）。
    ///
    /// 安全保证：
    /// - 只返回 14 个白名单字段，LLM 返回的任何其他键一律丢弃；
    /// - 数值字段保证是 JSON number；
    /// - `target_audience` 保证是 成人/儿童/通用 之一。
    pub async fn fill_params(&self, product_info: &Value) -> Result<Value, AiError> {
        let name = product_info
            .get("name")
            .or_else(|| product_info.get("title"))
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim();
        let description = product_info
            .get("description")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        let category_name = product_info
            .get("category_name")
            .and_then(|v| v.as_str())
            .unwrap_or("");

        if name.is_empty() {
            return Err(AiError::RequestFailed(
                "商品名称为空，无法推断属性参数".to_string(),
            ));
        }

        let description_truncated = truncate_chars(description, 500);
        let mut vars: HashMap<&str, &str> = HashMap::new();
        vars.insert("name", name);
        vars.insert("description", description_truncated.as_str());
        vars.insert("category", category_name);

        // P2：属性参数 prompt 统一收敛到内置 prompt（system + user 模板）。
        let user_content = registry()
            .render(ID_ATTRIBUTE_PARAMS, &vars)
            .expect("内置 prompt ozon.attribute.params.v1 模板变量缺失");
        let system_prompt = registry()
            .get(ID_ATTRIBUTE_PARAMS)
            .map(|p| p.system.clone())
            .expect("内置 prompt ozon.attribute.params.v1 缺失（启动自检应已拦截）");

        let req = TextOptimizeRequest {
            original: user_content,
            field: "attribute_params".to_string(),
            context: json!({}),
            system: Some(system_prompt),
        };

        let text = self.ai.optimize_text(req).await?;
        let parsed: Value = parse_json_robust(&text).unwrap_or(Value::Null);

        // 只保留白名单字段，防止 LLM 返回意外/危险字段（如 pdf_file、ozon_video 等 URL 型字段）
        let mut result = json!({});

        if let Some(v) = parsed.get("target_audience") {
            if let Some(norm) = normalize_target_audience(v) {
                result["target_audience"] = norm;
            }
        }

        for key in Self::PARAM_NUMERIC_FIELDS.iter() {
            if let Some(v) = parsed.get(*key) {
                if v.is_null() {
                    continue;
                }
                if let Some(num) = coerce_number(v) {
                    result[*key] = num;
                }
            }
        }

        for key in Self::PARAM_TEXT_FIELDS.iter() {
            if let Some(v) = parsed.get(*key) {
                let s = match v {
                    Value::String(s) => s.trim().to_string(),
                    Value::Number(n) => n.to_string(),
                    _ => continue,
                };
                // 过滤空值与模型常见的占位词
                if s.is_empty()
                    || s == "未知"
                    || s == "无"
                    || s.eq_ignore_ascii_case("null")
                    || s.eq_ignore_ascii_case("n/a")
                    || s.eq_ignore_ascii_case("unknown")
                {
                    continue;
                }
                result[*key] = json!(s);
            }
        }

        Ok(result)
    }
}
