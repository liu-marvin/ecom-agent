//! 配置用例服务：前端配置视图的读取与持久化。
//! 原 `lib.rs` 的 `config_get`/`config_set`。
use crate::config;
use serde_json::{json, Value};

/// 把可能以字符串形式到达的布尔开关归一化为 `bool`。
///
/// 接受：JSON 布尔、字符串 "true"/"false"/"1"/"0"/"on"/"off"、数字 0/1。
/// 无法识别（空串、其它字符串、null）返回 `None`，由调用方跳过写入，
/// 避免「一次误删就无法恢复」。
fn normalize_bool(v: &Value) -> Option<bool> {
    match v {
        Value::Bool(b) => Some(*b),
        Value::String(s) => match s.trim().to_ascii_lowercase().as_str() {
            "true" | "1" | "on" | "yes" => Some(true),
            "false" | "0" | "off" | "no" => Some(false),
            _ => None,
        },
        Value::Number(n) => Some(n.as_f64().map(|x| x > 0.0).unwrap_or(false)),
        _ => None,
    }
}

/// 校验费率字段（必须为数字且位于 0.0 ~ 1.0）。
fn validate_rate(v: &Value, field: &str) -> Option<String> {
    let Some(rate) = v.as_f64() else {
        return Some(format!("{} 必须为数字，实际 {}", field, v));
    };
    if !(0.0..=1.0).contains(&rate) {
        Some(format!("{} 必须在 0.0 ~ 1.0 之间，实际 {}", field, rate))
    } else {
        None
    }
}

/// 校验非负金额字段（必须为数字且 >= 0）。
fn validate_non_negative_amount(v: &Value, field: &str) -> Option<String> {
    let Some(amt) = v.as_f64() else {
        return Some(format!("{} 必须为数字，实际 {}", field, v));
    };
    if amt < 0.0 {
        Some(format!("{} 不能为负数，实际 {}", field, amt))
    } else {
        None
    }
}

/// 校验蓝海 5 维默认权重（均需为非负整数且总和 > 0）。
fn validate_selection_weights(incoming: &serde_json::Map<String, Value>) -> Option<String> {
    let Some(weights_val) = incoming.get("blue_ocean_weights") else {
        return None;
    };
    let Some(obj) = weights_val.as_object() else {
        return Some("blue_ocean_weights 必须是对象".to_string());
    };
    let mut sum = 0_u64;
    for key in [
        "demand",
        "price_space",
        "competition",
        "fulfillment",
        "risk_health",
    ] {
        if let Some(raw) = obj.get(key) {
            let Some(n) = raw.as_u64() else {
                return Some(format!("权重 {} 必须为非负整数", key));
            };
            sum = sum.saturating_add(n);
        }
    }
    if sum == 0 {
        return Some("5 维蓝海权重总和必须大于 0".to_string());
    }
    None
}

pub struct ConfigService;

impl ConfigService {
    /// 前端保存时会把未改动的字段以空串下发；这些凭据字段的空串必须保留旧值，
    /// 否则已配置的登录态会被一次「保存设置」清空。拼多多三个字段原先漏配，
    /// 导致 pdd_cookie 被空串覆盖（表现为会话明明登录过却读不到凭据）。
    pub(crate) fn is_sensitive_ozon_field(k: &str) -> bool {
        matches!(
            k,
            "session_cookie"
                | "client_id"
                | "api_key"
                | "a1688_cookie"
                | "pdd_cookie"
                | "pdd_phone"
                | "pdd_password"
                | "maozi_phone"
                | "maozi_password"
        )
    }

    pub fn get() -> Value {
        let c = config::load();
        let llm = c.get("llm").cloned().unwrap_or(json!({}));
        let pricing = c.get("pricing").cloned().unwrap_or(json!({}));
        let browser = c.get("browser").cloned().unwrap_or(json!({}));
        json!({
            "llm": {
                "provider": llm.get("provider").and_then(|s| s.as_str()).unwrap_or("deepseek"),
                "base_url": llm.get("base_url").and_then(|s| s.as_str()).unwrap_or("https://api.deepseek.com/v1"),
                "model": llm.get("model").and_then(|s| s.as_str()).unwrap_or("deepseek-chat"),
                "has_key": !llm.get("api_key").and_then(|v| v.as_str()).unwrap_or("").is_empty()
            },
            "ozon": {
                "api_base": c.get("ozon").and_then(|v| v.get("api_base")).and_then(|v| v.as_str()).unwrap_or("https://api-seller.ozon.ru"),
                "has_session_cookie": !c.get("ozon").and_then(|v| v.get("session_cookie")).and_then(|v| v.as_str()).unwrap_or("").is_empty(),
                "has_client_id": !c.get("ozon").and_then(|v| v.get("client_id")).and_then(|v| v.as_str()).unwrap_or("").is_empty(),
                "has_api_key": !c.get("ozon").and_then(|v| v.get("api_key")).and_then(|v| v.as_str()).unwrap_or("").is_empty(),
                "has_a1688_cookie": !c.get("ozon").and_then(|v| v.get("a1688_cookie")).and_then(|v| v.as_str()).unwrap_or("").is_empty(),
                // 拼多多 Cookie：只回「是否已配置」的布尔位，cookie 值永不下发到前端。
                "has_pdd_cookie": !c.get("ozon").and_then(|v| v.get("pdd_cookie")).and_then(|v| v.as_str()).unwrap_or("").is_empty(),
            },
            "source": {
                // 1688 采集条数：字段名与默认逻辑保持原样。
                "top_x": c.get("source")
                    .and_then(|s| s.get("top_x"))
                    .and_then(|v| v.as_u64())
                    .unwrap_or(1),
                // 拼多多采集开关（默认关）。与 top_x 同段但互不影响。
                "pdd_enabled": c.get("source")
                    .and_then(|s| s.get("pdd_enabled"))
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false),
                // 拼多多采集条数：独立于 1688 的 top_x。
                "pdd_top_x": c.get("source")
                    .and_then(|s| s.get("pdd_top_x"))
                    .and_then(|v| v.as_u64())
                    .unwrap_or(1),
                // 相关性闸门：召回候选倍率与判定阈值。
                "candidate_multiplier": c.get("source")
                    .and_then(|s| s.get("candidate_multiplier"))
                    .and_then(|v| v.as_u64())
                    .unwrap_or(3),
                "relevance": c.get("source")
                    .and_then(|s| s.get("relevance"))
                    .cloned()
                    .unwrap_or_else(|| json!({}))
            },
            "pricing": {
                "withdrawal_fee_rate": pricing.get("withdrawal_fee_rate").and_then(|v| v.as_f64()).unwrap_or(0.0),
                "payment_processing_fee_rate": pricing.get("payment_processing_fee_rate").and_then(|v| v.as_f64()).unwrap_or(0.0),
                "default_domestic_logistics": pricing.get("default_domestic_logistics").and_then(|v| v.as_f64()).unwrap_or(0.0),
                "default_agent_fee": pricing.get("default_agent_fee").and_then(|v| v.as_f64()).unwrap_or(0.0),
                "default_other_fee": pricing.get("default_other_fee").and_then(|v| v.as_f64()).unwrap_or(0.0),
                "default_packaging_fee": pricing.get("default_packaging_fee").and_then(|v| v.as_f64()).unwrap_or(0.0),
                "default_ad_fee_rate": pricing.get("default_ad_fee_rate").and_then(|v| v.as_f64()).unwrap_or(0.05),
                "default_return_reserve_rate": pricing.get("default_return_reserve_rate").and_then(|v| v.as_f64()).unwrap_or(0.0),
                "default_fx_buffer_rate": pricing.get("default_fx_buffer_rate").and_then(|v| v.as_f64()).unwrap_or(0.0),
                "default_logistics_provider": pricing.get("default_logistics_provider").and_then(|v| v.as_str()).unwrap_or(""),
                "default_shipping_method": pricing.get("default_shipping_method").and_then(|v| v.as_str()).unwrap_or(""),
                "default_target_margin": pricing.get("default_target_margin").and_then(|v| v.as_f64()).unwrap_or(0.20),
                "vat_rate": pricing.get("vat_rate").and_then(|v| v.as_f64()).unwrap_or(0.1667)
            },
            "selection": {
                "blue_ocean_weights": config::selection_blue_ocean_weights()
            },
            "browser": {
                "driver": browser
                    .get("driver")
                    .and_then(|v| v.as_str())
                    .unwrap_or("electron"),
                "electron_app_path": browser
                    .get("electron_app_path")
                    .and_then(|v| v.as_str())
                    .unwrap_or(""),
                "egolite_profile_id": browser
                    .get("egolite_profile_id")
                    .and_then(|v| v.as_str())
                    .unwrap_or(""),
                "egolite_space_name": browser
                    .get("egolite_space_name")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("ai-product-tool-collect"),
                "egolite_timeout_ms": browser
                    .get("egolite_timeout_ms")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(120_000),
                "egolite_keep_pages": browser
                    .get("egolite_keep_pages")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false),
                "egolite_handoff_wait_secs": browser
                    .get("egolite_handoff_wait_secs")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(300)
            }
        })
    }

    pub fn set(p: &Value) -> Value {
        let mut c = config::load();
        if let Some(obj) = p.get("llm").and_then(|v| v.as_object()) {
            let old_key = c
                .get("llm")
                .and_then(|llm| llm.get("api_key"))
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let mut llm = c.get("llm").cloned().unwrap_or(json!({}));
            for (k, val) in obj {
                if k == "api_key"
                    && val.as_str().map(|s| s.is_empty()).unwrap_or(false)
                    && !old_key.is_empty()
                {
                    // 空 api_key 保留旧值，避免误删
                    continue;
                }
                llm[k] = val.clone();
            }
            if let Some(c_obj) = c.as_object_mut() {
                c_obj.insert("llm".to_string(), llm);
            }
        }
        if let Some(obj) = p.get("ozon").and_then(|v| v.as_object()) {
            let mut ozon = c.get("ozon").cloned().unwrap_or(json!({}));
            for (k, val) in obj {
                // 以下凭据字段为空字符串时保留旧值（避免误清空）：
                // session_cookie / client_id / api_key / a1688_cookie /
                // pdd_cookie / pdd_phone / pdd_password /
                // maozi_phone / maozi_password（毛子 ERP 登录凭据）。
                // 完整清单见 `is_sensitive_ozon_field`。
                // 注意：前端“保存本地配置”时，未改动的字段会下发空串，
                // 若此处不保留旧值，已配置的毛子 ERP 账号密码会被空串覆盖，
                // 表现为“明明配置了却读不到 / 采集提示未配置”。
                let is_sensitive = Self::is_sensitive_ozon_field(k);
                if is_sensitive
                    && val.as_str().map(|s| s.is_empty()).unwrap_or(false)
                    && !c
                        .get("ozon")
                        .and_then(|v| v.get(k))
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .is_empty()
                {
                    continue;
                }
                ozon[k] = val.clone();
            }
            if let Some(c_obj) = c.as_object_mut() {
                c_obj.insert("ozon".to_string(), ozon);
            }
        }
        // source / pricing / browser：纯配置段，无敏感字段，整体合并即可，
        // 确保前端发来的 source.top_x / pricing.withdrawal_fee_rate /
        // browser.driver / browser.electron_app_path 能被持久化（修复 bug：
        // 原先 source 段被静默丢弃，导致 source_top_x() 永远读默认 1）。
        // source / pricing / browser：纯配置段，无敏感字段，整体合并即可，
        // 确保前端发来的 source.top_x / pricing.withdrawal_fee_rate /
        // browser.driver / browser.electron_app_path 能被持久化（修复 bug：
        // 原先 source 段被静默丢弃，导致 source_top_x() 永远读默认 1）。
        //
        // 注：合并是**逐键**的，因此只提交部分字段（如旧前端只发 top_x）
        // 不会抹掉同段其它字段，两个渠道的配置天然互不影响。
        for section in ["source", "pricing", "browser", "export", "selection"] {
            let mut incoming = match p.get(section).and_then(|v| v.as_object()) {
                Some(obj) => obj.clone(),
                None => continue,
            };
            // 开关字段防御性归一：前端若以字符串形式提交（表单控件常见），
            // 直接入库会让 `source_pdd_enabled()` 读不到 bool 而静默回落 false，
            // 表现为「明明勾了却不生效」。这里统一收敛成真正的布尔值。
            if section == "source" {
                if let Some(raw) = incoming.get("pdd_enabled") {
                    if let Some(norm) = normalize_bool(raw) {
                        incoming.insert("pdd_enabled".to_string(), Value::Bool(norm));
                    }
                }
            }
            if section == "browser" {
                if let Some(raw_space) = incoming.get("egolite_space_name").and_then(|v| v.as_str())
                {
                    let trimmed = raw_space.trim();
                    let normalized = if trimmed.is_empty() {
                        "ai-product-tool-collect"
                    } else {
                        trimmed
                    };
                    incoming.insert(
                        "egolite_space_name".to_string(),
                        Value::String(normalized.to_string()),
                    );
                }
                if let Some(raw_keep) = incoming.get("egolite_keep_pages") {
                    if let Some(norm) = normalize_bool(raw_keep) {
                        incoming.insert("egolite_keep_pages".to_string(), Value::Bool(norm));
                    }
                }
            }
            if section == "selection" {
                if let Some(err) = validate_selection_weights(&incoming) {
                    return json!({ "error": format!("蓝海权重配置校验失败：{}", err) });
                }
            }
            // pricing 段校验：费率必须在 0~1，金额不能为负
            if section == "pricing" {
                let mut errors = Vec::new();
                for (k, v) in &incoming {
                    if let Some(e) = match k.as_str() {
                        "withdrawal_fee_rate"
                        | "payment_processing_fee_rate"
                        | "default_ad_fee_rate"
                        | "default_return_reserve_rate"
                        | "default_fx_buffer_rate"
                        | "default_target_margin"
                        | "vat_rate" => validate_rate(v, k),
                        "default_domestic_logistics"
                        | "default_agent_fee"
                        | "default_other_fee"
                        | "default_packaging_fee" => validate_non_negative_amount(v, k),
                        _ => None,
                    } {
                        errors.push(e);
                    }
                }
                if !errors.is_empty() {
                    return json!({ "error": format!("定价配置校验失败：{}", errors.join("；")) });
                }
            }
            let mut sect = c.get(section).cloned().unwrap_or(json!({}));
            for (k, val) in incoming {
                sect[k] = val.clone();
            }
            if let Some(c_obj) = c.as_object_mut() {
                c_obj.insert(section.to_string(), sect);
            }
        }
        config::save(&c);
        json!({ "ok": true })
    }
}

#[cfg(test)]
#[path = "tests_config_service.rs"]
mod tests_config_service;
