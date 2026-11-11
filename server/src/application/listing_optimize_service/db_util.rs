//! 纯工具函数：run_id 生成、run 完成判定、product_info 组装、店铺配置解析、
//! JSON 序列化与解析容错。

use serde_json::{json, Value};

use crate::ai::error::{AiError, AiResult};
use crate::persistence::blocking::get_one_vals;

use super::model::{ListingOptimizeRun, STATUS_IN_PROGRESS, STATUS_PENDING};

/// 生成 uuid v4 格式的 run_id（用 rand 拼装，不引 uuid crate——铁律零新依赖）。
pub(crate) fn new_run_id() -> String {
    use rand::Rng;
    let mut bytes = [0u8; 16];
    rand::thread_rng().fill(&mut bytes);
    bytes[6] = (bytes[6] & 0x0f) | 0x40; // version 4
    bytes[8] = (bytes[8] & 0x3f) | 0x80; // variant 10
    let b = bytes;
    format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7], b[8], b[9], b[10], b[11], b[12], b[13], b[14], b[15]
    )
}

/// 判断 run 是否已编排完成（4 段均非 pending/in_progress）。
pub(crate) fn is_run_finished(run: &ListingOptimizeRun) -> bool {
    ![
        &run.vision_status,
        &run.category_status,
        &run.attributes_status,
        &run.params_status,
        &run.complete_status,
        &run.validate_status,
    ]
    .iter()
    .any(|s| **s == STATUS_PENDING || **s == STATUS_IN_PROGRESS)
}

/// 从 collected_products + listing_drafts 组装 product_info。
pub(crate) async fn build_product_info(product_id: i64, draft_id: i64) -> Value {
    let mut info = json!({});
    // 商品原始数据。
    if product_id > 0 {
        if let Ok(Some(p)) = get_one_vals(
            "SELECT * FROM collected_products WHERE id=?".to_string(),
            vec![json!(product_id)],
        )
        .await
        {
            info = p;
        }
    }
    // draft 覆盖/补充（draft 更接近最终上架形态）。
    if draft_id > 0 {
        if let Ok(Some(d)) = get_one_vals(
            "SELECT * FROM listing_drafts WHERE id=?".to_string(),
            vec![json!(draft_id)],
        )
        .await
        {
            for key in [
                "name",
                "description",
                "images",
                "attributes",
                "description_category_id",
                "type_id",
                "bullets",
                "extra_data",
            ] {
                if let Some(v) = d.get(key) {
                    info[key] = v.clone();
                }
            }
            if let Some(name) = d.get("name") {
                info["title"] = name.clone();
            }
        }
    }
    // name / title 双向兜底：
    // - `collected_products` 以 `title` 存商品名，`listing_drafts` 以 `name` 存；
    // - 下游 `fill_params`（参数填充段）只认 `name`，`stage_vision` / `stage_category`
    //   也优先读 `name`；
    // 必须双向补齐，否则 create 模式（无 draft，draft_id=0）下 product_info 只有
    // `title` 没有 `name`，导致参数填充段 `fill_params` 因 name 为空而判定失败（红 X）。
    if info.get("name").is_none() {
        if let Some(title) = info.get("title") {
            info["name"] = title.clone();
        }
    }
    if info.get("title").is_none() {
        if let Some(name) = info.get("name") {
            info["title"] = name.clone();
        }
    }
    // notes 缺省。
    if info.get("notes").is_none() {
        info["notes"] = json!("");
    }
    info
}

/// 从 Value 取字符串字段，缺省空串。
pub(crate) fn str_of(v: &Value, key: &str) -> String {
    v.get(key)
        .and_then(|x| x.as_str())
        .unwrap_or("")
        .to_string()
}

/// 读取店铺凭证配置（shop_id 优先，缺省取第一个凭证完整的 shop）。
pub(crate) async fn resolve_shop_config(shop_id: i64) -> Value {
    if shop_id > 0 {
        if let Ok(Some(s)) = get_one_vals(
            "SELECT * FROM shops WHERE id=?".to_string(),
            vec![json!(shop_id)],
        )
        .await
        {
            if !str_of(&s, "client_id").is_empty() && !str_of(&s, "api_key").is_empty() {
                return s;
            }
        }
    }
    get_one_vals(
        "SELECT * FROM shops WHERE client_id != '' AND api_key != '' ORDER BY id ASC LIMIT 1"
            .to_string(),
        vec![],
    )
    .await
    .unwrap_or(None)
    .unwrap_or(json!({}))
}

/// 序列化为 TEXT 列内容（失败时退化成空对象，绝不让落库因序列化炸掉）。
pub(crate) fn to_json_text(v: &Value) -> String {
    serde_json::to_string(v).unwrap_or_else(|_| "{}".to_string())
}

/// 从模型输出里抠出 JSON 对象（与 selling_point_image_service 同款三级容错）。
pub(crate) fn parse_json_object(text: &str, stage: &str) -> AiResult<Value> {
    let trimmed = text.trim();
    let candidate = if trimmed.starts_with('{') && trimmed.ends_with('}') {
        trimmed.to_string()
    } else if let Some(start) = trimmed.find("```") {
        let after = &trimmed[start + 3..];
        let code = after.strip_prefix("json").unwrap_or(after);
        if let Some(end) = code.find("```") {
            code[..end].trim().to_string()
        } else {
            trimmed.to_string()
        }
    } else if let Some(start) = trimmed.find('{') {
        if let Some(end) = trimmed.rfind('}') {
            if end > start {
                trimmed[start..=end].to_string()
            } else {
                trimmed.to_string()
            }
        } else {
            trimmed.to_string()
        }
    } else {
        trimmed.to_string()
    };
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
            "{} 段输出应为 JSON 对象，实际是 {:?}",
            stage, parsed
        )));
    }
    Ok(parsed)
}
