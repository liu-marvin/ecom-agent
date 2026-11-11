//! PDP 深度采集字段解析测试（`extract_ozon_pdp_fields.js` → `PdpFields`）。
//!
//========================================================================
// PDP 深度采集字段解析（extract_ozon_pdp_fields.js → PdpFields）
//========================================================================

use super::*;
use serde_json::{json, Value};

/// 构造一份与探针输出完全一致的 JSON。
fn sample() -> Value {
    json!({
        "ok": true,
        "sku": "1307967622",
        "title": "Носки хлопок 90%",
        "price": {
            "black": 12261.0, "blackCurrency": "RUB",
            "green": 11789.0, "greenCurrency": "RUB",
            "wallet": null, "walletCurrency": "",
            "original": 29789.0, "originalCurrency": "RUB",
            "greenInferred": false, "isAvailable": true
        },
        "seller": { "name": "Челны-Текстиль", "link": "https://www.ozon.ru/seller/x/", "id": 1437687 },
        "stock": { "freeRest": 1741, "text": "1 741 ед осталось" },
        "shippingMode": "rFBS",
        "follow": { "count": 11, "minPrice": 9990.0, "minPriceCurrency": "RUB", "text": "от 9 990 ₽" },
        "sales": {
            "soldCount": 12345.0, "soldSum": 67890123.0, "gmvSum": 89900000.0,
            "avgPrice": 728.0, "views": 456789.0, "sessionCount": 234567.0,
            "convToCart": 12.5, "convToOrder": 3.4, "discount": 15.0,
            "createDate": "15.03.2023", "lunchDate": "20.03.2023"
        },
        "breadcrumbs": [
            { "title": "Одежда", "link": "/category/odezhda-7500/", "categoryId": 7500 }
        ],
        "variants": [
            { "sku": "111", "name": "Черный", "price": 1200.0, "availability": "inStock", "active": true, "aspectValues": { "Цвет": "Черный" } }
        ],
        "variantDimensions": [{ "name": "Цвет", "values": ["Черный"] }],
        "declaredVariantTotal": -1,
        "hashtags": ["носки", "носки_мужские"],
        "rich": { "blocksJson": "{\"content\":[]}", "text": "Описание" },
        "videos": [
            { "url": "https://v-1.ozone.ru/vod/a.mp4", "cover": "https://ir.ozone.ru/cover.jpg" }
        ]
    })
}

/// 完整探针输出应逐字段解析到位（此前这些数据在列表页完全不可得）。
#[test]
fn test_parse_pdp_fields_full() {
    let f = parse_pdp_fields(&sample());
    assert_eq!(f.black_price, Some(12261.0), "黑标价");
    assert_eq!(f.green_price, Some(11789.0), "绿标价");
    assert_eq!(f.original_price, Some(29789.0), "原价");
    assert_eq!(f.black_currency, "RUB");
    assert_eq!(f.green_price_inferred, false);
    assert_eq!(f.is_available, 1, "在售标记为 1");
    assert_eq!(f.wallet_price, None, "钱包价缺失必须是 None，不能是 0");
    assert_eq!(f.seller_name, "Челны-Текстиль");
    assert_eq!(f.seller_id, 1437687);
    assert_eq!(f.available_stock, 1741, "可售库存");
    assert_eq!(f.shipping_mode, "rFBS");
    assert_eq!(f.follow_count, 11);
    assert_eq!(f.follow_min_price, Some(9990.0));
    assert_eq!(f.sold_count, Some(12345.0));
    assert_eq!(f.gmv_sum, Some(89900000.0));
    assert_eq!(f.avg_price, Some(728.0), "均价");
    assert_eq!(f.session_count, Some(234567.0), "会话数");
    assert_eq!(f.conv_to_order, Some(3.4), "下单转化");
    assert_eq!(f.first_list_date, "15.03.2023", "首次上架日期");
    assert_eq!(f.breadcrumbs.len(), 1);
    assert_eq!(f.variants.len(), 1);
    assert_eq!(f.hashtags.len(), 2);
    assert_eq!(f.rich_text, "Описание");
    assert_eq!(f.video_urls.len(), 1);
    assert_eq!(f.video_covers.len(), 1);
    assert_eq!(f.video_covers[0], "https://ir.ozone.ru/cover.jpg");
}

/// 缺失字段必须落为 None / -1，绝不能退化成 0（避免「未采到」被当成「真实 0」）。
#[test]
fn test_parse_pdp_fields_missing_is_not_zero() {
    let f = parse_pdp_fields(&json!({ "ok": true }));
    assert_eq!(f.black_price, None);
    assert_eq!(f.green_price, None);
    assert_eq!(f.wallet_price, None);
    assert_eq!(f.original_price, None);
    assert_eq!(f.is_available, -1, "在售未知 = -1");
    assert_eq!(f.available_stock, -1, "库存未采到 = -1（不是 0）");
    assert_eq!(f.follow_count, -1);
    assert_eq!(f.declared_variant_total, -1);
    assert_eq!(f.sold_count, None);
    assert_eq!(f.avg_price, None);
    assert_eq!(f.session_count, None);
    assert!(f.variants.is_empty());
    assert!(f.hashtags.is_empty());
}

/// 非空 JSON 输入（如探针失败返回值）不应 panic。
#[test]
fn test_parse_pdp_fields_non_object_safe() {
    let f = parse_pdp_fields(&json!("not an object"));
    assert_eq!(f.available_stock, -1);
    assert_eq!(f.black_price, None);
}

/// 视频数组拆分后 url 与 cover 必须同序，避免出现「封面配错视频」。
#[test]
fn test_parse_pdp_fields_video_pairs_keep_order() {
    let v = json!({
        "videos": [
            { "url": "https://a.mp4", "cover": "https://ca.jpg" },
            { "url": "https://b.mp4", "cover": "https://cb.jpg" }
        ]
    });
    let f = parse_pdp_fields(&v);
    assert_eq!(
        f.video_urls,
        vec!["https://a.mp4".to_string(), "https://b.mp4".to_string()]
    );
    assert_eq!(
        f.video_covers,
        vec!["https://ca.jpg".to_string(), "https://cb.jpg".to_string()]
    );
}

/// 回写到 RawOzonItem：只补缺失字段，不覆盖已有真实值。
#[test]
fn test_apply_pdp_fields_does_not_overwrite_existing() {
    let mut item = RawOzonItem::default();
    item.price = 999.0;
    item.old_price = 1000.0;
    item.shipping_mode = "FBO".to_string();
    apply_pdp_fields(&mut item, &sample());
    assert_eq!(item.price, 12261.0, "PDP 黑标价比列表页现价更权威，应覆盖");
    assert_eq!(item.old_price, 1000.0, "已有划线价不应被覆盖");
    assert_eq!(item.shipping_mode, "FBO", "已有发货模式不应被覆盖");
    assert!(item.pdp.is_some(), "PDP 结果应挂到 item.pdp");
    assert_eq!(item.pdp.as_ref().unwrap().available_stock, 1741);
}

// ==================== R3 多 SKU / 平台详情 ====================

/// 代表性 Ozon PDP 变体数组（形状对齐 `extract_ozon_pdp_fields.js` 的 variants[] 产出）。
fn ozon_variants_sample() -> Value {
    json!([
      {
        "sku": "123456789",
        "name": "",
        "price": 1990.0,
        "originalPrice": 2500.0,
        "coverImage": "https://cdn.ozon.ru/a.png",
        "images": ["https://cdn.ozon.ru/a.png", "https://cdn.ozon.ru/b.png"],
        "availability": "IN_STOCK",
        "active": true,
        "link": "/product/x-123/",
        "aspectValues": { "Цвет": "Красный", "Размер": "M", "Материал": "Хлопок" }
      },
      {
        "sku": "987654321",
        "name": "Синий XL",
        "price": 2100.0,
        "coverImage": "https://cdn.ozon.ru/c.png",
        "aspectValues": { "Цвет": "Синий" },
        "active": false
      }
    ])
}

#[test]
fn test_parse_ozon_variants_extracts_each_sku() {
    let arr = ozon_variants_sample();
    let skus = parse_ozon_variants(arr.as_array().unwrap());
    assert_eq!(skus.len(), 2, "两个变体都应解析出 SKU");

    let a = &skus[0];
    assert_eq!(a.sku_id, "123456789");
    assert_eq!(a.price, 1990.0);
    assert_eq!(a.old_price, 2500.0);
    assert_eq!(a.image, "https://cdn.ozon.ru/a.png");
    assert_eq!(a.images.len(), 2);
    assert_eq!(a.color, "Красный", "俄文维度应映射为 color");
    assert_eq!(a.color_name, "Красный");
    assert_eq!(a.size, "M", "俄文维度应映射为 size");
    // name 为空时用维度值拼接，保证可读。
    assert_eq!(a.sku_name, "Красный / M / Хлопок");
    // 未单独建模的维度保留进 attributes（颜色/尺码已提取，不再重复）。
    assert_eq!(
        a.attributes.get("Материал").and_then(|x| x.as_str()),
        Some("Хлопок")
    );
    assert!(a.attributes.get("Цвет").is_none());

    let b = &skus[1];
    assert_eq!(b.sku_id, "987654321");
    assert_eq!(b.sku_name, "Синий XL", "name 字段优先");
    assert_eq!(b.color, "Синий");
    assert_eq!(b.size, "", "未提供尺码维度应为空串");
    assert_eq!(b.stock, 0, "active=false 视为不可售");
    assert_eq!(a.stock, -1, "active=true 但无量化库存时记 -1（未采到）");
}

#[test]
fn test_parse_ozon_variants_skips_without_sku() {
    let v = json!([
        { "name": "无 SKU", "price": 10.0 },
        { "sku": "", "price": 20.0 },
        { "sku": "ok-1", "price": 30.0 }
    ]);
    let skus = parse_ozon_variants(v.as_array().unwrap());
    assert_eq!(skus.len(), 1, "缺 sku / 空 sku 的变体应被跳过");
    assert_eq!(skus[0].sku_id, "ok-1");
}

#[test]
fn test_parse_ozon_variants_numeric_sku_and_empty() {
    let v = json!([{ "sku": 12345, "price": 9.0 }]);
    let skus = parse_ozon_variants(v.as_array().unwrap());
    assert_eq!(skus.len(), 1, "数字 sku 应转成字符串");
    assert_eq!(skus[0].sku_id, "12345");

    let empty: Vec<Value> = vec![];
    assert!(parse_ozon_variants(&empty).is_empty(), "空输入应返回空");
    assert!(
        parse_ozon_variants(&[json!("not an object")]).is_empty(),
        "非对象元素应安全跳过"
    );
}

#[test]
fn test_build_ozon_listing_detail_maps_platform_fields() {
    let f = parse_pdp_fields(&sample());
    let d = build_ozon_listing_detail(&f);
    assert_eq!(d.platform, "ozon", "详情按平台挂接");
    assert_eq!(
        d.data.get("seller_name").and_then(|x| x.as_str()),
        Some(f.seller_name.as_str())
    );
    assert_eq!(
        d.data.get("available_stock").and_then(|x| x.as_i64()),
        Some(f.available_stock)
    );
    assert!(
        d.data.get("breadcrumbs").is_some(),
        "面包屑应进入 data，不再占用宽表列"
    );
    // raw 兜底：完整 PdpFields 可 round-trip，不丢字段。
    let raw_stock = d.raw.get("available_stock").and_then(|x| x.as_i64());
    assert_eq!(raw_stock, Some(f.available_stock));
}

#[test]
fn test_apply_pdp_fields_populates_skus_from_variants() {
    let mut item = RawOzonItem::default();
    assert!(item.skus.is_empty(), "初始应无 SKU");
    let mut v = sample();
    v["variants"] = ozon_variants_sample();
    apply_pdp_fields(&mut item, &v);
    assert_eq!(item.skus.len(), 2, "PDP 变体应落成结构化 SKU");
    assert_eq!(item.skus[0].sku_id, "123456789");
    assert_eq!(item.skus[0].price, 1990.0);
}
