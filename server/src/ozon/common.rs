//! 两个上架路径共用的基建：货号/条形码生成、店铺凭证、接口基址、异步任务轮询。
//!
//! `import-by-sku`（一键上架）与 `product/import`（编辑上架）都是异步接口：
//! 提交后只拿到 `task_id`，必须轮询 `/v1/product/import/info` 才知道真实结果。
//! 轮询逻辑因此收在这里，两条路径共用同一套超时与状态判定。

use crate::config;
use serde_json::json;
use serde_json::Value;
use std::time::Duration;

// ============================================================
// 货号生成规则
// ============================================================

/// 生成符合 Ozon 规范的 offer_id（货号）。
///
/// 规则：
/// - 格式：`APT{id}`（例如 APT410、APT530）
/// - 不含 "local" / "LOCAL" 字样
/// - 使用数据库主键 id 保证唯一性
/// - 仅包含大写字母和数字，符合 Ozon offer_id 字符要求
pub(super) fn generate_offer_id(product_id: i64) -> String {
    format!("APT{}", product_id)
}

/// 生成 EAN-13 格式的虚拟条形码（用于填充 Ozon 必填属性）。
///
/// 规则：
/// - 以 `2` 开头（EAN-13 内部编码范围，不与真实商品冲突）
/// - 中间填充 product_id，右对齐补零
/// - 总长度 13 位
/// - 例如：product_id=410 → "2000000000410"
pub(super) fn generate_barcode(product_id: i64) -> String {
    let id_str = product_id.to_string();
    // 2 + 补零到12位 + 校验位(简化为0)
    let padded = format!("{:0>12}", id_str);
    format!("2{}", &padded[padded.len().saturating_sub(12)..])
        .chars()
        .take(13)
        .collect::<String>()
}

pub(super) fn client_id_key(shop: &Value) -> Option<(String, String)> {
    let client_id = shop
        .get("client_id")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let api_key = shop
        .get("api_key")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    if client_id.is_empty() || api_key.is_empty() {
        None
    } else {
        Some((client_id, api_key))
    }
}

pub(super) fn base_url() -> String {
    config::load()
        .get("ozon")
        .and_then(|v| v.get("api_base"))
        .and_then(|v| v.as_str())
        .unwrap_or("https://api-seller.ozon.ru")
        .to_string()
}

/// 从店铺配置中读取货币代码，默认为 RUB
pub(super) fn currency_code(shop: &Value) -> String {
    shop.get("currency_code")
        .and_then(|v| v.as_str())
        .unwrap_or("RUB")
        .to_string()
}

// ============================================================
// 异步任务状态查询：POST /v1/product/import/info
// import-by-sku 和 product/import 都是异步接口，返回 task_id 后需要
// 轮询此接口确认任务实际执行结果（成功/失败/处理中）。
// 文档：https://docs.ozon.ru/api/seller/zh/#operation/ProductAPI_GetImportProductsInfo
// ============================================================

/// 查询商品导入任务的执行状态。
///
/// 请求体：{ "task_id": 176594213 }
/// 响应：{ "result": { "items": [{ "offer_id": "...", "product_id": N, "status": "imported", "errors": [] }], "total": 1 } }
///
/// status 可能的值：
/// - "imported"    → 成功导入
/// - "pending"     → 处理中
/// - "failed"      → 失败（errors 数组包含原因）
/// - "price_sent"  → 价格已发送（中间状态）
pub(super) async fn check_import_task(task_id: i64, client_id: &str, api_key: &str) -> Value {
    let client = crate::egress::direct_client();
    let payload = json!({ "task_id": task_id });

    log::info!("[Ozon任务查询] task_id={} 查询导入状态", task_id);

    match client
        .post(format!("{}/v1/product/import/info", base_url()))
        .json(&payload)
        .header("Client-Id", client_id)
        .header("Api-Key", api_key)
        .send()
        .await
    {
        Ok(r) => {
            let status = r.status();
            let body: Value = r.json().await.unwrap_or(json!({}));
            log::info!(
                "[Ozon任务查询] task_id={} 响应 status={} body={}",
                task_id,
                status.as_u16(),
                serde_json::to_string(&body).unwrap_or_default()
            );

            if status.is_success() {
                body
            } else {
                json!({ "error": true, "status": status.as_u16(), "body": body })
            }
        }
        Err(e) => {
            log::error!("[Ozon任务查询] task_id={} 网络请求失败: {}", task_id, e);
            json!({ "error": true, "message": e.to_string() })
        }
    }
}

/// 轮询导入任务直到完成或超时。
///
/// 策略：最多轮询 10 次，每次间隔 3 秒（总计 30 秒超时）。
/// 返回任务最终状态：
/// - { "success": true, "product_id": N }  → 导入成功
/// - { "success": false, "error": "..." }  → 导入失败或超时
pub(super) async fn poll_import_task(task_id: i64, client_id: &str, api_key: &str) -> Value {
    let max_attempts = 10;
    let interval = Duration::from_secs(3);

    for attempt in 1..=max_attempts {
        log::info!(
            "[Ozon任务轮询] task_id={} 第{}/{}次查询",
            task_id,
            attempt,
            max_attempts
        );

        let resp = check_import_task(task_id, client_id, api_key).await;

        // 解析响应中的 items 数组
        let items = resp
            .get("result")
            .and_then(|r| r.get("items"))
            .and_then(|v| v.as_array());

        if let Some(arr) = items {
            for item in arr {
                let status = item.get("status").and_then(|v| v.as_str()).unwrap_or("");
                let errors = item.get("errors").and_then(|v| v.as_array());
                let product_id = item.get("product_id").and_then(|v| v.as_i64()).unwrap_or(0);
                let offer_id = item.get("offer_id").and_then(|v| v.as_str()).unwrap_or("");

                match status {
                    "imported" | "price_sent" => {
                        log::info!(
                            "[Ozon任务轮询] task_id={} 成功, product_id={}, offer_id={}",
                            task_id,
                            product_id,
                            offer_id
                        );
                        return json!({
                            "success": true,
                            "product_id": product_id,
                            "offer_id": offer_id,
                            "status": status
                        });
                    }
                    "failed" => {
                        let err_msgs = errors
                            .map(|e| {
                                e.iter()
                                    .map(|v| v.to_string())
                                    .collect::<Vec<_>>()
                                    .join("; ")
                            })
                            .unwrap_or_else(|| "未知错误".to_string());
                        log::warn!("[Ozon任务轮询] task_id={} 失败: {}", task_id, err_msgs);
                        return json!({
                            "success": false,
                            "error": format!("Ozon 导入任务失败：{}", err_msgs),
                            "product_id": product_id
                        });
                    }
                    "pending" | "processing" | "" => {
                        // 仍在处理中，继续等待
                        log::info!(
                            "[Ozon任务轮询] task_id={} 状态={}, 继续等待...",
                            task_id,
                            if status.is_empty() { "unknown" } else { status }
                        );
                    }
                    other => {
                        log::info!(
                            "[Ozon任务轮询] task_id={} 未知状态={}, 继续等待...",
                            task_id,
                            other
                        );
                    }
                }
            }
        } else if resp.get("error").and_then(|v| v.as_bool()) == Some(true) {
            // 查询接口本身出错，不中断轮询，继续尝试
            log::warn!("[Ozon任务轮询] task_id={} 查询接口出错，继续重试", task_id);
        }

        // 非最后一次，等待后继续
        if attempt < max_attempts {
            tokio::time::sleep(interval).await;
        }
    }

    // 超时：轮询结束仍未得到终态
    log::warn!(
        "[Ozon任务轮询] task_id={} 轮询{}次后超时，任务可能仍在处理中",
        task_id,
        max_attempts
    );
    json!({
        "success": false,
        "error": format!("Ozon 导入任务超时（已轮询{}次，共{}秒）。任务 ID: {}，请稍后在 Ozon 后台手动查看状态。", max_attempts, max_attempts * 3, task_id),
        "task_id": task_id,
        "timed_out": true
    })
}
