//! `ozon_edit_list` 的响应处理：解析任务、聚合商品级错误、轮询状态、映射错误码。
//!
//! 从 `edit_list` 主模块拆出，与 payload 构建解耦；由 `ozon_edit_list` 在收到 HTTP
//! 响应后委托调用，路径与语义不变。

use serde_json::{json, Value};

use crate::ozon::common::poll_import_task;

/// 处理 Ozon /v3/product/import 编辑响应：解析任务、聚合商品级错误、轮询状态、映射错误码。
pub(crate) async fn handle_edit_response(
    body: Value,
    status: reqwest::StatusCode,
    client_id: &str,
    api_key: &str,
) -> Value {
    if status.is_success() {
        // Ozon 返回结构: { "result": { "task_id": N, "items": [{ "product_id": N, "errors": [...] }] } }
        let result = body.get("result");
        let task_id = result
            .and_then(|r| r.get("task_id"))
            .and_then(|v| v.as_i64())
            .unwrap_or(0);
        let items = result
            .and_then(|r| r.get("items"))
            .and_then(|v| v.as_array());

        // 检查是否有 item 级别的错误
        let mut all_errors = Vec::new();
        if let Some(arr) = items {
            for item_resp in arr {
                if let Some(errors) = item_resp.get("errors").and_then(|v| v.as_array()) {
                    for err in errors {
                        all_errors.push(err.to_string());
                    }
                }
            }
        }

        if all_errors.is_empty() && task_id > 0 {
            // 轮询任务状态，确认商品是否真正导入成功
            log::info!("[Ozon编辑上架] task_id={} 开始轮询任务状态", task_id);
            let poll_result = poll_import_task(task_id, client_id, api_key).await;

            if poll_result["success"].as_bool() == Some(true) {
                let product_id = poll_result["product_id"].as_i64().unwrap_or(0);
                json!({
                    "success": true,
                    "task_id": task_id,
                    "product_id": product_id,
                    "message": format!("商品已成功导入 Ozon。Ozon 商品 ID: {}，导入任务 ID: {}。", product_id, task_id)
                })
            } else {
                let timed_out = poll_result["timed_out"].as_bool().unwrap_or(false);
                let err = poll_result["error"].as_str().unwrap_or("未知错误");
                if timed_out {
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
        } else if !all_errors.is_empty() {
            json!({
                "success": false,
                "task_id": task_id,
                "error": format!("Ozon 返回商品级错误：{}", all_errors.join("; "))
            })
        } else {
            json!({
                "success": false,
                "error": "Ozon 返回了成功响应但未提供 task_id，请稍后重试。"
            })
        }
    } else {
        // HTTP 非 2xx 响应，提取 Ozon 错误信息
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
            6 => "商品未找到：offer_id 对应的商品不存在。".to_string(),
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
