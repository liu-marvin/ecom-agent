//! FBS / rFBS 自有仓库配置：列仓库 + 给商品设置库存。
//!
//! 仓库主体（地址、营业时间、配送方式）在 Seller 后台人工创建，Seller API 只提供
//! 列表与库存写入。这里默认不允许负库存、单批最多 100 条，并逐条检查 Ozon 返回的
//! `result[].errors` —— 平台严查虚假库存，写入前必须由用户显式确认真实备货量。
use serde_json::{json, Value};

use crate::adapter_port::adapters::ozon_api::OzonApiAdapter;
use crate::adapter_port::ozon_port::OzonPort;

use super::ozon_feedback_service::{base_url, shop_credentials};

/// 单批上限：/v2/products/stocks 官方限制 100 条。
const MAX_ITEMS: usize = 100;
/// /v2/warehouse/list 单页上限 200；20 页足够覆盖多店铺仓库，防游标异常死循环。
const WAREHOUSE_PAGE_SIZE: i64 = 200;
const WAREHOUSE_MAX_PAGES: usize = 20;

pub struct OzonWarehouseService {
    port: OzonApiAdapter,
}

impl OzonWarehouseService {
    pub async fn from_shop(shop_id: i64) -> Option<Self> {
        let (cid, key) = shop_credentials(shop_id).await?;
        Some(Self {
            port: OzonApiAdapter::new(base_url(), cid, key),
        })
    }

    /// 返回 FBS / rFBS 仓库列表（含 OGL 集运仓）。
    /// v2 默认只返回 10 条，必须按 `has_next + cursor` 翻页，否则 OGL 仓会被截断。
    pub async fn list_warehouses(&self) -> Value {
        let mut cursor = String::new();
        let mut all: Vec<Value> = Vec::new();
        let mut truncated = false;
        for page_no in 0..WAREHOUSE_MAX_PAGES {
            match self.port.warehouse_list(WAREHOUSE_PAGE_SIZE, &cursor).await {
                Ok(v) => {
                    let (rows, next) = page_warehouses(&v);
                    all.extend(rows);
                    match next {
                        None => break,
                        Some(c) if c == cursor => break,
                        Some(_c) if page_no + 1 == WAREHOUSE_MAX_PAGES => {
                            truncated = true;
                            break;
                        }
                        Some(c) => cursor = c,
                    }
                }
                Err(e) => {
                    if all.is_empty() {
                        return json!({
                            "ok": false,
                            "blocked": e.is_credential(),
                            "error": e.to_string(),
                        });
                    }
                    log::warn!(
                        "[ozon] 仓库列表第 {} 页失败，返回已取到的 {} 条: {}",
                        page_no + 1,
                        all.len(),
                        e
                    );
                    truncated = true;
                    break;
                }
            }
        }
        let list = mark_warehouses(&all);
        json!({
            "ok": true,
            "warehouses": list,
            "total": list.len(),
            "truncated": truncated,
        })
    }

    /// 给指定仓库设置库存。`items` 形如 `[{offer_id, stock}]`。
    pub async fn apply_stocks(&self, warehouse_id: i64, items: &Value) -> Value {
        if warehouse_id <= 0 {
            return json!({ "ok": false, "error": "请先选择仓库" });
        }
        let Some(arr) = items.as_array() else {
            return json!({ "ok": false, "error": "items 必须是数组" });
        };
        if arr.is_empty() || arr.len() > MAX_ITEMS {
            return json!({
                "ok": false,
                "error": format!("单批商品数需在 1~{} 之间", MAX_ITEMS),
            });
        }
        let mut stocks = Vec::with_capacity(arr.len());
        for it in arr {
            let offer = it.get("offer_id").and_then(|v| v.as_str()).unwrap_or("");
            let stock = it.get("stock").and_then(|v| v.as_i64());
            if offer.trim().is_empty() {
                return json!({ "ok": false, "error": "存在空的 offer_id" });
            }
            let Some(n) = stock else {
                return json!({ "ok": false, "error": format!("{} 的库存必须是整数", offer) });
            };
            if n < 0 {
                return json!({ "ok": false, "error": format!("{} 的库存不能为负数", offer) });
            }
            stocks.push(json!({
                "offer_id": offer,
                "stock": n,
                "warehouse_id": warehouse_id,
            }));
        }
        match self.port.update_stocks(&json!(stocks)).await {
            Ok(resp) => summarize_update(&resp),
            Err(e) => json!({
                "ok": false,
                "blocked": e.is_credential(),
                "error": e.to_string(),
            }),
        }
    }
}

/// 解析单页：返回 (仓库数组, 下一页 cursor)。兼容 v1 的 `result` 数组形态，
/// 但只有显式 `has_next=true` 且 cursor 非空才继续翻页，避免把全量响应当分页。
fn page_warehouses(v: &Value) -> (Vec<Value>, Option<String>) {
    let rows = v
        .get("warehouses")
        .or_else(|| v.get("result"))
        .and_then(|x| x.as_array())
        .cloned()
        .unwrap_or_default();
    let has_next = v
        .get("has_next")
        .and_then(|x| x.as_bool())
        .unwrap_or(false);
    let cursor = v
        .get("cursor")
        .and_then(|x| x.as_str())
        .unwrap_or("")
        .to_string();
    (rows, (has_next && !cursor.is_empty()).then_some(cursor))
}

/// 给仓库补 OGL 识别标记。v2 未文档化专门的 `is_ogl` 字段，用多信号保守判定，
/// 同时保留 `first_mile` / `dropoff_point_id` 供前端展示，不做硬断言。
fn mark_warehouses(rows: &[Value]) -> Vec<Value> {
    rows.iter()
        .map(|w| {
            let name = w.get("name").and_then(|v| v.as_str()).unwrap_or("");
            let fm = w.get("first_mile_type");
            let first_mile = fm
                .and_then(|v| v.get("first_mile_type"))
                .and_then(|v| v.as_str())
                .or_else(|| fm.and_then(|v| v.as_str()))
                .unwrap_or("")
                .to_string();
            let dropoff = fm
                .and_then(|v| v.get("dropoff_point_id"))
                .and_then(|v| v.as_str())
                .or_else(|| w.get("dropoff_point_id").and_then(|v| v.as_str()))
                .unwrap_or("")
                .to_string();
            let explicit = ["is_ogl", "is_global", "is_agl"]
                .iter()
                .any(|k| w.get(k).and_then(|v| v.as_bool()) == Some(true))
                || w
                    .get("logistics_scheme")
                    .or_else(|| w.get("logistics_type"))
                    .and_then(|v| v.as_str())
                    .is_some_and(|s| s.to_uppercase().contains("OGL"));
            let by_name = ["ogl", "global logistics", "中通", "圆通", "广州", "嘉兴"]
                .iter()
                .any(|k| name.to_lowercase().contains(k));
            let by_first_mile =
                first_mile.eq_ignore_ascii_case("DropOff") && !dropoff.is_empty();
            let mut out = w.clone();
            if let Value::Object(ref mut m) = out {
                m.insert("is_ogl".into(), json!(explicit || by_name || by_first_mile));
                m.insert("first_mile".into(), json!(first_mile));
                m.insert("dropoff_point_id".into(), json!(dropoff));
            }
            out
        })
        .collect()
}

/// Ozon 返回 HTTP 200 也可能逐条失败，必须检查 `result[].updated / errors`。
fn summarize_update(resp: &Value) -> Value {
    let items = resp
        .get("result")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let mut updated = 0usize;
    let mut errors: Vec<Value> = Vec::new();
    for it in &items {
        if it.get("updated").and_then(|v| v.as_bool()) == Some(true) {
            updated += 1;
        } else {
            errors.push(it.clone());
        }
    }
    json!({
        "ok": errors.is_empty(),
        "updated": updated,
        "failed": errors.len(),
        "errors": errors,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn v2_page_returns_cursor_when_has_next() {
        let v = json!({
            "warehouses": [{"warehouse_id": 1}, {"warehouse_id": 2}],
            "cursor": "next-page", "has_next": true
        });
        let (rows, next) = page_warehouses(&v);
        assert_eq!(rows.len(), 2);
        assert_eq!(next.as_deref(), Some("next-page"));
    }

    #[test]
    fn full_response_without_has_next_stops_pagination() {
        let v = json!({ "result": [{"warehouse_id": 1}], "cursor": "" });
        let (rows, next) = page_warehouses(&v);
        assert_eq!(rows.len(), 1);
        assert_eq!(next, None);
    }

    #[test]
    fn marks_ogl_warehouse_by_name_and_dropoff() {
        let by_name = mark_warehouses(&[json!({"name": "OGL 中通广州仓", "warehouse_id": 9})]);
        assert_eq!(by_name[0]["is_ogl"], true);
        let by_first_mile = mark_warehouses(&[json!({
            "name": "仓 A",
            "first_mile_type": {"first_mile_type": "DropOff", "dropoff_point_id": "dp-1"}
        })]);
        assert_eq!(by_first_mile[0]["is_ogl"], true);
        assert_eq!(by_first_mile[0]["dropoff_point_id"], "dp-1");
    }

    #[test]
    fn plain_fbs_warehouse_is_not_marked_as_ogl() {
        let out = mark_warehouses(&[json!({"name": "Moscow FBS", "is_rfbs": false})]);
        assert_eq!(out[0]["is_ogl"], false);
    }

    #[test]
    fn reports_per_item_failures_even_on_http_200() {
        let resp = json!({"result": [
            {"offer_id": "A", "updated": true, "errors": []},
            {"offer_id": "B", "updated": false, "errors": [{"code": "NOT_FOUND"}]}
        ]});
        let out = summarize_update(&resp);
        assert_eq!(out["ok"], false);
        assert_eq!(out["updated"], 1);
        assert_eq!(out["failed"], 1);
    }

    #[test]
    fn all_updated_is_ok() {
        let resp = json!({"result": [{"offer_id": "A", "updated": true}]});
        assert_eq!(summarize_update(&resp)["ok"], true);
    }
}
