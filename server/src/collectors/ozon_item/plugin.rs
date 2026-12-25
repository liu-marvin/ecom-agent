//! Ozon 插件 API（sku3 属性）解析。
//!
//! 属性键与单位换算常量集中在此，避免散落到解析逻辑里。

use serde_json::Value;

/// 9456 → 长(length_cm)，9455 → 宽(width_cm)，9454 → 高(height_cm)；4497 → 重(weight_kg)。
pub const ATTR_KEY_LENGTH: &str = "9456";
pub const ATTR_KEY_WIDTH: &str = "9455";
pub const ATTR_KEY_HEIGHT: &str = "9454";
pub const ATTR_KEY_WEIGHT: &str = "4497";

/// 单位换算常量（集中在 collectors.rs，避免散落）：mm→cm，g→kg。
pub const MM_TO_CM: f64 = 0.1;
pub const G_TO_KG: f64 = 0.001;

/// 插件 API 解析出的尺寸/重量（已换算为 cm/kg）。
/// 字段对齐设计文档 §3.4：`length_cm`/`width_cm`/`height_cm`/`weight_kg`。
#[derive(Debug, Clone, Default)]
pub struct PluginSizeWeight {
    pub length_cm: f64,
    pub width_cm: f64,
    pub height_cm: f64,
    pub weight_kg: f64,
}

/// 解析插件 API 返回的 sku3 属性，抽取尺寸/重量（单位已换算为 cm/kg）。
///
/// 仅在 `code == 1` 且 `data.data.attributes` 存在时解析；其余情况返回全 0（调用方据此判定缺失）。
///
/// 属性键映射（锁定，详见设计文档 §8 待明确 1，需联调实测确认）：
/// - `9456` → 长(length_cm)
/// - `9455` → 宽(width_cm)
/// - `9454` → 高(height_cm)
/// - `4497` → 重(weight_kg)
///
/// 单位换算：`attributes` 值单位为 **mm**（尺寸）→ ×`MM_TO_CM` 得 cm；**g**（重量）→ ×`G_TO_KG` 得 kg。
/// 任一字段缺失则保持 0（最终写入 NULL）。
pub fn parse_plugin_attributes(resp: &Value) -> PluginSizeWeight {
    let mut sw = PluginSizeWeight::default();
    let code = resp.get("code").and_then(|x| x.as_i64()).unwrap_or(0);
    let attributes = resp
        .get("data")
        .and_then(|d| d.get("data"))
        .and_then(|dd| dd.get("attributes"))
        .and_then(|a| a.as_array());
    if code != 1 || attributes.is_none() {
        return sw; // 全 0（缺失 / 未登录 / 业务错误）
    }
    for attr in attributes.unwrap() {
        let key = attr.get("key").and_then(|x| x.as_str()).unwrap_or("");
        let val = attr
            .get("value")
            .and_then(|x| x.as_f64())
            .or_else(|| {
                attr.get("value")
                    .and_then(|x| x.as_str())
                    .and_then(|s| s.trim().parse::<f64>().ok())
            })
            .unwrap_or(0.0);
        match key {
            ATTR_KEY_LENGTH => sw.length_cm = val * MM_TO_CM,
            ATTR_KEY_WIDTH => sw.width_cm = val * MM_TO_CM,
            ATTR_KEY_HEIGHT => sw.height_cm = val * MM_TO_CM,
            ATTR_KEY_WEIGHT => sw.weight_kg = val * G_TO_KG,
            _ => {}
        }
    }
    sw
}
