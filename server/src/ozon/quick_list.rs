//! 一键上架：`POST /v1/product/import-by-sku`。
//!
//! 按 SKU 复制已有 Ozon 商品卡片，只改价格/名称/货号。前置条件是商品必须有有效
//! Ozon SKU（`sku > 0`）。导入成功后再补条形码属性（`attribute_id=4179`）提升内容评分。
//!
//! 文档：<https://docs.ozon.ru/api/seller/zh/#operation/ProductAPI_ImportProductsBySku>

use serde_json::json;
use serde_json::Value;

use super::common::{
    base_url, client_id_key, currency_code, generate_barcode, generate_offer_id, poll_import_task,
};

// ============================================================
// 一键上架：POST /v1/product/import-by-sku
// 通过 SKU 复制已有 Ozon 商品卡片，设置价格/名称/货号即可。
// ============================================================

/// 校验一键上架的必填字段。
fn validate_quick_list(product: &Value) -> Vec<String> {
    let mut missing = Vec::new();

    let sku = product.get("sku").and_then(|v| v.as_i64()).unwrap_or(0);
    if sku <= 0 {
        missing.push("sku（Ozon 商品 SKU）".to_string());
    }

    // 售价已注入 price_rub（卢布）时直接校验；未注入时按 my_price（人民币）换算。
    let price_rub = product
        .get("price_rub")
        .and_then(|v| v.as_f64())
        .filter(|v| *v > 0.0)
        .unwrap_or_else(|| {
            let my_price = product
                .get("my_price")
                .and_then(|v| v.as_f64())
                .unwrap_or(0.0);
            crate::exchange::cny_to_rub(my_price)
        });
    if price_rub <= 0.0 {
        missing.push("price（卢布售价）".to_string());
    }

    missing
}

/// 一键上架：通过 Ozon SKU 复制商品卡片并设置价格。
///
/// 请求体格式（/v1/product/import-by-sku）：
/// ```json
/// {
///   "items": [{
///     "sku": 298789742,
///     "name": "商品名称",
///     "offer_id": "LOCAL-123",
///     "currency_code": "RUB",
///     "old_price": "2590",
///     "price": "2300",
///     "vat": "0.2"
///   }]
/// }
/// ```
///
/// 响应格式：
/// ```json
/// { "result": { "task_id": 176594213, "unmatched_sku_list": [] } }
/// ```
pub async fn ozon_quick_list(product: &Value, shop: &Value) -> Value {
    // 1. 检查店铺凭证
    let Some((client_id, api_key)) = client_id_key(shop) else {
        return json!({
            "success": false,
            "error": "店铺未配置 Client-Id / Api-Key，无法进行一键上架。请先在「店铺配置」填入 Ozon 后台生成的密钥。"
        });
    };

    // 2. 校验必填字段
    let missing = validate_quick_list(product);
    if !missing.is_empty() {
        return json!({
            "success": false,
            "error": format!("商品数据不完整，缺少以下必填字段：{}。一键上架需要商品具有有效的 Ozon SKU，请先确认采集数据中包含 SKU 信息。", missing.join("、"))
        });
    }

    // 3. 提取字段并换算售价（卢布优先，缺失时按人民币实时换算）
    let sku = product.get("sku").and_then(|v| v.as_i64()).unwrap_or(0);
    let title = product.get("title").and_then(|v| v.as_str()).unwrap_or("");
    let price_rub = product
        .get("price_rub")
        .and_then(|v| v.as_f64())
        .filter(|v| *v > 0.0)
        .unwrap_or_else(|| {
            let my_price = product
                .get("my_price")
                .and_then(|v| v.as_f64())
                .unwrap_or(0.0);
            crate::exchange::cny_to_rub(my_price)
        });
    let old_price = product
        .get("old_price")
        .and_then(|v| v.as_f64())
        .unwrap_or(0.0);
    let id = product.get("id").and_then(|v| v.as_i64()).unwrap_or(0);

    // 4. 构建请求体（price/old_price 必须为字符串）
    let price_str = format!("{:.2}", price_rub);
    let old_price_str = if old_price > 0.0 {
        format!("{:.2}", old_price)
    } else {
        price_str.clone()
    };
    let curr = currency_code(shop);
    let offer_id = generate_offer_id(id);
    let payload =
        build_quick_list_payload(sku, title, &price_str, &old_price_str, &offer_id, &curr);

    log::info!(
        "[Ozon一键上架] SKU={} offer_id={} currency={} 请求 payload: {}",
        sku,
        offer_id,
        curr,
        serde_json::to_string(&payload).unwrap_or_default()
    );

    // 5. 发送请求并委托响应处理（含任务轮询与条形码补写）
    let client = crate::egress::direct_client();
    match client
        .post(format!("{}/v1/product/import-by-sku", base_url()))
        .json(&payload)
        .header("Client-Id", &client_id)
        .header("Api-Key", &api_key)
        .send()
        .await
    {
        Ok(r) => {
            let status = r.status();
            let body: Value = r.json().await.unwrap_or(json!({}));
            log::info!(
                "[Ozon一键上架] 响应 status={} body={}",
                status.as_u16(),
                serde_json::to_string(&body).unwrap_or_default()
            );
            handle_import_response(sku, id, body, status, &client_id, &api_key).await
        }
        Err(e) => {
            log::error!("[Ozon一键上架] 网络请求失败: {}", e);
            json!({
                "success": false,
                "error": format!("无法连接 Ozon API 服务器：{}。请检查网络连接和 API Base URL 配置。", e)
            })
        }
    }
}

/// 构建 Ozon /v1/product/import-by-sku 的请求体（纯函数）。
fn build_quick_list_payload(
    sku: i64,
    title: &str,
    price_str: &str,
    old_price_str: &str,
    offer_id: &str,
    curr: &str,
) -> Value {
    json!({
        "items": [{
            "sku": sku,
            "name": title,
            "offer_id": offer_id,
            "currency_code": curr,
            "price": price_str,
            "old_price": old_price_str,
            "vat": "0.2"
        }]
    })
}

/// 处理 Ozon 导入响应：解析任务、轮询状态、补写条形码、映射错误码。
/// 网络调用（轮询/条形码）在此发生，调用方已拿到 HTTP 响应体。
async fn handle_import_response(
    sku: i64,
    id: i64,
    body: Value,
    status: reqwest::StatusCode,
    client_id: &str,
    api_key: &str,
) -> Value {
    if status.is_success() {
        // 解析响应: { "result": { "task_id": N, "unmatched_sku_list": [...] } }
        let result = body.get("result");
        let task_id = result
            .and_then(|r| r.get("task_id"))
            .and_then(|v| v.as_i64())
            .unwrap_or(0);
        let unmatched = result
            .and_then(|r| r.get("unmatched_sku_list"))
            .and_then(|v| v.as_array())
            .map(|a| a.len())
            .unwrap_or(0);

        if unmatched > 0 {
            json!({
                "success": false,
                "task_id": task_id,
                "error": format!("SKU {} 在 Ozon 系统中未找到匹配的商品卡片，无法复制。请确认 SKU 是否正确。", sku)
            })
        } else if task_id > 0 {
            // 6. 轮询任务状态，确认商品是否真正导入成功
            log::info!(
                "[Ozon一键上架] SKU={} task_id={} 开始轮询任务状态",
                sku,
                task_id
            );
            let poll_result = poll_import_task(task_id, client_id, api_key).await;

            if poll_result["success"].as_bool() == Some(true) {
                let ozon_product_id = poll_result["product_id"].as_i64().unwrap_or(0);
                let mut message = format!(
                    "商品已成功导入 Ozon。Ozon 商品 ID: {}，导入任务 ID: {}。",
                    ozon_product_id, task_id
                );

                // 上架成功后自动补充条形码属性（attribute_id=4179），提高内容评分
                if ozon_product_id > 0 {
                    log::info!(
                        "[Ozon一键上架] SKU={} ozon_product_id={} 开始补充条形码属性",
                        sku,
                        ozon_product_id
                    );
                    let barcode_result =
                        update_barcode_attribute(ozon_product_id, id, client_id, api_key).await;

                    if barcode_result["success"].as_bool() == Some(true) {
                        let barcode = barcode_result["barcode"].as_str().unwrap_or("");
                        message = format!(
                            "{} 条形码已补充（{}），内容评分将自动提升。",
                            message, barcode
                        );
                    } else {
                        let bc_err = barcode_result["error"].as_str().unwrap_or("未知错误");
                        log::warn!("[Ozon一键上架] SKU={} 条形码补充失败: {}", sku, bc_err);
                        message = format!("{} 注意：条形码补充失败（{}），建议在 Ozon 后台手动填写条形码以提高内容评分。", message, bc_err);
                    }
                }

                json!({
                    "success": true,
                    "task_id": task_id,
                    "product_id": ozon_product_id,
                    "message": message
                })
            } else {
                let timed_out = poll_result["timed_out"].as_bool().unwrap_or(false);
                let err = poll_result["error"].as_str().unwrap_or("未知错误");
                if timed_out {
                    // 超时不代表失败，任务可能仍在 Ozon 后台处理
                    json!({
                        "success": true,
                        "task_id": task_id,
                        "timed_out": true,
                        "warning": err.to_string(),
                        "message": format!("商品已提交到 Ozon（任务 ID: {}），但确认超时。请稍后在 Ozon 后台查看商品状态。", task_id)
                    })
                } else {
                    json!({
                        "success": false,
                        "task_id": task_id,
                        "error": err
                    })
                }
            }
        } else {
            // task_id 为 0 但 unmatched 也为 0，异常情况
            json!({
                "success": false,
                "error": "Ozon 返回了成功响应但未提供 task_id，请稍后重试。"
            })
        }
    } else {
        // HTTP 非 2xx，提取错误信息
        let code = body.get("code").and_then(|v| v.as_i64()).unwrap_or(0);
        let message = body
            .get("message")
            .and_then(|v| v.as_str())
            .unwrap_or("未知错误");
        let details = body
            .get("details")
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .map(|v| v.to_string())
                    .collect::<Vec<_>>()
                    .join("; ")
            })
            .unwrap_or_default();

        let friendly_msg = match code {
            3 => format!("请求参数校验失败：{}。请检查商品数据是否完整。", message),
            4 => "认证失败：Client-Id 或 Api-Key 无效。请检查店铺配置。".to_string(),
            5 => "权限不足：该 API 密钥没有上架商品的权限。".to_string(),
            6 => format!("商品未找到：SKU {} 在 Ozon 系统中不存在。", sku),
            9 => "禁止复制：该商品卡片的卖家已禁止通过 SKU 复制。".to_string(),
            _ => format!(
                "Ozon API 返回错误 (HTTP {}): {} {}",
                status.as_u16(),
                message,
                if details.is_empty() {
                    String::new()
                } else {
                    format!("详情: {}", details)
                }
            ),
        };

        json!({
            "success": false,
            "status": status.as_u16(),
            "code": code,
            "error": friendly_msg,
            "ozon_response": body
        })
    }
}

// ============================================================
// 条形码属性补充：POST /v2/product/attributes/update
// import-by-sku 复制的商品卡片可能缺少条形码属性（attribute_id=4179），
// 导致 Ozon 内容评分低。上架成功后自动补充条形码，提高内容评分。
// 文档：https://docs.ozon.ru/api/seller/zh/#operation/ProductAPI_UpdateProductAttributes
// ============================================================

/// 为已导入的 Ozon 商品补充条形码属性。
///
/// 在 import-by-sku 成功导入后调用，设置 attribute_id=4179（条形码）。
/// 条形码使用 EAN-13 格式生成，以 `2` 开头表示内部编码，不与真实商品冲突。
///
/// 请求体：
/// ```json
/// {
///   "items": [{
///     "product_id": 123456789,
///     "attributes": [{
///       "complex_id": 0,
///       "id": 4179,
///       "values": [{ "value": "2000000000410" }]
///     }]
///   }]
/// }
/// ```
async fn update_barcode_attribute(
    ozon_product_id: i64,
    local_product_id: i64,
    client_id: &str,
    api_key: &str,
) -> Value {
    let barcode = generate_barcode(local_product_id);
    let payload = json!({
        "items": [{
            "product_id": ozon_product_id,
            "attributes": [{
                "complex_id": 0,
                "id": 4179,
                "values": [{ "value": barcode }]
            }]
        }]
    });

    log::info!(
        "[Ozon条形码补充] ozon_product_id={} barcode={} 请求 payload: {}",
        ozon_product_id,
        barcode,
        serde_json::to_string(&payload).unwrap_or_default()
    );

    let client = crate::egress::direct_client();
    match client
        .post(format!("{}/v2/product/attributes/update", base_url()))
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
                "[Ozon条形码补充] ozon_product_id={} 响应 status={} body={}",
                ozon_product_id,
                status.as_u16(),
                serde_json::to_string(&body).unwrap_or_default()
            );

            if status.is_success() {
                let result = body.get("result");
                let updated = result
                    .and_then(|r| r.get("updated"))
                    .and_then(|v| v.as_array())
                    .map(|a| !a.is_empty())
                    .unwrap_or(false);
                json!({
                    "success": updated,
                    "barcode": barcode,
                    "ozon_response": body
                })
            } else {
                let code = body.get("code").and_then(|v| v.as_i64()).unwrap_or(0);
                let message = body
                    .get("message")
                    .and_then(|v| v.as_str())
                    .unwrap_or("未知错误");
                log::warn!(
                    "[Ozon条形码补充] ozon_product_id={} 失败 code={} message={}",
                    ozon_product_id,
                    code,
                    message
                );
                json!({
                    "success": false,
                    "error": format!("条形码补充失败 (HTTP {}): {}", status.as_u16(), message),
                    "ozon_response": body
                })
            }
        }
        Err(e) => {
            log::error!(
                "[Ozon条形码补充] ozon_product_id={} 网络请求失败: {}",
                ozon_product_id,
                e
            );
            json!({
                "success": false,
                "error": format!("条形码补充网络错误：{}", e)
            })
        }
    }
}

#[cfg(test)]
#[path = "tests_quick_list.rs"]
mod tests_quick_list;
