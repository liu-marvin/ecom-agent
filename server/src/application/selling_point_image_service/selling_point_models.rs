//! 卖点图三段链的数据模型与解析工具（常量 / 入参出参 / 纯函数）。

use crate::ai::error::{AiError, AiResult};
use serde_json::{json, Value};

// ─────────────────────────── 常量 ───────────────────────────

/// 段状态：尚未执行。
pub const STATUS_PENDING: &str = "pending";
/// 段状态：成功。
pub const STATUS_SUCCESS: &str = "success";
/// 段状态：失败（`*_error` 列有原因）。
pub const STATUS_ERROR: &str = "error";

/// 生图默认尺寸（与 `AiModule::DEFAULT_IMAGE_SIZE` 对齐）。
pub const DEFAULT_SIZE: &str = "1024x1024";

/// 单次请求最多接受的参考图数量（与 provider 侧的编辑图上限同量级）。
pub const MAX_REFERENCE_IMAGES: usize = 4;

/// flag 关闭时的统一文案。
///
/// 抽成常量是为了让 handler 层与单测断言同一份字符串，而不是各写各的。
pub const DISABLED_MESSAGE: &str =
    "卖点图能力未启用：请在设置中打开 ai.flags.selling_point_image_enabled 后重试。";

// ─────────────────────────── 入参 / 出参 ───────────────────────────

/// 卖点图请求。
#[derive(Debug, Clone)]
pub struct SellingPointRequest {
    /// 关联商品 ID；无关联时 0。
    pub product_id: i64,
    /// 商品名称（进 vision / reason 两段的 prompt）。
    pub product_name: String,
    /// 商品类目。
    pub category: String,
    /// 运营补充说明；可为空。
    pub notes: String,
    /// 参考图 URL（第 ① 段的输入，**必填至少一张**）。
    pub reference_image_urls: Vec<String>,
    /// 期望出图张数。
    pub count: usize,
    /// 出图尺寸。
    pub size: String,
}

impl Default for SellingPointRequest {
    fn default() -> Self {
        Self {
            product_id: 0,
            product_name: String::new(),
            category: String::new(),
            notes: String::new(),
            reference_image_urls: Vec::new(),
            count: 1,
            size: DEFAULT_SIZE.to_string(),
        }
    }
}

impl SellingPointRequest {
    /// 从 HTTP body 解析（容忍字段缺失，用默认值补齐）。
    pub fn from_value(body: &Value) -> Self {
        let urls = body
            .get("reference_image_urls")
            .or_else(|| body.get("image_urls"))
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|x| x.as_str())
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .take(MAX_REFERENCE_IMAGES)
                    .collect::<Vec<String>>()
            })
            .unwrap_or_default();

        let size = body
            .get("size")
            .and_then(|v| v.as_str())
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .unwrap_or(DEFAULT_SIZE)
            .to_string();

        Self {
            product_id: body.get("product_id").and_then(|v| v.as_i64()).unwrap_or(0),
            product_name: str_field(body, "product_name")
                .or_else(|| str_field(body, "name"))
                .unwrap_or_default(),
            category: str_field(body, "category").unwrap_or_default(),
            notes: str_field(body, "notes").unwrap_or_default(),
            reference_image_urls: urls,
            count: body
                .get("count")
                .and_then(|v| v.as_u64())
                .map(|n| n.clamp(1, 4) as usize)
                .unwrap_or(1),
            size,
        }
    }

    /// 校验必填项。
    pub(crate) fn validate(&self) -> AiResult<()> {
        if self.reference_image_urls.is_empty() {
            return Err(AiError::Config(
                "卖点图需要至少一张参考图（reference_image_urls 为空）".to_string(),
            ));
        }
        Ok(())
    }
}

/// 三段链的完整产物（也是草稿表的内存映射）。
#[derive(Debug, Clone)]
pub struct SellingPointDraft {
    pub trace_id: String,
    pub product_id: i64,
    pub product_name: String,
    pub category: String,
    pub notes: String,
    pub source_image_urls: Vec<String>,
    pub vision_status: String,
    pub vision_json: Value,
    pub vision_error: String,
    pub reason_status: String,
    pub reason_json: Value,
    pub reason_error: String,
    pub image_status: String,
    pub image_urls: Vec<String>,
    pub image_error: String,
}

impl SellingPointDraft {
    /// 由请求初始化一份三段全 pending 的草稿。
    pub fn new(trace_id: String, req: &SellingPointRequest) -> Self {
        Self {
            trace_id,
            product_id: req.product_id,
            product_name: req.product_name.clone(),
            category: req.category.clone(),
            notes: req.notes.clone(),
            source_image_urls: req.reference_image_urls.clone(),
            vision_status: STATUS_PENDING.to_string(),
            vision_json: json!({}),
            vision_error: String::new(),
            reason_status: STATUS_PENDING.to_string(),
            reason_json: json!({}),
            reason_error: String::new(),
            image_status: STATUS_PENDING.to_string(),
            image_urls: Vec::new(),
            image_error: String::new(),
        }
    }

    /// 三段是否全部成功。
    pub fn is_complete(&self) -> bool {
        self.vision_status == STATUS_SUCCESS
            && self.reason_status == STATUS_SUCCESS
            && self.image_status == STATUS_SUCCESS
    }

    /// 还原成可重跑 image 段的请求（读草稿表得到的字段）。
    pub fn to_request(&self, count: usize, size: &str) -> SellingPointRequest {
        SellingPointRequest {
            product_id: self.product_id,
            product_name: self.product_name.clone(),
            category: self.category.clone(),
            notes: self.notes.clone(),
            reference_image_urls: self.source_image_urls.clone(),
            count,
            size: size.to_string(),
        }
    }

    /// 对外 JSON 形态。
    pub fn to_value(&self) -> Value {
        json!({
            "ok": self.is_complete(),
            "trace_id": self.trace_id,
            "product_id": self.product_id,
            "stages": {
                "vision": { "status": self.vision_status, "error": self.vision_error },
                "reason": { "status": self.reason_status, "error": self.reason_error },
                "image":  { "status": self.image_status,  "error": self.image_error  },
            },
            "vision": self.vision_json,
            "reason": self.reason_json,
            "image_urls": self.image_urls,
        })
    }
}

// ─────────────────────────── 工具函数 ───────────────────────────

/// 取字符串字段（trim 后为空视作缺失）。
fn str_field(body: &Value, key: &str) -> Option<String> {
    body.get(key)
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

/// 从模型输出里抠出 JSON 对象。
///
/// 三级容错（与 `review_summary_service::extract_json` 同款策略，
/// 但这里必须解析成**对象**：下一段要按键取值，拿到数组或标量等于没拿到）。
pub fn parse_json_object(text: &str, stage: &str) -> AiResult<Value> {
    let candidate = extract_json_fragment(text);
    let parsed: Value = serde_json::from_str(&candidate).map_err(|e| {
        AiError::ParseJson(format!(
            "{} 段输出不是合法 JSON: {}（原文前 200 字符: {}）",
            stage,
            e,
            text.chars().take(200).collect::<String>()
        ))
    })?;
    if !parsed.is_object() {
        return Err(AiError::ParseJson(format!(
            "{} 段输出应为 JSON 对象，实际是 {}",
            stage,
            type_name_of(&parsed)
        )));
    }
    Ok(parsed)
}

/// JSON 值的类型名（错误信息用）。
fn type_name_of(v: &Value) -> &'static str {
    match v {
        Value::Null => "null",
        Value::Bool(_) => "bool",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

/// 从可能包着 markdown 代码块的文本里提取 JSON 片段。
fn extract_json_fragment(text: &str) -> String {
    let trimmed = text.trim();
    if trimmed.starts_with('{') && trimmed.ends_with('}') {
        return trimmed.to_string();
    }
    if let Some(start) = trimmed.find("```") {
        let after = &trimmed[start + 3..];
        let code = after.strip_prefix("json").unwrap_or(after);
        if let Some(end) = code.find("```") {
            return code[..end].trim().to_string();
        }
    }
    if let Some(start) = trimmed.find('{') {
        if let Some(end) = trimmed.rfind('}') {
            if end > start {
                return trimmed[start..=end].to_string();
            }
        }
    }
    trimmed.to_string()
}
