//! 编辑上架：`POST /v3/product/import`（未来功能，暂未接入前端）。
//!
//! 从零创建或完整编辑商品卡片，需要完整的类目/属性/图片/尺寸数据 —— 与一键上架的
//! 「复制已有卡片」是两条不同路径，因此 payload 构建与响应处理完全独立。
//!
//! 文档：<https://docs.ozon.ru/api/seller/zh/#operation/ProductAPI_GetImportProductsInfo>
//!
//! 实现拆分：payload 构建（`build_import_item` / `validate_edit_item`）+ 入口编排
//! `ozon_edit_list` 留在本门面层；HTTP 响应处理见 `response` 子模块。

use serde_json::{json, Value};

use crate::exchange;
use super::common::{
    base_url, client_id_key, currency_code, generate_barcode, generate_offer_id,
};

mod response;

/// 构建符合 Ozon /v3/product/import 规范的单个商品 payload。
/// 从 collected_products 表字段映射到 Ozon API 所需字段。
fn build_import_item(product: &Value, shop: &Value) -> Value {
    let id = product.get("id").and_then(|v| v.as_i64()).unwrap_or(0);
    let title = product.get("title").and_then(|v| v.as_str()).unwrap_or("");
    // 售价优先取 price_rub（卢布），未注入时按 my_price（人民币）实时换算。
    let price_rub = product
        .get("price_rub")
        .and_then(|v| v.as_f64())
        .filter(|v| *v > 0.0)
        .unwrap_or_else(|| {
            let my_price = product
                .get("my_price")
                .and_then(|v| v.as_f64())
                .unwrap_or(0.0);
            exchange::cny_to_rub(my_price)
        });
    let old_price = product
        .get("old_price")
        .and_then(|v| v.as_f64())
        .unwrap_or(0.0);
    let ozon_category_id = product
        .get("ozon_category_id")
        .and_then(|v| v.as_i64())
        .unwrap_or(0);
    let sku = product.get("sku").and_then(|v| v.as_i64()).unwrap_or(0);
    let weight_kg = product
        .get("weight_kg")
        .and_then(|v| v.as_f64())
        .unwrap_or(0.0);
    let length_cm = product
        .get("length_cm")
        .and_then(|v| v.as_f64())
        .unwrap_or(0.0);
    let width_cm = product
        .get("width_cm")
        .and_then(|v| v.as_f64())
        .unwrap_or(0.0);
    let height_cm = product
        .get("height_cm")
        .and_then(|v| v.as_f64())
        .unwrap_or(0.0);

    // 解析 images JSON 字符串 → 数组
    let images: Vec<String> = product
        .get("images")
        .and_then(|v| v.as_str())
        .and_then(|s| serde_json::from_str(s).ok())
        .unwrap_or_default();

    let primary_image = images.first().cloned().unwrap_or_default();

    // Ozon 要求 price/old_price 为字符串格式（小数点分隔，最多两位小数）
    let price_str = format!("{:.2}", price_rub);
    let old_price_str = if old_price > 0.0 {
        format!("{:.2}", old_price)
    } else {
        price_str.clone()
    };

    // 重量：Ozon 要求 weight 为整数（单位由 weight_unit 决定），使用克
    let weight_g = (weight_kg * 1000.0).round() as i64;

    // 生成货号（不含 "local" 字样，格式 APT{id}）
    let offer_id = generate_offer_id(id);

    // 构建 attributes 数组（Ozon 要求必填属性）
    // 9048 = 货号/条形码属性（必填）
    // 4179 = 条形码属性（提高内容评分）
    let barcode = generate_barcode(id);
    let mut attributes = vec![
        json!({
            "id": 9048,
            "values": [{ "value": offer_id.clone() }]
        }),
        json!({
            "id": 4179,
            "values": [{ "value": barcode }]
        }),
    ];

    // 如果有条目 SKU（Ozon 系统 SKU），添加到 attributes
    if sku > 0 {
        attributes.push(json!({
            "id": 9024,
            "values": [{ "value": format!("{}", sku) }]
        }));
    }

    json!({
        "name": title,
        "offer_id": offer_id,
        "price": price_str,
        "old_price": old_price_str,
        "currency_code": currency_code(shop),
        "vat": "0.2",
        "type_id": ozon_category_id,
        "description_category_id": ozon_category_id,
        "attributes": attributes,
        "images": images,
        "primary_image": primary_image,
        "weight": weight_g,
        "weight_unit": "g",
        "depth": length_cm,
        "width": width_cm,
        "height": height_cm,
        "dimension_unit": "cm"
    })
}

/// 校验编辑上架的必填字段（比一键上架要求更多）。
fn validate_edit_item(product: &Value) -> Vec<String> {
    let mut missing = Vec::new();

    if product
        .get("title")
        .and_then(|v| v.as_str())
        .map(|s| s.is_empty())
        .unwrap_or(true)
    {
        missing.push("title（商品标题）".to_string());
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
            exchange::cny_to_rub(my_price)
        });
    if price_rub <= 0.0 {
        missing.push("price（卢布售价）".to_string());
    }
    let ozon_category_id = product
        .get("ozon_category_id")
        .and_then(|v| v.as_i64())
        .unwrap_or(0);
    if ozon_category_id <= 0 {
        missing.push("ozon_category_id（Ozon 类目 ID）".to_string());
    }
    let weight_kg = product
        .get("weight_kg")
        .and_then(|v| v.as_f64())
        .unwrap_or(0.0);
    if weight_kg <= 0.0 {
        missing.push("weight_kg（商品重量）".to_string());
    }

    missing
}

/// 编辑上架：通过完整商品数据创建/更新 Ozon 商品卡片。
///
/// 请求体格式（/v3/product/import）：
/// ```json
/// {
///   "items": [{
///     "name": "商品名称",
///     "offer_id": "LOCAL-123",
///     "price": "123.45",
///     "old_price": "150.00",
///     "currency_code": "RUB",
///     "vat": "0.2",
///     "type_id": 12345,
///     "description_category_id": 12345,
///     "attributes": [...],
///     "images": ["https://..."],
///     "primary_image": "https://...",
///     "weight": 500,
///     "weight_unit": "g",
///     "depth": 10.5,
///     "width": 8.0,
///     "height": 3.2,
///     "dimension_unit": "cm"
///   }]
/// }
/// ```
///
/// 响应格式：
/// ```json
/// { "result": { "task_id": N, "items": [{ "product_id": N, "errors": [...] }] } }
/// ```
pub async fn ozon_edit_list(product: &Value, shop: &Value) -> Value {
    // 1. 检查店铺凭证
    let Some((client_id, api_key)) = client_id_key(shop) else {
        return json!({
            "success": false,
            "error": "店铺未配置 Client-Id / Api-Key，无法进行编辑上架。请先在「店铺配置」填入 Ozon 后台生成的密钥。"
        });
    };

    // 2. 校验必填字段
    let missing = validate_edit_item(product);
    if !missing.is_empty() {
        return json!({
            "success": false,
            "error": format!("商品数据不完整，缺少以下必填字段：{}。编辑上架需要完整的商品信息（标题、定价、类目、重量等）。", missing.join("、"))
        });
    }

    // 3. 构建符合 Ozon /v3/product/import 规范的请求体
    let item = build_import_item(product, shop);
    let payload = json!({ "items": [item] });

    log::info!(
        "[Ozon编辑上架] 请求 payload: {}",
        serde_json::to_string(&payload).unwrap_or_default()
    );

    // 4. 发送请求并委托响应处理（含任务轮询）
    let client = crate::egress::direct_client();
    match client
        .post(format!("{}/v3/product/import", base_url()))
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
                "[Ozon编辑上架] 响应 status={} body={}",
                status.as_u16(),
                serde_json::to_string(&body).unwrap_or_default()
            );
            response::handle_edit_response(body, status, &client_id, &api_key).await
        }
        Err(e) => {
            log::error!("[Ozon编辑上架] 网络请求失败: {}", e);
            json!({
                "success": false,
                "error": format!("无法连接 Ozon API 服务器：{}。请检查网络连接和 API Base URL 配置。", e)
            })
        }
    }
}
