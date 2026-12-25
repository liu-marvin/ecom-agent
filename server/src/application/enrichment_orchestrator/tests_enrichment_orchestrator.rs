//! `enrichment_orchestrator.rs` 中 `mod tests` 的测试代码。
//!
//! 从生产文件抽出，避免实现与测试混排；模块内 `use super::*;` 指向原生产模块，
//! 语义与抽出前一致。

use super::classify_error;
use super::parse_reviews;
use super::EnrichmentOrchestrator;
use super::CHARACTERISTIC_RULES;
use serde_json::json;

/// 可重试原因：timeout / network / intercept / empty 都应为 true。
#[test]
fn test_classify_error_retryable_reasons() {
    for reason in ["timeout", "network", "intercept", "empty"] {
        assert!(
            classify_error(reason),
            "reason '{}' 应可重试（classify_error -> true）",
            reason
        );
    }
}

/// 不可重试原因：structure（DOM 全不匹配）及未知/空原因应为 false。
#[test]
fn test_classify_error_non_retryable_reasons() {
    assert!(
        !classify_error("structure"),
        "structure 不可重试（classify_error -> false）"
    );
    assert!(!classify_error("unknown"), "未知原因不可重试");
    assert!(!classify_error(""), "空原因不可重试");
}

/// parse_reviews 仅保留 rating∈{1,2,5}，且正确分流 positive / negative bucket。
#[test]
fn test_parse_reviews_filters_ratings_and_buckets() {
    let v = json!({ "reviews": [
        {"rating": 5, "content": "good", "time": "2024-01-01", "nickname": "a", "video_url": ""},
        {"rating": 4, "content": "meh", "time": "", "nickname": "b", "video_url": ""},
        {"rating": 3, "content": "ok", "time": "", "nickname": "c", "video_url": ""},
        {"rating": 2, "content": "bad", "time": "", "nickname": "d", "video_url": ""},
        {"rating": 1, "content": "worst", "time": "", "nickname": "e", "video_url": ""},
        {"rating": 0, "content": "none", "time": "", "nickname": "f", "video_url": ""},
    ]});
    let out = parse_reviews(&v);
    let ratings: Vec<i32> = out.iter().map(|r| r.rating).collect();
    assert!(ratings.contains(&5), "5 星应保留");
    assert!(ratings.contains(&2), "2 星应保留");
    assert!(ratings.contains(&1), "1 星应保留");
    assert!(!ratings.contains(&4), "4 星应排除");
    assert!(!ratings.contains(&3), "3 星应排除");
    assert!(!ratings.contains(&0), "0 星（未识别）应排除");
    assert!(
        out.iter().any(|r| r.bucket == "positive" && r.rating == 5),
        "5 星进 positive"
    );
    assert!(
        out.iter().any(|r| r.bucket == "negative" && r.rating == 2),
        "2 星进 negative"
    );
    assert!(
        out.iter().any(|r| r.bucket == "negative" && r.rating == 1),
        "1 星进 negative"
    );
    // 字段映射
    let good = out.iter().find(|r| r.rating == 5).unwrap();
    assert_eq!(good.content, "good");
    assert_eq!(good.review_time, "2024-01-01");
    assert_eq!(good.nickname, "a");
}

/// parse_reviews 每个 bucket（positive/negative）最多 10 条。
#[test]
fn test_parse_reviews_caps_per_bucket() {
    let mut arr: Vec<serde_json::Value> = Vec::new();
    for i in 0..15 {
        arr.push(json!({"rating": 5, "content": format!("p{}", i), "time": "", "nickname": "", "video_url": ""}));
    }
    for i in 0..15 {
        arr.push(json!({"rating": 1, "content": format!("n{}", i), "time": "", "nickname": "", "video_url": ""}));
    }
    let v = json!({ "reviews": arr });
    let out = parse_reviews(&v);
    assert_eq!(
        out.iter().filter(|r| r.rating == 5).count(),
        10,
        "positive 上限 10"
    );
    assert_eq!(
        out.iter().filter(|r| r.rating == 1).count(),
        10,
        "negative 上限 10"
    );
}

/// parse_reviews 字段缺失时安全回退为空串，不 panic。
#[test]
fn test_parse_reviews_missing_fields_default() {
    let v = json!({ "reviews": [ { "rating": 5 } ] });
    let out = parse_reviews(&v);
    assert_eq!(out.len(), 1);
    assert_eq!(out[0].content, "");
    assert_eq!(out[0].nickname, "");
    assert_eq!(out[0].video_url, "");
    assert_eq!(out[0].review_time, "");
    assert_eq!(out[0].bucket, "positive");
}

/// parse_reviews 对空 / 缺失 / 非数组 reviews 返回空。
#[test]
fn test_parse_reviews_empty_and_invalid() {
    assert!(parse_reviews(&json!({})).is_empty(), "无 reviews 键 -> 空");
    assert!(
        parse_reviews(&json!({"reviews": []})).is_empty(),
        "空数组 -> 空"
    );
    assert!(
        parse_reviews(&json!({"reviews": "not-array"})).is_empty(),
        "非数组 reviews -> 空"
    );
}

/// composer API URL 构建：内层 Ozon URL 需被 form_urlencoded，避免破坏外层 query。
#[test]
fn test_build_composer_api_url_encodes_inner_url() {
    let ozon = "https://www.ozon.ru/product/foo-3570442891/?at=abc&sh=xyz";
    let api = EnrichmentOrchestrator::build_composer_api_url(ozon);
    assert!(
        api.starts_with("https://www.ozon.ru/api/composer-api.bx/page/json/v2?url=https%3A%2F%2F"),
        "应正确编码内层 URL 协议和斜杠: {}",
        api
    );
    assert!(
        !api.contains("?at=abc&sh=xyz"),
        "内层 query 参数不应裸露在外层 URL 中: {}",
        api
    );
    assert!(api.contains("at%3Dabc"), "at 参数应被编码: {}", api);
}

/// composer_request_headers：修复点——不得携带 Accept-Encoding（交由 reqwest 自动解压），
/// Referer 用真实商品页 URL，且浏览器 fetch 头齐全。
#[test]
fn test_composer_request_headers_no_manual_accept_encoding_and_referer() {
    use reqwest::header::{ACCEPT_ENCODING, ORIGIN, REFERER, USER_AGENT};

    let product_url = "https://www.ozon.ru/product/foo-3570442891/";
    let h = EnrichmentOrchestrator::composer_request_headers(product_url);

    // 关键修复：不能手动设置 Accept-Encoding，否则 reqwest 不会自动解压（表现为二进制乱码）。
    assert!(
        h.get(ACCEPT_ENCODING).is_none(),
        "composer_request_headers 不应设置 Accept-Encoding（交给 reqwest 自动解压）"
    );
    // Referer 必须是真实商品页
    assert_eq!(
        h.get(REFERER).map(|v| v.to_str().unwrap_or("")),
        Some(product_url),
        "Referer 应使用真实商品页 URL"
    );
    assert!(
        h.get(USER_AGENT)
            .map(|v| v.to_str().unwrap_or(""))
            .unwrap_or("")
            .contains("Chrome/150"),
        "User-Agent 应为 Chrome 150"
    );
    assert_eq!(
        h.get(ORIGIN).map(|v| v.to_str().unwrap_or("")),
        Some("https://www.ozon.ru"),
        "Origin 应为 ozon.ru"
    );
    // sec-fetch-* 头齐全，模拟浏览器 fetch
    assert_eq!(
        h.get("sec-fetch-site").map(|v| v.to_str().unwrap_or("")),
        Some("same-origin")
    );
    assert_eq!(
        h.get("sec-fetch-mode").map(|v| v.to_str().unwrap_or("")),
        Some("cors")
    );
    assert_eq!(
        h.get("sec-fetch-dest").map(|v| v.to_str().unwrap_or("")),
        Some("empty")
    );
}

/// 空 Referer（热身场景）应回退到首页。
#[test]
fn test_composer_request_headers_empty_referer_falls_back_to_home() {
    use reqwest::header::REFERER;
    let h = EnrichmentOrchestrator::composer_request_headers("");
    assert_eq!(
        h.get(REFERER).map(|v| v.to_str().unwrap_or("")),
        Some("https://www.ozon.ru/"),
        "空 Referer 应回退到首页"
    );
}

/// 从 composer states 中提取商品主图 URL。
#[test]
fn test_extract_composer_images() {
    let v = json!({
        "states": {
            "gallery-1": {
                "images": [
                    {"src": "https://img1.jpg", "url": "https://img1-ignore.jpg"},
                    {"src": "https://img2.jpg"}
                ]
            },
            "other": {"foo": "bar"}
        }
    });
    let imgs = EnrichmentOrchestrator::extract_composer_images(&v);
    assert_eq!(imgs, vec!["https://img1.jpg", "https://img2.jpg"]);
}

/// 从 composer states 中提取商品描述。
#[test]
fn test_extract_composer_description() {
    let v = json!({
        "states": {
            "desc-1": {"description": "<p>Product desc</p>"},
            "other": {"foo": "bar"}
        }
    });
    let desc = EnrichmentOrchestrator::extract_composer_description(&v);
    assert_eq!(desc, "<p>Product desc</p>");
}

/// 从 composer states 中提取评论列表并应用 bucket 上限。
#[test]
fn test_extract_composer_reviews() {
    let v = json!({
        "states": {
            "reviews-1": {
                "reviews": [
                    {"rating": 5, "content": "good", "time": "2024-01-01", "nickname": "a"},
                    {"rating": 4, "content": "filtered", "time": "", "nickname": "b"},
                    {"rating": 1, "content": "bad", "time": "2024-01-02", "nickname": "c"}
                ]
            }
        }
    });
    let reviews = EnrichmentOrchestrator::extract_composer_reviews(&v);
    assert_eq!(reviews.len(), 2);
    assert!(reviews.iter().any(|r| r.rating == 5 && r.content == "good"));
    assert!(reviews.iter().any(|r| r.rating == 1 && r.content == "bad"));
    assert!(!reviews.iter().any(|r| r.rating == 4));
}

/// 规则表自检：target 不重复、每条至少一个 key，条数与重构前的 if-else 链一致。
#[test]
fn test_characteristic_rules_are_sane() {
    let mut seen = std::collections::HashSet::new();
    for rule in CHARACTERISTIC_RULES {
        assert!(!rule.keys.is_empty(), "规则 {} 没有 key", rule.target);
        assert!(seen.insert(rule.target), "target 重复: {}", rule.target);
    }
    assert_eq!(seen.len(), 18, "规则条数应与原 if-else 链一致");
}

/// 文本类字段：命中即原样写入字符串。
#[test]
fn test_map_characteristics_text_passthrough() {
    let m = EnrichmentOrchestrator::map_characteristics(&json!({
        "Гарантия": "12 месяцев",
        "Материал": "нержавеющая сталь",
        "Страна-изготовитель": "Китай",
    }));
    assert_eq!(m["warranty_period"], json!("12 месяцев"));
    assert_eq!(m["material"], json!("нержавеющая сталь"));
    assert_eq!(m["country_of_origin"], json!("Китай"));
    assert!(m.get("raw").is_none(), "全部命中时不应产生 raw");
}

/// 未识别的 key 收进 raw 子对象，已识别的仍正常写入。
#[test]
fn test_map_characteristics_keeps_unknown_in_raw() {
    let m = EnrichmentOrchestrator::map_characteristics(&json!({
        "Материал": "сталь",
        "Прочее xyz": "abc",
    }));
    assert_eq!(m["material"], json!("сталь"));
    assert_eq!(m["raw"]["Прочее xyz"], json!("abc"));
}

/// 布尔归一化：是 / 否 / 无法判定时保留原文。
#[test]
fn test_map_characteristics_uv_bool() {
    let yes = EnrichmentOrchestrator::map_characteristics(&json!({ "УФ": "да" }));
    assert_eq!(yes["uv_feature"], json!("是"));
    let no = EnrichmentOrchestrator::map_characteristics(&json!({ "УФ": "нет" }));
    assert_eq!(no["uv_feature"], json!("否"));
    let other = EnrichmentOrchestrator::map_characteristics(&json!({ "УФ": "частично" }));
    assert_eq!(other["uv_feature"], json!("частично"));
}

/// 非对象输入退化为空映射，不 panic。
#[test]
fn test_map_characteristics_non_object_input() {
    assert_eq!(
        EnrichmentOrchestrator::map_characteristics(&json!(null)),
        json!({})
    );
    assert_eq!(
        EnrichmentOrchestrator::map_characteristics(&json!([1, 2])),
        json!({})
    );
}

/// 商业字段：widgetStates 的 webBestSeller/webPrice（实测结构，SKU 3740778074）。
/// 值是字符串化 JSON；count 是字符串，最低价在 textRs 第一个含数字的 content。
#[test]
fn test_extract_composer_commercial_real_shape() {
    let v = json!({
        "widgetStates": {
            "webBestSeller-4993840-default-1": "{\"textRs\":[{\"type\":\"textGray\",\"content\":\"Есть дешевле или быстрее\"},{\"type\":\"newLine\"},{\"type\":\"textMediumBold\",\"content\":\"от 534 ₽\"}],\"count\":\"290\",\"modalLink\":\"/modal/otherOffersFromSellers?product_id=3740778074&sort=price\"}",
            "webPrice-3121879-default-1": "{\"isAvailable\":true,\"cardPrice\":\"1 242 ₽\",\"price\":\"1 381 ₽\",\"showOriginalPrice\":true}",
            "webCurrentSeller-7772769-default-1": "{\"header\":{\"title\":{\"text\":\"Магазин\"}}}"
        }
    });
    let c = EnrichmentOrchestrator::extract_composer_commercial(&v);
    assert_eq!(c.follow_count, 290, "跟卖人数必须解析自 count 字符串");
    assert_eq!(
        c.follow_min_price,
        Some(534.0),
        "跟卖最低价取 textRs 第一个含数字的 content"
    );
    assert_eq!(c.follow_currency, "RUB");
    assert_eq!(
        c.green_price,
        Some(1242.0),
        "cardPrice → 绿价（千分位空格剔除）"
    );
    assert_eq!(c.black_price, Some(1381.0), "price → 黑价");
    assert_eq!(c.price_currency, "RUB");
    assert!(!c.is_empty());
}

/// count 兼容数字类型；textRs 元素兼容纯字符串；老响应落在 states 也要能解析。
#[test]
fn test_extract_composer_commercial_variants() {
    let v = json!({
        "states": {
            "webBestSeller-1": {"count": 278, "textRs": ["Есть дешевле", "от 1 242 ₽"]},
            "webPrice-2": {"cardPrice": "12,97 ¥", "price": "15,55 ¥"}
        }
    });
    let c = EnrichmentOrchestrator::extract_composer_commercial(&v);
    assert_eq!(c.follow_count, 278);
    assert_eq!(c.follow_min_price, Some(1242.0));
    assert_eq!(c.green_price, Some(12.97), "逗号小数必须按小数点解析");
    assert_eq!(c.black_price, Some(15.55));
    assert_eq!(c.price_currency, "CNY");
}

/// 无商业 widget / 空响应：follow_count 保持 -1 哨兵，is_empty 为真，绝不误写 0。
#[test]
fn test_extract_composer_commercial_empty() {
    let c = EnrichmentOrchestrator::extract_composer_commercial(
        &json!({"widgetStates": {"header-1": "{}"}}),
    );
    assert_eq!(c.follow_count, -1);
    assert!(c.follow_min_price.is_none());
    assert!(c.is_empty());
    let c2 = EnrichmentOrchestrator::extract_composer_commercial(&json!({}));
    assert!(c2.is_empty());
}

// ————— 跟卖报价分布（webSellerList）解析 —————

/// 实测弹层结构：`widgetStates["webSellerList-*"]` 值可能是字符串化 JSON，
/// `sellers[].price.cardPrice.price` 是带币种符号的文本，`advantages[].iconKey`
/// 用 iconOrderPlane / iconOrderCar 区分跨境直邮与本地仓。
#[test]
fn test_extract_seller_offers_stringified_widget() {
    use crate::application::offer_stats::DeliveryScope;

    let state = json!({
        "sellers": [
            {"name": "跨境 A", "price": {"cardPrice": {"price": "534 ₽"}},
             "advantages": [{"iconKey": "iconOrderPlane",
                             "contentRs": {"headRs": [{"content": "12 ноября"}]}}]},
            {"name": "本地 B", "price": {"cardPrice": {"price": "1 242 ₽"}},
             "advantages": [{"iconKey": "iconOrderCar"}]},
            {"name": "无图标 C", "price": {"cardPrice": {"price": "601,5 ₽"}},
             "advantages": []},
            {"name": "坏数据", "price": {"cardPrice": {"price": "—"}}}
        ]
    });
    let v = json!({
        "widgetStates": {
            "webSellerList-42-default": serde_json::to_string(&state).unwrap(),
            "webPrice-0-default": "{}"
        }
    });
    let (offers, currency) = EnrichmentOrchestrator::extract_seller_offers(&v);
    assert_eq!(currency, "RUB");
    assert_eq!(offers.len(), 3, "无有效价格的卖家应被丢弃");
    assert_eq!(offers[0].price, 534.0);
    assert_eq!(offers[0].scope, DeliveryScope::CrossBorder);
    assert_eq!(offers[0].seller, "跨境 A");
    assert!(offers[0].delivery.contains("12 ноября"));
    assert_eq!(offers[1].price, 1242.0);
    assert_eq!(offers[1].scope, DeliveryScope::Local);
    assert_eq!(offers[2].scope, DeliveryScope::Unknown);
    assert!((offers[2].price - 601.5).abs() < 1e-9, "逗号小数位");
}

/// 对象形态（非字符串化）+ 数字价格 + 重复卖家去重。
#[test]
fn test_extract_seller_offers_object_and_dedupe() {
    let v = json!({
        "states": {
            "webSellerList-1": {
                "list": {
                    "sellers": [
                        {"name": "A", "price": {"cardPrice": {"price": 700}},
                         "delivery": {"iconKey": "iconOrderPlane"}},
                        {"name": "A", "price": {"cardPrice": {"price": 700}},
                         "delivery": {"iconKey": "iconOrderPlane"}},
                        {"name": "B", "price": {"cardPrice": {"price": 800}},
                         "delivery": {"iconKey": "iconOrderCar"}}
                    ]
                }
            }
        }
    });
    let (offers, _) = EnrichmentOrchestrator::extract_seller_offers(&v);
    assert_eq!(offers.len(), 2, "同一价格+卖家+分类只算一次");
    assert_eq!(offers[0].price, 700.0);
    assert_eq!(offers[1].price, 800.0);
}

/// 没有 webSellerList widget 时返回空，调用方会走详情页探针兜底。
#[test]
fn test_extract_seller_offers_empty_when_missing() {
    let (offers, currency) =
        EnrichmentOrchestrator::extract_seller_offers(&json!({"widgetStates": {"header": "{}"}}));
    assert!(offers.is_empty());
    assert!(currency.is_empty());
}

/// 弹层端点 URL 必须把内层 query 完整编码（否则 `&sort=price` 会变成外层参数）。
#[test]
fn test_build_seller_offers_api_url_encodes_inner_query() {
    let u = EnrichmentOrchestrator::build_seller_offers_api_url(3740778074);
    assert!(u.starts_with("https://www.ozon.ru/api/composer-api.bx/page/json/v2?url="));
    assert!(u.contains("otherOffersFromSellers"), "{}", u);
    assert!(u.contains("3740778074"), "{}", u);
    assert!(!u.contains("&sort=price"), "内层 & 必须被编码: {}", u);
}
