//! `listing_draft_service.rs` 中 `mod attribute_guard_tests` 的测试代码。
//!
//! 从生产文件抽出，避免实现与测试混排；模块内 `use super::*;` 指向原生产模块，
//! 语义与抽出前一致。

use super::*;

/// 提交链路守卫：草稿里 6 条 AI 降级属性（id=-1…-6，其中一条是 `Бренд`），
/// `build_ozon_items` 必须把 `Бренд` 绑成 id=85 保留，其余剥离。
///
/// 这是「属性栏看起来有 6 条、提交必被 Ozon 拒」的根治点。
#[test]
fn test_build_ozon_items_binds_brand_and_strips_unbound() {
    let draft = json!({
        "offer_id": "offer-1-640",
        "name": "шапка",
        "brand": "Ворлд Комфорт",
        "description_category_id": 170548869,
        "type_id": 93325,
        "price": 1000.0,
        "attributes": [
            { "_fallback": true, "_fallback_name": "Тип", "complex_id": 0, "id": -1,
              "values": [{ "value": "Головной убор" }] },
            { "_fallback": true, "_fallback_name": "Категория", "complex_id": 0, "id": -2,
              "values": [{ "value": "Аксессуары" }] },
            { "_fallback": true, "_fallback_name": "Бренд", "complex_id": 0, "id": -3,
              "values": [{ "value": "Ворлд Комфорт" }] },
            { "_fallback": true, "_fallback_name": "Название модели", "complex_id": 0, "id": -4,
              "values": [{ "value": "Ворлд Комфорт" }] },
            { "_fallback": true, "_fallback_name": "Комплектация", "complex_id": 0, "id": -5,
              "values": [{ "value": "головной убор" }] },
            { "_fallback": true, "_fallback_name": "Количество предметов", "complex_id": 0, "id": -6,
              "values": [{ "value": "один" }] }
        ]
    });

    let items = ListingDraftService::build_ozon_items(&draft);
    let attrs = items[0].get("attributes").unwrap().as_array().unwrap();

    // 6 条里只有 Бренд 能绑回真 ID
    assert_eq!(attrs.len(), 1, "只应保留可提交的属性");
    assert_eq!(attrs[0].get("id").unwrap(), &json!(85), "Бренд 必须绑成 85");
    assert_eq!(attrs[0]["values"][0]["value"], "Ворлд Комфорт");
    // 绝不能出现 id<=0
    assert!(
        attrs
            .iter()
            .all(|a| a.get("id").and_then(|v| v.as_i64()).unwrap_or(0) > 0),
        "提交 payload 中不允许出现未绑定属性"
    );
}

/// 草稿没有品牌值、属性全是降级产物时：S1 死锁修复要求注入最小可提交集，
/// 不能让 attributes 空着被 Ozon 拒（旧行为断言空，已随 S1 废弃）。
#[test]
fn test_build_ozon_items_no_brand_gets_minimal_set() {
    let draft = json!({
        "offer_id": "offer-1-641",
        "name": "x",
        "price": 100.0,
        "attributes": [
            { "id": -1, "name": "Тип", "values": [{ "value": "y" }] }
        ]
    });
    let items = ListingDraftService::build_ozon_items(&draft);
    let attrs = items[0].get("attributes").unwrap().as_array().unwrap();
    assert!(
        !attrs.is_empty(),
        "S1：剥离后为空必须注入最小集，不能为空数组"
    );
    let ids: Vec<i64> = attrs
        .iter()
        .map(|a| a["id"].as_i64().unwrap_or(0))
        .collect();
    assert!(ids.contains(&85), "最小集应含品牌 85，实际 {:?}", ids);
    assert!(ids.contains(&4389), "最小集应含原产国 4389，实际 {:?}", ids);
}
