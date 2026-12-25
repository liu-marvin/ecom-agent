//! 纯函数工具：JSON 稳健解析、字符级截断、数值规整、目标受众归一、降级提取归一。
//!
//! 本模块不依赖 `AttributeFillService` 实例，仅做无副作用的数据转换，供各子模块复用。

use serde_json::{json, Value};

/// 从 Ozon 响应/LLM 文本中稳健解析 JSON（容忍 markdown 代码块与前后噪声）。
pub(crate) fn parse_json_robust(text: &str) -> Result<Value, String> {
    let trimmed = text.trim();

    // 1) 直接解析
    if let Ok(v) = serde_json::from_str::<Value>(trimmed) {
        return Ok(v);
    }

    // 2) 去掉 ```json ... ``` 围栏
    let mut s = trimmed.to_string();
    if s.starts_with("```") {
        if let Some(pos) = s.find('\n') {
            s = s[pos + 1..].to_string();
        }
        if let Some(pos) = s.rfind("```") {
            s = s[..pos].to_string();
        }
    }

    // 3) 截取第一个 [ 或 { 到最后一个 ] 或 }
    let start = s.find(|c| c == '[' || c == '{');
    let end = s.rfind(|c| c == ']' || c == '}');
    if let (Some(i), Some(j)) = (start, end) {
        if i <= j {
            if let Ok(v) = serde_json::from_str::<Value>(&s[i..=j]) {
                return Ok(v);
            }
        }
    }

    Err("无法解析为 JSON".to_string())
}

/// 按「字符」而非「字节」截断字符串，避免在多字节 UTF-8（中文）中间切断导致 panic。
///
/// `&s[..n]` 对含中文的字符串是不安全的：若第 n 个字节位于某个汉字内部，
/// Rust 会直接 panic。商品描述几乎必然含中文，因此必须走字符级截断。
pub(crate) fn truncate_chars(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        return s.to_string();
    }
    let mut out: String = s.chars().take(max_chars).collect();
    out.push('…');
    out
}

/// 将 LLM 返回值规整为 JSON 数字。
///
/// LLM 常把数字写成字符串（`"300"`、`"300 g"`），前端的 `type="number"` 输入框
/// 需要真正的数字，因此这里统一转换；无法解析为正常数字时返回 `None`（丢弃该字段）。
pub(crate) fn coerce_number(v: &Value) -> Option<Value> {
    match v {
        Value::Number(_) => Some(v.clone()),
        Value::String(s) => {
            let t = s.trim();
            if t.is_empty() {
                return None;
            }
            // 允许 "300 g" / "12个月" 这类带单位写法：取前导数字部分
            let numeric: String = t
                .chars()
                .take_while(|c| c.is_ascii_digit() || *c == '.' || *c == '-')
                .collect();
            if numeric.is_empty() {
                return None;
            }
            if let Ok(i) = numeric.parse::<i64>() {
                return Some(json!(i));
            }
            if let Ok(f) = numeric.parse::<f64>() {
                if f.is_finite() {
                    return serde_json::Number::from_f64(f).map(Value::Number);
                }
            }
            None
        }
        _ => None,
    }
}

/// 规整 `target_audience`，只允许 成人 / 儿童 / 通用 三个取值（对应前端 select 选项）。
pub(crate) fn normalize_target_audience(v: &Value) -> Option<Value> {
    let s = v.as_str()?.trim();
    if s.is_empty() {
        return None;
    }
    let matched = if s.contains("成人") || s.contains("成年") || s.eq_ignore_ascii_case("adult")
    {
        "成人"
    } else if s.contains("儿童") || s.contains("小孩") || s.eq_ignore_ascii_case("kids") {
        "儿童"
    } else if s.contains("通用") || s.contains("全年龄") || s.eq_ignore_ascii_case("unisex") {
        "通用"
    } else {
        return None;
    };
    Some(json!(matched))
}

/// 兼容 LLM 返回 `{ "attributes": [...] }` 与直接返回数组两种形态。
pub(crate) fn normalize_extracted(extracted: &Value) -> Value {
    if extracted.is_array() {
        extracted.clone()
    } else if let Some(arr) = extracted.get("attributes").and_then(|v| v.as_array()) {
        Value::Array(arr.clone())
    } else {
        Value::Array(vec![])
    }
}

/// 降级模式的 system 指令现统一收敛到 [`crate::ai::prompt::ID_ATTRIBUTE_FALLBACK`]
/// （见 `builtin.rs` 的 `SYSTEM_ATTRIBUTE_FALLBACK`），此处不再内联重复文案。
/// 关键约束不变：**不包含任何 Ozon 属性 schema 信息**（没有属性 ID、没有字典值），
/// 因此模型只能凭商品文本自由归纳属性名/属性值。

/// 降级模式属性数量上限，避免 LLM 返回超长数组撑爆前端表格。
pub(crate) const FALLBACK_MAX_ATTRIBUTES: usize = 20;
