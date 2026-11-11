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
                "withdrawal_fee_rate": c.get("pricing")
                    .and_then(|p| p.get("withdrawal_fee_rate"))
                    .and_then(|v| v.as_f64())
                    .unwrap_or(0.0)
            },
            "browser": {
                "driver": c.get("browser")
                    .and_then(|b| b.get("driver"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("electron"),
                "electron_app_path": c.get("browser")
                    .and_then(|b| b.get("electron_app_path"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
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
        for section in ["source", "pricing", "browser"] {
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
