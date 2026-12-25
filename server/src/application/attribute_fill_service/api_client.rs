//! Ozon Seller API 的 HTTP 调用：类目属性 schema 与字典值拉取。
//!
//! 两个方法均为 `impl AttributeFillService` 的异步方法，仅依赖店铺凭证与 Ozon 公开契约，
//! 不触及 `self.ai`（LLM 端口）。默认不走系统代理，避免被 Ozon 反爬按代理出口 IP 拦截。

use std::collections::HashMap;
use std::time::Duration;

use serde_json::{json, Value};

use crate::config;

use super::AttributeFillService;

/// Ozon Seller API base url（与 `crate::ozon` 同源，内联最小实现以避免改动无关模块）。
pub(crate) fn ozon_base_url() -> String {
    crate::config::load()
        .get("ozon")
        .and_then(|v| v.get("api_base"))
        .and_then(|v| v.as_str())
        .unwrap_or("https://api-seller.ozon.ru")
        .to_string()
}

impl AttributeFillService {
    /// 从 Ozon 类目属性 schema 响应中稳健提取 `attributes` 数组。
    ///
    /// 兼容三种返回形态（不同 Ozon API 版本/路径差异）：
    /// - `{ "result": { "attributes": [...] } }`
    /// - `{ "result": [ { "attributes": [...] }, ... ] }`（按类目分组）
    /// - `{ "result": [ {...attribute...}, ... ] }`（属性数组直接展开）
    pub(crate) fn extract_attributes_from_schema_response(resp: &Value) -> Vec<Value> {
        let result = match resp.get("result") {
            Some(v) => v,
            None => return Vec::new(),
        };
        // 形态1：{ result: { attributes: [...] } }
        if let Some(arr) = result.get("attributes").and_then(|v| v.as_array()) {
            return arr.clone();
        }
        // 形态2 / 形态3：result 为数组
        if let Some(arr) = result.as_array() {
            let mut out: Vec<Value> = Vec::new();
            for item in arr {
                if let Some(sub) = item.get("attributes").and_then(|v| v.as_array()) {
                    // 按类目分组：收集每组的 attributes
                    out.extend(sub.iter().cloned());
                } else if item.get("id").is_some() {
                    // 数组元素本身就是属性对象
                    out.push(item.clone());
                }
            }
            return out;
        }
        Vec::new()
    }

    pub(crate) async fn fetch_attribute_schema(
        &self,
        cat_id: i64,
        type_id: i64,
        shop: &Value,
    ) -> Value {
        let client_id = shop.get("client_id").and_then(|v| v.as_str()).unwrap_or("");
        let api_key = shop.get("api_key").and_then(|v| v.as_str()).unwrap_or("");
        if client_id.is_empty() || api_key.is_empty() {
            return json!({ "ok": false, "error": "店铺未配置 Client-Id / Api-Key" });
        }

        // ★ 根因修复：Ozon 正式契约是 `POST /v1/description-category/attribute`，
        //   body 携带 description_category_id / type_id / language。
        //   旧实现用 GET + 路径参数（/v1/description-category/{cat_id}/attribute），
        //   Ozon 必然返回 404/405，导致 schema 永远拉取失败，进而整条链路被强制
        //   降级到「无 schema 模式」——前端再把这些属性转成 -1/-2 负数 id 占位。
        //   改为 POST + JSON body 后，正常模式即可返回真实 Ozon 属性 ID。
        let url = format!("{}/v1/description-category/attribute", ozon_base_url());
        let body = json!({
            "description_category_id": cat_id,
            "type_id": if type_id > 0 { type_id } else { 0 },
            "language": "DEFAULT"
        });

        // ★ 2026-11-11：无条件先锁死直连，再按「默认关闭的回滚开关」决定是否覆盖。
        // 旧实现有两个破口：Some(p) 但 Proxy::all 解析失败时被 if let 静默吞掉、
        // build() 失败时回退 Client::new() —— 两者都会退化成「读 HTTP_PROXY 环境变量」
        // 的隐式代理链路。现在这两条路径都保证直连。
        let mut client_builder = crate::egress::direct_builder().timeout(Duration::from_secs(20));
        if let Some(p) = config::proxy_url() {
            match reqwest::Proxy::all(&p) {
                Ok(proxy) => client_builder = client_builder.proxy(proxy),
                Err(e) => log::warn!("[egress] 忽略非法代理地址 {}: {}", p, e),
            }
        }
        let client = client_builder
            .build()
            .unwrap_or_else(|_| crate::egress::direct_client());
        // ★ 429 退避重试：Ozon 对 /v1/description-category/attribute 限流很紧，
        //   一次 429 就会让整条链路降级成「无 Ozon 属性 ID 的 AI 臆测属性」，
        //   提交时被 Ozon 全量拒绝。这里对 429 / 5xx 做指数退避重试。
        let max_attempts = 4usize;
        let mut last = json!({ "ok": false, "error": "未发起请求" });
        for attempt in 1..=max_attempts {
            match client
                .post(&url)
                .header("Client-Id", client_id)
                .header("Api-Key", api_key)
                .header("Content-Type", "application/json")
                .json(&body)
                .send()
                .await
            {
                Ok(r) => {
                    let status = r.status();
                    let resp: Value = r.json().await.unwrap_or(Value::Null);
                    if status.is_success() {
                        // Ozon 返回结构有多形态，统一收敛后筛选必填/重要属性。
                        let attrs = Self::extract_attributes_from_schema_response(&resp);

                        let mut selected = Vec::new();
                        for a in attrs {
                            let is_required = a
                                .get("is_required")
                                .and_then(|v| v.as_bool())
                                .unwrap_or(false);
                            let is_important = a
                                .get("is_important")
                                .and_then(|v| v.as_bool())
                                .unwrap_or(false);
                            if is_required || is_important {
                                selected.push(a);
                            }
                        }
                        return json!({ "ok": true, "attributes": selected });
                    }
                    last = json!({
                        "ok": false,
                        "error": format!("HTTP {}", status.as_u16()),
                        "ozon_response": resp
                    });
                    let retryable = status.as_u16() == 429 || status.is_server_error();
                    if !retryable || attempt == max_attempts {
                        return last;
                    }
                    log::warn!(
                        "[attribute_fill] 属性 schema 请求 {}（cat_id={}），{}/{} 退避重试",
                        status.as_u16(),
                        cat_id,
                        attempt,
                        max_attempts
                    );
                }
                Err(e) => {
                    last = json!({ "ok": false, "error": e.to_string() });
                    if attempt == max_attempts {
                        return last;
                    }
                    log::warn!(
                        "[attribute_fill] 属性 schema 请求失败（cat_id={}）{}/{} 退避重试 | {}",
                        cat_id,
                        attempt,
                        max_attempts,
                        e
                    );
                }
            }
            tokio::time::sleep(Duration::from_millis(1200 * attempt as u64)).await;
        }
        last
    }

    pub(crate) async fn fetch_dictionaries(
        &self,
        cat_id: i64,
        type_id: i64,
        schema: &[Value],
        shop: &Value,
    ) -> HashMap<i64, Vec<(i64, String)>> {
        let mut result: HashMap<i64, Vec<(i64, String)>> = HashMap::new();

        let client_id = shop.get("client_id").and_then(|v| v.as_str()).unwrap_or("");
        let api_key = shop.get("api_key").and_then(|v| v.as_str()).unwrap_or("");
        if client_id.is_empty() || api_key.is_empty() {
            return result;
        }

        // ★ 根因修复：Ozon 字典值接口是 `POST /v1/description-category/attribute/values`，
        //   body 携带 attribute_id / description_category_id / type_id / language。
        //   旧实现用 GET + 路径参数（.../{cat_id}/attribute/{attr_id}/dictionary），
        //   同样会 404/405，导致字典值永远拉不到——虽不致命（validate_output 会按
        //   文本兜底），但无法回填正确的 dictionary_value_id。
        let url = format!(
            "{}/v1/description-category/attribute/values",
            ozon_base_url()
        );
        // ★ 2026-11-11：无条件先锁死直连，再按「默认关闭的回滚开关」决定是否覆盖。
        // 旧实现有两个破口：Some(p) 但 Proxy::all 解析失败时被 if let 静默吞掉、
        // build() 失败时回退 Client::new() —— 两者都会退化成「读 HTTP_PROXY 环境变量」
        // 的隐式代理链路。现在这两条路径都保证直连。
        let mut client_builder = crate::egress::direct_builder().timeout(Duration::from_secs(20));
        if let Some(p) = config::proxy_url() {
            match reqwest::Proxy::all(&p) {
                Ok(proxy) => client_builder = client_builder.proxy(proxy),
                Err(e) => log::warn!("[egress] 忽略非法代理地址 {}: {}", p, e),
            }
        }
        let client = client_builder
            .build()
            .unwrap_or_else(|_| crate::egress::direct_client());
        for attr in schema {
            let attr_id = attr.get("id").and_then(|v| v.as_i64()).unwrap_or(0);
            let dict_id = attr
                .get("dictionary_id")
                .and_then(|v| v.as_i64())
                .unwrap_or(0);
            if dict_id == 0 || attr_id == 0 {
                continue;
            }

            let req_body = json!({
                "attribute_id": attr_id,
                "description_category_id": cat_id,
                "type_id": if type_id > 0 { type_id } else { 0 },
                "language": "zh-CN"
            });

            if let Ok(r) = client
                .post(&url)
                .header("Client-Id", client_id)
                .header("Api-Key", api_key)
                .header("Content-Type", "application/json")
                .json(&req_body)
                .send()
                .await
            {
                if let Ok(body) = r.json::<Value>().await {
                    // 兼容 { "result": { "items": [...] } } 与 { "result": [...] }
                    let items = body
                        .get("result")
                        .and_then(|r| r.get("items"))
                        .and_then(|v| v.as_array())
                        .or_else(|| body.get("result").and_then(|r| r.as_array()))
                        .cloned()
                        .unwrap_or_default();

                    let mut pairs: Vec<(i64, String)> = Vec::new();
                    for it in items {
                        let id = it.get("id").and_then(|v| v.as_i64()).unwrap_or(0);
                        let value = it
                            .get("value")
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .to_string();
                        if id > 0 {
                            pairs.push((id, value));
                        }
                    }
                    if !pairs.is_empty() {
                        result.insert(attr_id, pairs);
                    }
                }
            }
        }
        result
    }
}
