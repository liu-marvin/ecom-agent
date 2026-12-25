//! 从采集商品补齐草稿扩展字段，以及存量草稿回填。

use serde_json::{json, Value};

use crate::persistence::blocking;

/// 判断 Value 是否为空（Null / 空字符串 / 空数组 / 空对象）。
fn is_empty_value(v: &Value) -> bool {
    match v {
        Value::Null => true,
        Value::String(s) => s.is_empty(),
        Value::Array(a) => a.is_empty(),
        Value::Object(o) => o.is_empty(),
        _ => false,
    }
}

/// 把采集商品中的扩展字段补充到 draft，便于保存到 listing_drafts.extra_data。
/// 优先使用 product 顶层字段，缺失时回退到 characteristics JSON。
pub(crate) fn enrich_draft_from_product(draft: &mut Value, product: &Value) {
    let chars = product.get("characteristics").cloned().unwrap_or(json!({}));
    let simple_fields = [
        "brand",
        "category_name",
        "model_name",
        "seller_code",
        "target_audience",
        "shelf_life_days",
        "configuration",
        "warranty_period",
        "ozon_video",
        "pdf_file_name",
        "tnved_code",
        "product_weight_g",
        "items_per_package",
        "original_factory_quantity",
        "uei_quantity",
        "group_name",
        "material",
        "uv_feature",
        "child_max_age",
        "child_min_age",
        "country_of_origin",
        "pdf_file",
        "dangerous_goods_class",
        "source_notes",
        "package_weight_g",
    ];

    if let Some(obj) = draft.as_object_mut() {
        for key in simple_fields {
            // ★ 原来是 `obj.contains_key(key) { continue; }` —— 只要键存在就跳过。
            //   而草稿 extra_data 初始化时就把 brand / country_of_origin 等写成空串，
            //   结果这些字段永远回填不进去（「库里有值、表单全空」的第二个成因）。
            //   改为：已有**非空**值才跳过，空串 / 空数组视为空缺。
            if obj.get(key).map(|v| !is_empty_value(v)).unwrap_or(false) {
                continue;
            }
            let v = product
                .get(key)
                .cloned()
                .filter(|v| !is_empty_value(v))
                .or_else(|| chars.get(key).cloned().filter(|v| !is_empty_value(v)));
            if let Some(v) = v {
                obj.insert(key.to_string(), v);
            }
        }

        // 数组 / 对象类型字段直接从 product 复制（同样：非空才算已有）
        for key in ["subject_tags", "rich_content", "package_dimensions"] {
            if obj.get(key).map(|v| !is_empty_value(v)).unwrap_or(false) {
                continue;
            }
            if let Some(v) = product.get(key).cloned().filter(|v| !is_empty_value(v)) {
                obj.insert(key.to_string(), v);
            }
        }

        // rich_content：collected_products 没有该列，上面的复制恒落空。
        // 用采集到的富描述（原生富块 / 纯图型描述）派生 Ozon 原生富内容，
        // 否则「JSON 富内容」面板一直是空的（只能等「AI 一键优化」重新生成）。
        if obj
            .get("rich_content")
            .map(|v| is_empty_value(v))
            .unwrap_or(true)
        {
            if let Some(seed) = super::rich_content::seed_from_collected(product) {
                obj.insert("rich_content".to_string(), seed);
            }
        }

        // source_url / source_address 统一映射为 source_address
        if !obj
            .get("source_address")
            .map(|v| !is_empty_value(v))
            .unwrap_or(false)
        {
            let v = product
                .get("source_url")
                .cloned()
                .filter(|v| !is_empty_value(v))
                .or_else(|| {
                    product
                        .get("source_address")
                        .cloned()
                        .filter(|v| !is_empty_value(v))
                });
            if let Some(v) = v {
                obj.insert("source_address".to_string(), v);
            }
        }

        // 发货区域与「跟卖可行性」提示：供编辑页在生成跟卖草稿时强提示/阻断。
        // 纯俄本土 / 其他境外发货且无跨境跟卖卖家时，中国卖家通常无法跟卖。
        let scope = product
            .get("delivery_scope")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        if !scope.is_empty()
            && obj
                .get("delivery_scope")
                .map(|v| is_empty_value(v))
                .unwrap_or(true)
        {
            obj.insert("delivery_scope".to_string(), json!(scope));
        }
        if let Some(origin) = product.get("origin_country").and_then(|v| v.as_str()) {
            if !origin.is_empty()
                && obj
                    .get("origin_country")
                    .map(|v| is_empty_value(v))
                    .unwrap_or(true)
            {
                obj.insert("origin_country".to_string(), json!(origin));
            }
        }
        let has_cn = product
            .get("has_cn_cross_border_seller")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let follow_blocked = (scope == "local_ru" || scope == "cross_border_other") && !has_cn;
        if follow_blocked {
            obj.insert(
                "follow_warning".to_string(),
                json!("该商品为纯本土/非中国发货且无跨境跟卖卖家，中国卖家通常无法跟卖；请确认改用「独立建新卡」模式。"),
            );
        }
    }
}

/// 把 `listing_drafts.extra_data` 的两种读出形态统一解析成对象。
///
/// `db::to_json` 会把以 `{` 开头的文本自动反序列化为 `Value::Object`，
/// 但历史数据 / 其他调用点也可能拿到原始字符串。只认其中一种就会静默丢字段。
pub(crate) fn parse_extra_data(raw: Option<&Value>) -> Value {
    match raw {
        Some(Value::String(s)) => serde_json::from_str::<Value>(s).unwrap_or_else(|_| json!({})),
        Some(v @ Value::Object(_)) => v.clone(),
        _ => json!({}),
    }
}

/// 存量草稿回填：用采集商品的 `characteristics`（已由 [`crate::application::characteristics_map`]
/// 展开）补齐草稿 `extra_data` 里尚缺的字段。
///
/// 只写空缺：用户手填或 AI 已填的值一律不动，避免二次覆盖。
/// 失败仅记日志、不影响生成流程 —— 回填是增益，不是主流程。
pub(crate) async fn backfill_existing_draft(draft_id: i64, product: &Value) {
    let draft = match blocking::get_one_vals(
        "SELECT extra_data FROM listing_drafts WHERE id=?".to_string(),
        vec![json!(draft_id)],
    )
    .await
    {
        Ok(Some(d)) => d,
        _ => return,
    };

    let before = parse_extra_data(draft.get("extra_data"));
    let mut work = before.clone();

    enrich_draft_from_product(&mut work, product);
    if work == before {
        return; // 没有可补的字段
    }

    if let Err(e) = blocking::execute_vals_result(
        "UPDATE listing_drafts SET extra_data=?, updated_at=? WHERE id=?".to_string(),
        vec![
            json!(serde_json::to_string(&work).unwrap_or_else(|_| "{}".to_string())),
            json!(crate::application::now_str()),
            json!(draft_id),
        ],
    )
    .await
    {
        log::warn!("[draft] 存量草稿 {} 回填采集特性失败: {}", draft_id, e);
    }
}
