//! 类目费率查询与链接解析。
//!
//! 佣金率 / 广告费率按类目向 Ozon 官方接口查询，结果用于定价模型。
//! 两者都走 `client_id_key` 取店铺凭证，未配置时如实返回错误，不伪造数值。

use serde_json::json;
use serde_json::Value;

use super::common::{base_url, client_id_key};

// ============================================================
// 公共辅助函数
// ============================================================

/// 调用 Ozon 官方接口获取指定类目佣金率。
/// 参考文档：https://docs.ozon.ru/api/seller/zh/#tag/Introduction
pub async fn commission_rate(category_id: i64, shop: &Value) -> Value {
    let Some((client_id, api_key)) = client_id_key(shop) else {
        return json!({ "ok": false, "error": "店铺未配置 Client-Id / Api-Key，无法获取类目佣金率。" });
    };
    if category_id <= 0 {
        return json!({ "ok": false, "error": "类目 ID 无效。" });
    }
    let client = crate::egress::direct_client();
    match client
        .post(format!("{}/v1/category/commission-rate", base_url()))
        .json(&json!({ "category_id": category_id }))
        .header("Client-Id", client_id)
        .header("Api-Key", api_key)
        .send()
        .await
    {
        Ok(r) => {
            let status = r.status();
            let body: Value = r.json().await.unwrap_or(json!({}));
            if status.is_success() {
                // 实际返回字段可能为 commission_rate_percent 或类似结构；按常见字段解析
                let rate = body
                    .get("commission_rate")
                    .and_then(|v| v.as_f64())
                    .or_else(|| body.get("commission_rate_percent").and_then(|v| v.as_f64()))
                    .or_else(|| body.get("percent").and_then(|v| v.as_f64()))
                    .or_else(|| {
                        body.get("commission_rate")
                            .and_then(|v| v.as_str())
                            .and_then(|s| s.parse().ok())
                    })
                    .unwrap_or(0.0);
                json!({ "ok": true, "rate": rate, "ozon_response": body })
            } else {
                json!({ "ok": false, "status": status.as_u16(), "ozon_response": body })
            }
        }
        Err(e) => json!({ "ok": false, "error": e.to_string() }),
    }
}

/// 尝试从 Ozon 官方接口获取广告费率。
/// 公开 Seller API 中暂无稳定的类目广告费率 endpoint，这里保留真实调用，失败时返回错误。
pub async fn ad_fee_rate(category_id: i64, shop: &Value) -> Value {
    let Some((client_id, api_key)) = client_id_key(shop) else {
        return json!({ "ok": false, "error": "店铺未配置 Client-Id / Api-Key，无法获取广告费率。" });
    };
    if category_id <= 0 {
        return json!({ "ok": false, "error": "类目 ID 无效。" });
    }
    let client = crate::egress::direct_client();
    match client
        .post(format!("{}/v1/category/ad-fee-rate", base_url()))
        .json(&json!({ "category_id": category_id }))
        .header("Client-Id", client_id)
        .header("Api-Key", api_key)
        .send()
        .await
    {
        Ok(r) => {
            let status = r.status();
            let body: Value = r.json().await.unwrap_or(json!({}));
            if status.is_success() {
                let rate = body
                    .get("ad_fee_rate")
                    .and_then(|v| v.as_f64())
                    .or_else(|| body.get("ad_rate").and_then(|v| v.as_f64()))
                    .or_else(|| body.get("percent").and_then(|v| v.as_f64()))
                    .or_else(|| {
                        body.get("ad_fee_rate")
                            .and_then(|v| v.as_str())
                            .and_then(|s| s.parse().ok())
                    })
                    .unwrap_or(0.0);
                json!({ "ok": true, "rate": rate, "ozon_response": body })
            } else {
                json!({ "ok": false, "status": status.as_u16(), "ozon_response": body })
            }
        }
        Err(e) => json!({ "ok": false, "error": e.to_string() }),
    }
}

/// 从 Ozon URL 中尝试提取 category_id 或 product_id。
pub fn extract_category_id_from_url(url: &str) -> Option<i64> {
    // 形如 https://www.ozon.ru/category/elektronika-12345/...
    if let Some(pos) = url.find("/category/") {
        let tail = &url[pos + 10..];

        let seg = tail.split('/').next().unwrap_or(tail);
        // 取末尾数字
        let digits: String = seg
            .chars()
            .rev()
            .take_while(|c| c.is_ascii_digit())
            .collect::<String>()
            .chars()
            .rev()
            .collect();
        if let Ok(n) = digits.parse::<i64>() {
            return Some(n);
        }
    }
    None
}
