//! 新草稿初始载荷、类目解析留档与 SKU 子表写入。

use serde_json::{json, Map, Value};

use crate::persistence::repositories::listing_draft_sku_repository::{
    ListingDraftSkuRepository, RusqliteListingDraftSkuRepository,
};

/// 单个商品的草稿生成结果。
pub(crate) enum DraftOutcome {
    /// 复用已有草稿（不计入 created）。
    Reused(i64),
    /// 新建成功。
    Created(i64),
    /// 商品不存在 / 写库失败。
    Skipped,
}

/// 按采集商品构造草稿初始 payload（不含 extra_data 扩展字段）。
pub(crate) fn build_draft_payload(
    product: &Value,
    pid: i64,
    shop_id: i64,
    description_category_id: i64,
    type_id: i64,
) -> Value {
    let offer_id = format!("offer-{}-{}", shop_id, pid);
    let images: Vec<String> = product
        .get("images")
        .and_then(|v| v.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str().map(|s| s.to_string()))
                .collect()
        })
        .unwrap_or_default();
    let primary = images.first().cloned().unwrap_or_default();

    // 统一使用 mm/g 作为编辑与存储单位，Ozon API 同时接受 mm/g 与 cm/kg。
    let num = |key: &str| product.get(key).and_then(|v| v.as_f64()).unwrap_or(0.0);
    let length_cm = num("length_cm");
    let width_cm = num("width_cm");
    let height_cm = num("height_cm");
    let weight_kg = num("weight_kg");

    // ★ 轨道 A：把固定 ID 真属性（品牌 85）与采集/AI 属性合并。
    //   `product.attributes` 恒为 []（全项目无写入点），真正的来源是
    //   `product.brand`（webBrand 采集）与 `characteristics_mapped.brand`。
    let raw_attributes: Vec<Value> = product
        .get("attributes")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let (attributes, bind_stat) =
        crate::application::fixed_attribute_binder::bind(product, &raw_attributes);
    if bind_stat.unbound > 0 || bind_stat.submittable() > 0 {
        log::info!(
            "[属性绑定] product_id={} 可提交 {} 条（固定ID {} / 名称绑回 {} / 保留 {}），未绑定 {} 条",
            pid,
            bind_stat.submittable(),
            bind_stat.bound_fixed,
            bind_stat.bound_by_name,
            bind_stat.kept,
            bind_stat.unbound
        );
    }

    let barcode = product
        .get("barcode")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    // 内部价格口径统一为卢布：my_price 是人民币目标价，需换算；采集价已是卢布。
    // 汇率未就绪时回落到卢布采集价，绝不写 0 价（Ozon 会拒，且用户会以为定价丢了）。
    let collection_price = num("collection_price");
    let price_rub = draft_price_rub_with_rate(product, crate::exchange::current_rate());

    json!({
        "product_id": pid,
        "shop_id": shop_id,
        "offer_id": offer_id,
        "name": product.get("title").cloned().unwrap_or(json!("")),
        // ★ description 故意留空：不复制 1688 商品原文（含【平台活动】等中文段落）。
        //   空草稿让 ⑤ 段 `generate_description` 产出纯俄语简介；含中文的存量
        //   description 在「AI 一键优化」写回时也会被识别为污染并强制重写。
        "description": json!(""),
        // model_name 不入核心列（见 listing_draft_repository.rs::CORE_FIELDS），
        // 落到 extra_data。先从采集值派生默认，再由 ⑤ 段 AI 用真实 Ozon 型号覆盖。
        "model_name": derive_model_name(product),
        "bullets": [],
        "description_category_id": description_category_id,
        "type_id": type_id,
        // 售价取卢布价（my_price 换算后），划线价取 Ozon 采集价，与前端预填逻辑保持一致。
        "price": price_rub,
        "old_price": collection_price,
        "currency_code": "RUB",
        "vat": product.get("vat").and_then(|v| v.as_f64()).unwrap_or(0.0),
        "barcode": barcode,
        "images": images,
        "primary_image": primary,
        "attributes": attributes,
        "complex_attributes": [],
        "dimensions": {
            "length_mm": length_cm * 10.0,
            "width_mm": width_cm * 10.0,
            "height_mm": height_cm * 10.0,
            "weight_g": weight_kg * 1000.0,
        },
        "status": "pending",
    })
}

/// 草稿售价（**卢布**）：`my_price`(CNY) / 汇率；汇率不可用或无定价时回落到
/// `collection_price`(RUB)。提取成纯函数便于单测，且 SKU 子表回落价复用同一口径，
/// 避免「主商品卢布 + SKU 人民币」的 12 倍币种错配。
pub(crate) fn draft_price_rub_with_rate(product: &Value, rub_to_cny_rate: f64) -> f64 {
    let num = |key: &str| product.get(key).and_then(|v| v.as_f64()).unwrap_or(0.0);
    let collection = num("collection_price");
    let my_price = num("my_price");
    if my_price > 0.0 && rub_to_cny_rate > 0.0 {
        let rub = my_price / rub_to_cny_rate;
        return (rub * 100.0).round() / 100.0;
    }
    if my_price > 0.0 {
        // 汇率 0：宁可用市场基准价，也不能算出 0。
        return collection;
    }
    collection
}

/// 型号名称默认值：优先采集到的 `model_name`，其次 Ozon 货号（`sku`）。
///
/// ★ `collected_products.sku` 是 **INTEGER**（如 1432504525），旧实现用
/// `as_str()` 取值，数字一律返回 `None`，导致草稿「型号名称」恒为空
/// （编辑器里只看到 placeholder，误以为已填）。这里同时接受字符串与数字。
pub(crate) fn derive_model_name(product: &Value) -> String {
    for key in ["model_name", "sku"] {
        let s = match product.get(key) {
            Some(Value::String(s)) => s.trim().to_string(),
            Some(Value::Number(n)) => n.to_string(),
            _ => continue,
        };
        if !s.is_empty() {
            return s;
        }
    }
    String::new()
}

/// 类目解析留档：歧义候选要让用户能看见，否则「类目空着」无从下手。
///
/// 安全写入：extra_data 在库里可能是 JSON 字符串，链式 IndexMut 会 panic。
pub(crate) fn attach_category_resolution(draft: &mut Value, res: Option<Value>) {
    let Some(res) = res else { return };
    let mut extra_obj = match draft.get("extra_data") {
        Some(Value::Object(o)) => o.clone(),
        Some(Value::String(s)) => serde_json::from_str::<Map<String, Value>>(s).unwrap_or_default(),
        _ => Map::new(),
    };
    extra_obj.insert("category_resolution".to_string(), res);
    draft["extra_data"] = Value::Object(extra_obj);
}

/// 若采集源提供多 SKU，写入草稿的 SKU 子表。
pub(crate) async fn save_draft_skus(draft_id: i64, product: &Value, pid: i64) {
    let variants = product
        .get("variants")
        .or_else(|| product.get("skus"))
        .cloned()
        .unwrap_or(json!([]));
    let Some(arr) = variants.as_array() else {
        return;
    };
    if arr.is_empty() {
        return;
    }
    // 采集到的商品级尺寸（mm）：Ozon 竞品页通常只给商品级尺寸、不下发每个 SKU 的
    // 独立尺寸，用它作为变体尺寸的默认值，避免编辑器尺寸列全 0（图4「默认加载采集尺寸」）。
    // collected_products 的尺寸列是 length_cm/width_cm/height_cm（厘米），需 ×10 转 mm。
    let dim_mm = |cm_key: &str, mm_key: &str| -> f64 {
        product
            .get(mm_key)
            .and_then(|x| x.as_f64())
            .filter(|v| *v > 0.0)
            .or_else(|| {
                product
                    .get(cm_key)
                    .and_then(|x| x.as_f64())
                    .map(|v| v * 10.0)
            })
            .unwrap_or(0.0)
    };
    let (fb_l, fb_w, fb_h) = (
        dim_mm("length_cm", "length_mm"),
        dim_mm("width_cm", "width_mm"),
        dim_mm("height_cm", "height_mm"),
    );
    let skus: Vec<Value> = arr
        .iter()
        .enumerate()
        .map(|(idx, v)| {
            let num = |key: &str| v.get(key).and_then(|x| x.as_f64()).unwrap_or(0.0);
            // 竞品 PDP 不下发单个变体的价格：缺省时用商品级售价/划线价兜底，
            // 否则 SKU 子表全是 0，编辑器里整列空白。
            // ★ 币种纪律：主草稿 price 是卢布，回落价必须同口径。旧实现直接取
            // `my_price`（人民币），会让 SKU 价格比主商品小 12 倍。
            let fallback_price = product
                .get("price_rub")
                .and_then(|x| x.as_f64())
                .unwrap_or_else(|| {
                    draft_price_rub_with_rate(product, crate::exchange::current_rate())
                });
            let fallback_old = product
                .get("collection_price")
                .and_then(|x| x.as_f64())
                .or_else(|| product.get("old_price").and_then(|x| x.as_f64()))
                .unwrap_or(0.0);
            let price = num("price");
            let old_price = num("old_price");
            json!({
                "sku_name": v.get("sku_name")
                    .or_else(|| v.get("name"))
                    .cloned()
                    .unwrap_or(json!("")),
                "offer_id": v.get("offer_id")
                    .or_else(|| v.get("articul"))
                    .cloned()
                    .unwrap_or(json!("")),
                "barcode": v.get("barcode").cloned().unwrap_or(json!("")),
                "image": v.get("image").cloned().unwrap_or(json!("")),
                "images": v.get("images").cloned().unwrap_or(json!([])),
                "purchase_price": num("purchase_price"),
                "price": if price > 0.0 { price } else { fallback_price },
                "old_price": if old_price > 0.0 { old_price } else { fallback_old },
                "color_name": v.get("color_name").cloned().unwrap_or(json!("")),
                "color": v.get("color").cloned().unwrap_or(json!("")),
                "size": v.get("size").cloned().unwrap_or(json!("")),
                "weight_g": num("weight_g"),
                // 变体尺寸缺省回退到商品级采集尺寸（>0 时优先用变体自有值）。
                "length_mm": if num("length_mm") > 0.0 { num("length_mm") } else { fb_l },
                "width_mm": if num("width_mm") > 0.0 { num("width_mm") } else { fb_w },
                "height_mm": if num("height_mm") > 0.0 { num("height_mm") } else { fb_h },
                "attributes": v.get("attributes").cloned().unwrap_or(json!([])),
                "sort_order": idx as i64,
            })
        })
        .collect();
    if let Err(e) = RusqliteListingDraftSkuRepository::replace_for_draft(draft_id, &skus).await {
        eprintln!("生成草稿 SKU 失败 pid={}: {}", pid, e);
    }
}
