//! Ozon 反馈响应 → 落库字段的纯解析层（无 IO、可单测）。
//!
//! 四类响应结构互相独立，任一路失败不影响其它路；解析只负责「取值 + 归一化」，
//! 不做业务判定。Ozon 不同版本把数组放在 `items` / `result.items` / `products` 下，
//! 这里统一兼容；数值字段允许为 null（审核期内容评级显示「计算中」），
//! 必须保留 NULL 而不是落成 0 分。
use serde_json::{json, Value};
use std::collections::HashMap;

/// 兼容三种容器：顶层 `items` / `result.items` / `products`（rating-by-sku）。
fn items(v: &Value) -> Vec<&Value> {
    if let Some(a) = v.get("items").and_then(|x| x.as_array()) {
        return a.iter().collect();
    }
    if let Some(a) = v
        .get("result")
        .and_then(|r| r.get("items"))
        .and_then(|x| x.as_array())
    {
        return a.iter().collect();
    }
    if let Some(a) = v.get("products").and_then(|x| x.as_array()) {
        return a.iter().collect();
    }
    vec![]
}

/// 字符串或数字都当 ID 用（Ozon 的 product_id / sku 常是整数）。
fn txt(v: &Value, k: &str) -> String {
    match v.get(k) {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        _ => String::new(),
    }
}

/// 嵌套取值，路径任一环缺失返回空串。
fn nested_txt(v: &Value, path: &[&str]) -> String {
    let mut cur = v;
    for (i, k) in path.iter().enumerate() {
        if i + 1 == path.len() {
            return txt(cur, k);
        }
        match cur.get(*k) {
            Some(next) => cur = next,
            None => return String::new(),
        }
    }
    String::new()
}

fn opt_f64(v: &Value) -> Option<f64> {
    match v {
        Value::Number(n) => n.as_f64(),
        Value::String(s) if !s.trim().is_empty() => s.trim().parse().ok(),
        _ => None,
    }
}

#[derive(Debug, Default, Clone)]
pub struct InfoFields {
    pub product_id: String,
    pub sku: String,
    pub state: String,
    pub state_description: String,
    pub state_tooltip: String,
    pub visibility: String,
}

#[derive(Debug, Default, Clone)]
pub struct RatingFields {
    pub rating: Option<f64>,
    pub groups: Value,
    pub defect_count: i64,
}

#[derive(Debug, Default, Clone)]
pub struct PriceFields {
    pub color: String,
    pub index_value: Option<f64>,
    pub competitor_min_price: String,
    pub currency: String,
}

#[derive(Debug, Default, Clone)]
pub struct StockFields {
    pub total: i64,
    pub by_warehouse: Value,
}

/// `/v3/product/info/list`：按 offer_id 索引，建立三码映射与审核状态。
pub fn parse_info_list(v: &Value) -> HashMap<String, InfoFields> {
    let mut out = HashMap::new();
    for it in items(v) {
        let offer = txt(it, "offer_id");
        if offer.is_empty() {
            continue;
        }
        let status = it.get("status").unwrap_or(&Value::Null);
        out.insert(
            offer,
            InfoFields {
                product_id: txt(it, "product_id"),
                sku: {
                    let direct = txt(it, "sku");
                    if direct.is_empty() {
                        // 部分版本把站点 sku 放在 sources[].sku / skus[] 里。
                        it.get("sources")
                            .and_then(|x| x.as_array())
                            .and_then(|a| a.first())
                            .map(|s| txt(s, "sku"))
                            .unwrap_or_default()
                    } else {
                        direct
                    }
                },
                state: txt(status, "state"),
                state_description: txt(status, "state_description"),
                state_tooltip: txt(status, "state_tooltip"),
                visibility: {
                    let vis = txt(it, "visibility");
                    if vis.is_empty() {
                        txt(status, "state_name")
                    } else {
                        vis
                    }
                },
            },
        );
    }
    out
}

/// `/v1/product/rating-by-sku`：按站点 sku 索引。
/// `defect_count` = 所有未满足的 conditions 数，可直接作为「待优化项」计数。
pub fn parse_ratings(v: &Value) -> HashMap<String, RatingFields> {
    let mut out = HashMap::new();
    for p in items(v) {
        let sku = txt(p, "sku");
        if sku.is_empty() {
            continue;
        }
        let groups = p.get("groups").cloned().unwrap_or_else(|| json!([]));
        let mut defect_count = 0i64;
        if let Some(arr) = groups.as_array() {
            for g in arr {
                if let Some(conds) = g.get("conditions").and_then(|x| x.as_array()) {
                    defect_count += conds
                        .iter()
                        .filter(|c| c.get("fulfilled").and_then(|x| x.as_bool()) == Some(false))
                        .count() as i64;
                }
            }
        }
        out.insert(
            sku,
            RatingFields {
                rating: p.get("rating").and_then(opt_f64),
                groups,
                defect_count,
            },
        );
    }
    out
}

/// `/v5/product/info/prices`：按 offer_id 索引价格指数与竞品最低价。
pub fn parse_prices(v: &Value) -> HashMap<String, PriceFields> {
    let mut out = HashMap::new();
    for it in items(v) {
        let offer = txt(it, "offer_id");
        if offer.is_empty() {
            continue;
        }
        let idx = it.get("price_indexes").unwrap_or(&Value::Null);
        let index_value = idx.get("price_index_value").and_then(opt_f64).or_else(|| {
            nested_txt(idx, &["ozon_index_data", "price_index_value"])
                .parse()
                .ok()
        });
        out.insert(
            offer,
            PriceFields {
                color: txt(idx, "color_index"),
                index_value,
                competitor_min_price: nested_txt(idx, &["ozon_index_data", "min_price"]),
                currency: nested_txt(it, &["price", "currency_code"]),
            },
        );
    }
    out
}

/// `/v4/product/info/stocks`：按 offer_id 汇总可售库存。
pub fn parse_stocks(v: &Value) -> HashMap<String, StockFields> {
    let mut out = HashMap::new();
    for it in items(v) {
        let offer = txt(it, "offer_id");
        if offer.is_empty() {
            continue;
        }
        let stocks = it.get("stocks").cloned().unwrap_or_else(|| json!([]));
        let total = stocks
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|s| s.get("present").and_then(|x| x.as_i64()))
                    .sum::<i64>()
            })
            .unwrap_or(0);
        out.insert(
            offer,
            StockFields {
                total,
                by_warehouse: stocks,
            },
        );
    }
    out
}

/// 把四路解析结果 + 导入错误 + 原始响应合成一条 upsert 行。
#[allow(clippy::too_many_arguments)]
pub fn build_feedback_row(
    target: &Value,
    info: Option<&InfoFields>,
    rating: Option<&RatingFields>,
    price: Option<&PriceFields>,
    stock: Option<&StockFields>,
    import_errors: &Value,
    raw: &Value,
    last_error: &str,
) -> Value {
    json!({
        "shop_id": target.get("shop_id").cloned().unwrap_or(json!(0)),
        "draft_id": target.get("draft_id").cloned().unwrap_or(json!(0)),
        "offer_id": txt(target, "offer_id"),
        "ozon_product_id": info.map(|i| i.product_id.clone()).unwrap_or_default(),
        "ozon_sku": info.map(|i| i.sku.clone()).unwrap_or_default(),
        "status_state": info.map(|i| i.state.clone()).unwrap_or_default(),
        "status_description": info.map(|i| i.state_description.clone()).unwrap_or_default(),
        "status_tooltip": info.map(|i| i.state_tooltip.clone()).unwrap_or_default(),
        "visibility": info.map(|i| i.visibility.clone()).unwrap_or_default(),
        "content_rating": rating.and_then(|r| r.rating).map(|n| json!(n)).unwrap_or(Value::Null),
        "rating_groups_json": rating.map(|r| r.groups.clone()).unwrap_or_else(|| json!([])),
        "defect_count": rating.map(|r| r.defect_count).unwrap_or(0),
        "price_index_color": price.map(|p| p.color.clone()).unwrap_or_default(),
        "price_index_value": price.and_then(|p| p.index_value).map(|n| json!(n)).unwrap_or(Value::Null),
        "competitor_min_price": price.map(|p| p.competitor_min_price.clone()).unwrap_or_default(),
        "price_currency": price.map(|p| p.currency.clone()).unwrap_or_default(),
        "stock_total": stock.map(|s| s.total).unwrap_or(0),
        "stock_by_warehouse_json": stock.map(|s| s.by_warehouse.clone()).unwrap_or_else(|| json!([])),
        "import_errors_json": import_errors.clone(),
        "raw_json": raw.clone(),
        "last_error": last_error,
    })
}

/// 按 key 取单条原始响应，供 `raw_json` 留痕；只存本条，不存整批（避免每行重复）。
pub fn raw_for(resp: &Value, key: &str, val: &str) -> Value {
    items(resp)
        .into_iter()
        .find(|it| txt(it, key) == val)
        .cloned()
        .unwrap_or(Value::Null)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_info_list_from_result_items() {
        let v = json!({"result": {"items": [{
            "offer_id": "SKU-1", "product_id": 123, "sku": 3740718074u64,
            "status": {"state": "moderation_failed", "state_tooltip": "缺少主图"},
            "visibility": "VALIDATION_STATE_FAIL"
        }]}});
        let m = parse_info_list(&v);
        let i = &m["SKU-1"];
        assert_eq!(i.product_id, "123");
        assert_eq!(i.sku, "3740718074");
        assert_eq!(i.state, "moderation_failed");
        assert_eq!(i.state_tooltip, "缺少主图");
    }

    #[test]
    fn rating_null_stays_null_not_zero() {
        let v = json!({"products": [{"sku": 1, "rating": null, "groups": []}]});
        let m = parse_ratings(&v);
        assert!(m["1"].rating.is_none());
    }

    #[test]
    fn counts_unfulfilled_conditions() {
        let v = json!({"products": [{"sku": 2, "rating": 82.0, "groups": [
            {"key": "media", "conditions": [
                {"key": "a", "fulfilled": true},
                {"key": "b", "fulfilled": false}
            ]}
        ]}]});
        let m = parse_ratings(&v);
        assert_eq!(m["2"].rating, Some(82.0));
        assert_eq!(m["2"].defect_count, 1);
    }

    #[test]
    fn parses_price_index_and_stocks() {
        let prices = json!({"items": [{"offer_id": "A", "price_indexes": {
            "color_index": "RED", "price_index_value": 1.4,
            "ozon_index_data": {"min_price": "99.00"}
        }, "price": {"currency_code": "RUB"}}]});
        let p = &parse_prices(&prices)["A"];
        assert_eq!(p.color, "RED");
        assert_eq!(p.index_value, Some(1.4));
        assert_eq!(p.competitor_min_price, "99.00");
        let stocks = json!({"items": [{"offer_id": "A", "stocks": [
            {"present": 3}, {"present": 7}
        ]}]});
        assert_eq!(parse_stocks(&stocks)["A"].total, 10);
    }

    #[test]
    fn build_row_merges_four_sources() {
        let target = json!({"shop_id": 3, "draft_id": 9, "offer_id": "A"});
        let info = InfoFields {
            state: "IN_SALE".into(),
            ..Default::default()
        };
        let rating = RatingFields {
            rating: Some(82.0),
            ..Default::default()
        };
        let row = build_feedback_row(
            &target,
            Some(&info),
            Some(&rating),
            None,
            None,
            &json!([]),
            &json!({}),
            "",
        );
        assert_eq!(row["offer_id"], "A");
        assert_eq!(row["status_state"], "IN_SALE");
        assert_eq!(row["content_rating"], 82.0);
        assert_eq!(row["shop_id"], 3);
    }
}
