//! 编辑器与新草稿共享的变体读路径。只按 SKU 对齐，不依赖页面数组的排列顺序。
use super::ozon_price::price_to_f64;
use serde_json::{json, Value};
use std::collections::HashMap;

fn rows(value: &Value) -> Vec<Value> {
    match value {
        Value::Array(items) => items.clone(),
        Value::String(s) => serde_json::from_str(s).unwrap_or_default(),
        _ => vec![],
    }
}

fn id(row: &Value) -> Option<String> {
    ["sku", "sku_id", "articul", "offer_id"]
        .iter()
        .find_map(|key| {
            let value = row.get(*key)?;
            if let Some(n) = value.as_u64() {
                return (n > 0).then(|| n.to_string());
            }
            let text = value.as_str()?.trim();
            (!text.is_empty() && text != "0").then(|| text.to_owned())
        })
}

fn amount(row: &Value, keys: &[&str]) -> Option<f64> {
    keys.iter()
        .map(|key| price_to_f64(row.get(*key)))
        .find(|p| *p > 0.0)
}

// 仅处理采集数据，不更改已编辑的草稿、货号或合同币种。
pub(crate) fn collected_variants(product: &Value) -> Vec<Value> {
    let details = rows(&product["ozon_variants"]);
    let refreshed = details.iter().any(|v| v.get("follow_status").is_some());
    let mut variants = if refreshed {
        details.clone()
    } else {
        rows(&product["variants"])
    };
    if variants.is_empty() {
        variants = details.clone();
    }
    if variants.is_empty() {
        variants = rows(&product["skus"]);
    }
    let by_sku: HashMap<_, _> = details.iter().filter_map(|v| Some((id(v)?, v))).collect();
    for row in variants.iter_mut().filter(|v| v.is_object()) {
        let sku = id(row);
        let detail = sku.as_ref().and_then(|k| by_sku.get(k)).copied();
        if let Some(detail) = detail {
            for (key, alias) in [
                ("weight_g", "weightG"),
                ("length_mm", "lengthMm"),
                ("width_mm", "widthMm"),
                ("height_mm", "heightMm"),
                ("blackPrice", "blackPrice"),
                ("cardPrice", "cardPrice"),
            ] {
                if let Some(n) = amount(detail, &[key, alias]) {
                    row[key] = json!(n);
                }
            }
        }
        let sale = |v: &Value| amount(v, &["price", "blackPrice", "salePrice"]);
        let original = |v: &Value| amount(v, &["old_price", "originalPrice", "oldPrice"]);
        let price = detail.and_then(sale).or_else(|| sale(row));
        let old = detail.and_then(original).or_else(|| {
            (sale(row).is_none() || sale(row) == price)
                .then(|| original(row))
                .flatten()
        });
        // 详情页展示价只供参考，不能当成竞争报价用于刊登。
        row["display_price_rub"] = json!(price);
        let old = old.filter(|v| *v > price.unwrap_or_default());
        let price = if row["follow_status"] == "ok" {
            amount(row, &["follow_lowest_price"])
        } else {
            None
        };
        row["follow_lowest_price"] = json!(price);
        row["price"] = json!(price);
        row["old_price"] = json!(old.filter(|v| *v > price.unwrap_or_default()));
        if row["offer_id"].as_str().is_none_or(|s| s.trim().is_empty()) {
            row["offer_id"] = json!(row["articul"]
                .as_str()
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .or(sku));
        }
        if let Some(map) = row["aspectValues"].as_object() {
            let spec = map
                .values()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join(" / ");
            if !spec.is_empty() {
                row["sku_name"] = json!(spec);
            }
        }
        if row["name"].as_str().is_none_or(str::is_empty) {
            if let Some(map) = row["aspectValues"].as_object() {
                row["name"] = json!(map
                    .values()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join(" / "));
            }
        }
        if row["image"].as_str().is_none_or(str::is_empty) && row["coverImage"].is_string() {
            row["image"] = row["coverImage"].clone();
        }
    }
    variants
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deep_specs_follow_sku_not_position() {
        let rows = collected_variants(&json!({
            "variants":[{"sku":"1"},{"sku":"2"}],
            "ozon_variants":[{"sku":2,"blackPrice":900,"cardPrice":800,"weightG":200,"lengthMm":120}]
        }));
        assert!(rows[0]["price"].is_null());
        assert!(rows[0]["weight_g"].is_null());
        assert_eq!(rows[1]["display_price_rub"], 900.0);
        assert_eq!(rows[1]["weight_g"], 200.0);
        assert_eq!(rows[1]["length_mm"], 120.0);
    }

    #[test]
    fn six_skus_join_by_identity_and_never_copy_parent() {
        let product = json!({
            "price_rub":1352.23,"collection_price":1253,
            "variants": [{"sku":"11"},{"sku":"12"},{"articul":"13"},{"sku":14},{"sku":15},{"sku":16}],
            "ozon_variants":json!([
                {"sku":13,"price":890,"originalPrice":999},
                {"sku":12,"price":"780,50","oldPrice":"899"},
                {"sku":"11","price":730,"old_price":870},
                {"sku":14,"price":950,"old_price":800},
                {"sku":15,"price":990},
                {"sku":17,"price":1030}
            ]).to_string()
        });
        let v = collected_variants(&product);
        assert_eq!(v.len(), 6);
        let prices: Vec<_> = v
            .iter()
            .map(|r| (r["display_price_rub"].as_f64(), r["old_price"].as_f64()))
            .collect();
        assert_eq!(
            prices,
            vec![
                (Some(730.), Some(870.)),
                (Some(780.5), Some(899.)),
                (Some(890.), Some(999.)),
                (Some(950.), None),
                (Some(990.), None),
                (None, None)
            ]
        );
        assert_eq!(v[5]["offer_id"], "16");
        assert!(v.iter().all(|row| row["price"].is_null()));
    }
}
