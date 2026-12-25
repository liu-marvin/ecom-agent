//! OGL / rFBS carriage 发运单：只读查询 + 人工触发的写操作。
//!
//! 红线（业务约束，不是实现细节）：
//! - 不接定时任务、不自动创建/确认发运单；每次写操作都由用户在界面显式触发。
//! - 创建时必须确认「已剔除未备货订单」，Ozon 确认发运后订单与货位数不可修改。
//! - 上门揽收在圆通/中通外部系统预约，Seller API 无此能力。
//! - 本地留痕失败回传 `local_error`，不静默吞掉，也不阻断已成功的外部调用。
use serde_json::{json, Value};

use crate::adapter_port::adapters::ozon_api::OzonApiAdapter;
use crate::adapter_port::ozon_port::{OzonError, OzonPort};
use crate::persistence::repositories::OzonCarriageRepository;

use super::ozon_feedback_service::{base_url, shop_credentials};

pub struct OzonCarriageService {
    shop_id: i64,
    port: OzonApiAdapter,
}

impl OzonCarriageService {
    pub async fn from_shop(shop_id: i64) -> Option<Self> {
        let (cid, key) = shop_credentials(shop_id).await?;
        Some(Self {
            shop_id,
            port: OzonApiAdapter::new(base_url(), cid, key),
        })
    }

    /// 配送方式与发运单列表（只读，不落库）。
    pub async fn delivery_list(&self) -> Value {
        match self.port.carriage_delivery_list(&json!({})).await {
            Ok(v) => json!({ "ok": true, "data": v }),
            Err(e) => fail(&e),
        }
    }

    /// 发运单详情（只读）。`available_actions` 决定是否需要创建进仓通行证。
    pub async fn get(&self, body: &Value) -> Value {
        let id = match required_carriage_id(body) {
            Ok(v) => v,
            Err(e) => return e,
        };
        match self.port.carriage_get(&json!({ "carriage_id": id })).await {
            Ok(v) => json!({ "ok": true, "carriage_id": id, "data": v }),
            Err(e) => fail(&e),
        }
    }

    /// 本工具发起过的发运单留痕。
    pub async fn local_list(&self, limit: i64) -> Value {
        match OzonCarriageRepository::list(self.shop_id, limit).await {
            Ok(items) => json!({ "ok": true, "items": items, "total": items.len() }),
            Err(e) => json!({ "ok": false, "error": e.to_string() }),
        }
    }

    /// 创建发运单：把「已剔除未备货订单」的确认放在服务端，避免前端绕过。
    pub async fn create(&self, body: &Value) -> Value {
        if let Err(e) = validate_create(body) {
            return e;
        }
        match self.port.carriage_create(&create_payload(body)).await {
            Ok(v) => {
                let id = carriage_id_from(&v).unwrap_or(0);
                self.finalize("create", id, &v, body).await
            }
            Err(e) => fail(&e),
        }
    }

    pub async fn approve(&self, body: &Value) -> Value {
        let id = match required_carriage_id(body) {
            Ok(v) => v,
            Err(e) => return e,
        };
        match self.port.carriage_approve(&action_body(body)).await {
            Ok(v) => self.finalize("approve", id, &v, body).await,
            Err(e) => fail(&e),
        }
    }

    pub async fn cancel(&self, body: &Value) -> Value {
        let id = match required_carriage_id(body) {
            Ok(v) => v,
            Err(e) => return e,
        };
        match self.port.carriage_cancel(&action_body(body)).await {
            Ok(v) => self.finalize("cancel", id, &v, body).await,
            Err(e) => fail(&e),
        }
    }

    /// 自送集运仓的进仓通行证；车牌/司机信息由 body 透传（未联调，不硬编码结构）。
    pub async fn create_pass(&self, body: &Value) -> Value {
        let id = match required_carriage_id(body) {
            Ok(v) => v,
            Err(e) => return e,
        };
        match self.port.carriage_pass_create(&action_body(body)).await {
            Ok(v) => self.finalize("pass_create", id, &v, body).await,
            Err(e) => fail(&e),
        }
    }

    /// 大包（货位）标签，只读获取，不改发运单状态。
    pub async fn container_labels(&self, body: &Value) -> Value {
        if let Err(e) = required_carriage_id(body) {
            return e;
        }
        match self
            .port
            .carriage_container_labels(&action_body(body))
            .await
        {
            Ok(v) => json!({ "ok": true, "data": v }),
            Err(e) => fail(&e),
        }
    }

    /// 统一收尾：检查 Ozon 逐条错误、落本地留痕、把落库失败回传给调用方。
    async fn finalize(&self, action: &str, id: i64, resp: &Value, body: &Value) -> Value {
        let errors = collect_api_errors(resp);
        let mut out = json!({
            "ok": errors.is_empty(),
            "action": action,
            "carriage_id": id,
            "data": resp.clone(),
            "errors": errors,
        });
        if id <= 0 {
            out["ok"] = json!(false);
            out["error"] = json!("Ozon 未返回 carriage_id，请到卖家后台核对是否创建成功");
            return out;
        }
        let row = carriage_row(self.shop_id, action, id, body, resp, &errors);
        match OzonCarriageRepository::upsert(&row).await {
            Ok(()) => out["local_saved"] = json!(true),
            Err(e) => {
                log::warn!("[ozon] carriage {} 本地留痕失败: {}", id, e);
                out["local_saved"] = json!(false);
                out["local_error"] = json!(e.to_string());
            }
        }
        out
    }
}

fn fail(e: &OzonError) -> Value {
    json!({ "ok": false, "blocked": e.is_credential(), "error": e.to_string() })
}

fn required_carriage_id(body: &Value) -> Result<i64, Value> {
    let id = body
        .get("carriage_id")
        .and_then(|v| v.as_i64())
        .unwrap_or(0);
    if id > 0 {
        Ok(id)
    } else {
        Err(json!({ "ok": false, "error": "carriage_id 必须是正整数" }))
    }
}

/// 官方 `carriage/create` 白名单参数；本地确认字段不外发，避免被 Ozon 判参数错误。
fn create_payload(body: &Value) -> Value {
    let mut out = json!({
        "delivery_method_id": body.get("delivery_method_id").cloned().unwrap_or(json!(0)),
        "first_mile_from_time": body.get("first_mile_from_time").cloned().unwrap_or(json!("")),
        "first_mile_to_time": body.get("first_mile_to_time").cloned().unwrap_or(json!("")),
    });
    if let Some(c) = body.get("comment").and_then(|v| v.as_str()) {
        out["comment"] = json!(c);
    }
    out
}

/// 其余 carriage 接口参数尚未联调：透传并剔除本地专用字段。
fn action_body(body: &Value) -> Value {
    let mut v = body.clone();
    if let Value::Object(ref mut m) = v {
        m.remove("shop_id");
        m.remove("confirmed");
        m.remove("warehouse_name");
    }
    v
}

fn validate_create(body: &Value) -> Result<(), Value> {
    if body
        .get("delivery_method_id")
        .and_then(|v| v.as_i64())
        .unwrap_or(0)
        <= 0
    {
        return Err(json!({ "ok": false, "error": "请先选择 OGL 配送方式" }));
    }
    for k in ["first_mile_from_time", "first_mile_to_time"] {
        if body
            .get(k)
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .is_empty()
        {
            return Err(json!({ "ok": false, "error": format!("缺少 {}（HH:mm）", k) }));
        }
    }
    if body.get("confirmed").and_then(|v| v.as_bool()) != Some(true) {
        return Err(json!({
            "ok": false,
            "error": "请确认已剔除未备货订单：发运单确认后订单与货位数不可修改",
        }));
    }
    Ok(())
}

fn collect_api_errors(resp: &Value) -> Vec<Value> {
    let from_result = resp
        .pointer("/result/errors")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    if !from_result.is_empty() {
        return from_result;
    }
    resp.get("errors")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default()
}

fn carriage_id_from(resp: &Value) -> Option<i64> {
    resp.pointer("/result/carriage_id")
        .and_then(|v| v.as_i64())
        .or_else(|| resp.get("carriage_id").and_then(|v| v.as_i64()))
}

fn status_from(resp: &Value) -> String {
    resp.pointer("/result/status")
        .and_then(|v| v.as_str())
        .or_else(|| resp.pointer("/result/state").and_then(|v| v.as_str()))
        .or_else(|| resp.get("status").and_then(|v| v.as_str()))
        .unwrap_or("")
        .to_string()
}

fn carriage_row(
    shop_id: i64,
    action: &str,
    id: i64,
    body: &Value,
    resp: &Value,
    errors: &[Value],
) -> Value {
    let get = |k: &str| body.get(k).cloned().unwrap_or_else(|| json!(""));
    json!({
        "shop_id": shop_id,
        "carriage_id": id,
        "delivery_method_id": body.get("delivery_method_id").cloned().unwrap_or(json!(0)),
        "warehouse_id": body.get("warehouse_id").cloned().unwrap_or(json!(0)),
        "warehouse_name": get("warehouse_name"),
        "is_ogl": body.get("is_ogl").and_then(|v| v.as_bool()).unwrap_or(false),
        "first_mile_date": get("first_mile_date"),
        "first_mile_from_time": get("first_mile_from_time"),
        "first_mile_to_time": get("first_mile_to_time"),
        "status": status_from(resp),
        "postings_count": resp.pointer("/result/postings_count").and_then(|v| v.as_i64()).unwrap_or(0),
        "last_action": action,
        "pass_json": if action == "pass_create" { resp.clone() } else { json!({}) },
        "raw_json": resp.clone(),
        "error": if errors.is_empty() {
            String::new()
        } else {
            json!(errors).to_string()
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn create_requires_explicit_postings_confirmation() {
        let body = json!({
            "delivery_method_id": 12,
            "first_mile_from_time": "09:00",
            "first_mile_to_time": "18:00"
        });
        assert_eq!(validate_create(&body).unwrap_err()["ok"], false);
        let mut ok = body.clone();
        ok["confirmed"] = json!(true);
        assert!(validate_create(&ok).is_ok());
    }

    #[test]
    fn create_payload_excludes_local_only_fields() {
        let body = json!({
            "delivery_method_id": 12, "first_mile_from_time": "09:00",
            "first_mile_to_time": "18:00", "confirmed": true,
            "shop_id": 3, "comment": "旺季批次"
        });
        let out = create_payload(&body);
        assert_eq!(out["delivery_method_id"], 12);
        assert_eq!(out["comment"], "旺季批次");
        assert!(out.get("confirmed").is_none());
        assert!(out.get("shop_id").is_none());
    }

    #[test]
    fn per_item_errors_mark_response_failed() {
        let resp = json!({ "result": { "carriage_id": 7, "errors": [{"code": "NO_POSTINGS"}] } });
        assert_eq!(collect_api_errors(&resp).len(), 1);
        assert_eq!(carriage_id_from(&resp), Some(7));
        assert_eq!(status_from(&resp), "");
    }

    #[test]
    fn status_falls_back_to_state_field() {
        assert_eq!(
            status_from(&json!({ "result": { "state": "formed" } })),
            "formed"
        );
    }

    #[test]
    fn carriage_row_keeps_pass_response_only_for_pass_action() {
        let body = json!({ "carriage_id": 7, "shop_id": 1 });
        let resp = json!({ "result": { "carriage_id": 7, "status": "new" } });
        let row = carriage_row(1, "create", 7, &body, &resp, &[]);
        assert_eq!(row["status"], "new");
        assert_eq!(row["pass_json"], json!({}));
        let pass = carriage_row(1, "pass_create", 7, &body, &resp, &[]);
        assert_eq!(pass["pass_json"]["result"]["carriage_id"], 7);
    }
}
