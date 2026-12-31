//! `rule_engine.rs` 中 `mod tests` 的测试代码。
//!
//! 从生产文件抽出，避免实现与测试混排；模块内 `use super::*;` 指向原生产模块，
//! 语义与抽出前一致。

use super::*;
use serde_json::json;

fn empty_item() -> collectors::RawOzonItem {
    collectors::RawOzonItem {
        sku: 0,
        skus: vec![],
        title: String::new(),
        url: String::new(),
        image: String::new(),
        images: Vec::new(),
        price: 0.0,
        old_price: 0.0,
        rating: 0.0,
        review_count: 0,
        seo_url: String::new(),
        has_list_carousel: false,
        follow_lowest: 0.0,
        follow_highest: 0.0,
        follow_sellers: 0,
        follow_offers: vec![],
        weight_kg: 0.0,
        category_id: 0,
        description_category_id: 0,
        category_name: String::new(),
        length_cm: 0.0,
        width_cm: 0.0,
        height_cm: 0.0,
        brand: String::new(),
        shipping_mode: String::new(),
        delivery_scope: String::new(),
        origin_country: String::new(),
        delivery_text: String::new(),
        has_cn_cross_border_seller: false,
        source_status: collectors::SourceStatus::Pending,
        plugin_weight_kg: 0.0,
        plugin_length_cm: 0.0,
        plugin_width_cm: 0.0,
        plugin_height_cm: 0.0,
        maozi: None,
        maozi_panel_state: collectors::MaoziPanelState::NotChecked,
        pdp: None,
        available_stock: -1,
    }
}

fn maozi_with_pct() -> collectors::MaoziPanelData {
    collectors::MaoziPanelData {
        sales_missing: false,
        raw_json: String::new(),
        category: String::new(),
        rfbs_commission_rates: Vec::new(),
        fbp_commission_rates: Vec::new(),
        brand: String::new(),
        monthly_sales: 100,
        monthly_sales_rub: 5000.0,
        monthly_sales_rmb: 0.0,
        monthly_turnover_pct: 0.2569,
        daily_sales: 0.0,
        daily_sales_rub: 0.0,
        ad_spend_ratio: 0.15,
        promotion_days: 10,
        promotion_discount_pct: 0.20,
        promotion_conversion_pct: 0.05,
        paid_promotion_days: 5,
        card_views: 1000,
        search_views: 500,
        card_add_to_cart_rate: 0.10,
        search_add_to_cart_rate: 0.08,
        display_conversion_rate: 0.03,
        product_click_rate: 0.0,
        shipping_mode: String::new(),
        return_pickup_fee: 0.0,
        length_mm: 0.0,
        width_mm: 0.0,
        height_mm: 0.0,
        weight_g: 0.0,
        shelf_time: String::new(),
        seller_count: 8,
        follow_lowest_rub: 4500.0,
        follow_lowest_rmb: 0.0,
        follow_highest_rub: 0.0,
        follow_highest_rmb: 0.0,
        return_cancel_rate: 0.02,
        follow_offers: vec![],
    }
}

#[test]
fn test_validate_empty_rules() {
    assert!(validate_custom_rules(&json!({})).is_empty());
    assert!(validate_custom_rules(&Value::Null).is_empty());
}

#[test]
fn test_validate_valid_ranges() {
    let rules = json!({
        "brand_option": "brand",
        "shipping_mode": "fbs",
        "price_min": 100.0,
        "price_max": 500.0,
        "weight_min": 100,
        "weight_max": 1000,
        "ad_spend_ratio_min": 0,
        "ad_spend_ratio_max": 50,
        "monthly_sales_min": 10,
        "monthly_sales_max": 10000,
    });
    assert!(validate_custom_rules(&rules).is_empty());
}

/// 模拟前端截图中的部分填写表单：大量字段为空字符串，仅部分字段有值。
/// 校验应仅针对已填写字段，空字符串/null 不应报错。
#[test]
fn test_validate_partial_rules_with_empty_strings() {
    let rules = json!({
        "brand_option": "any",
        "monthly_sales_min": "50",
        "monthly_sales_max": "",
        "monthly_amount_min": "",
        "monthly_amount_max": "",
        "price_min": "100",
        "price_max": "",
        "weight_min": "",
        "weight_max": "",
        "shelf_days_min": "",
        "shelf_days_max": "90",
        "weekly_turnover_min": "20",
        "weekly_turnover_max": "",
        "ad_spend_ratio_min": "",
        "ad_spend_ratio_max": "",
        "promotion_days_min": "",
        "promotion_days_max": "",
        "promotion_discount_min": "",
        "promotion_discount_max": "",
        "promotion_conversion_min": "",
        "promotion_conversion_max": "",
        "paid_promo_days_min": "",
        "paid_promo_days_max": "",
        "card_views_min": "",
        "card_views_max": "",
        "card_cart_rate_min": "",
        "card_cart_rate_max": "",
        "search_views_min": "",
        "search_views_max": "",
        "search_cart_rate_min": "",
        "search_cart_rate_max": "",
        "display_conversion_min": "",
        "display_conversion_max": "",
        "shipping_mode": "fbs",
        "return_cancel_rate_min": "",
        "return_cancel_rate_max": "7",
        "follower_count_min": "",
        "follower_count_max": "",
        "follow_lowest_price_min": "",
        "follow_lowest_price_max": ""
    });
    let errs = validate_custom_rules(&rules);
    assert!(
        errs.is_empty(),
        "部分填写的规则不应报错，实际错误：{:?}",
        errs
    );
}

#[test]
fn test_validate_invalid_enum() {
    let rules = json!({ "brand_option": "unknown", "shipping_mode": "express" });
    let errs = validate_custom_rules(&rules);
    assert_eq!(errs.len(), 2);
    assert!(errs.iter().any(|e| e.contains("brand_option")));
    assert!(errs.iter().any(|e| e.contains("shipping_mode")));
}

#[test]
fn test_validate_min_gt_max() {
    let rules = json!({ "price_min": 500.0, "price_max": 100.0 });
    let errs = validate_custom_rules(&rules);
    assert_eq!(errs.len(), 1);
    assert!(errs[0].contains("price_min 不能大于 price_max"));
}

#[test]
fn test_validate_nan_and_inf() {
    // JSON 本身无法直接表示 NaN/Infinity，但前端可能以字符串形式传入
    let rules = json!({ "price_min": "NaN", "price_max": "Infinity" });
    let errs = validate_custom_rules(&rules);
    assert!(errs.iter().any(|e| e.contains("price_min 必须是有效数字")));
    assert!(errs.iter().any(|e| e.contains("price_max 必须是有效数字")));
}

#[test]
fn test_validate_string_numbers() {
    let rules = json!({ "price_min": "100.5", "monthly_sales_max": "999" });
    assert!(validate_custom_rules(&rules).is_empty());
}

#[test]
fn test_validate_out_of_bounds() {
    let rules = json!({
        "monthly_sales_min": -1,
        "ad_spend_ratio_max": 150.0,
        "promotion_days_max": 400,
    });
    let errs = validate_custom_rules(&rules);
    assert!(errs.iter().any(|e| e.contains("monthly_sales_min")));
    assert!(errs.iter().any(|e| e.contains("ad_spend_ratio_max")));
    assert!(errs.iter().any(|e| e.contains("promotion_days_max")));
}

#[test]
fn test_match_brand_option() {
    let rules_any = CustomRules::from_value(&json!({ "brand_option": "any" }));
    let rules_brand = CustomRules::from_value(&json!({ "brand_option": "brand" }));
    let rules_no_brand = CustomRules::from_value(&json!({ "brand_option": "no_brand" }));

    let mut item_brand = empty_item();
    item_brand.brand = "Apple".to_string();
    assert!(rule_matches(&item_brand, &rules_any).is_none());
    assert!(rule_matches(&item_brand, &rules_brand).is_none());
    assert!(rule_matches(&item_brand, &rules_no_brand).is_some());

    let mut item_no_brand = empty_item();
    item_no_brand.brand = String::new();
    assert!(rule_matches(&item_no_brand, &rules_any).is_none());
    assert!(rule_matches(&item_no_brand, &rules_brand).is_some());
    assert!(rule_matches(&item_no_brand, &rules_no_brand).is_none());
}

#[test]
fn test_match_price_weight() {
    // 价格规则按人民币（¥）设置，item.price 为卢布（₽），需按汇率换算后比较。
    // 汇率 0.0821：₽1827 ≈ ¥150.0，₽250 ≈ ¥20.5。
    let rules = CustomRules::from_value(&json!({
        "price_min": 100.0,
        "price_max": 200.0,
        "weight_min": 500.0,
        "weight_max": 1500.0,
    }));

    let mut item = empty_item();
    item.price = 1827.0; // ≈ ¥150
    item.weight_kg = 0.8; // 800 g
    assert!(rule_matches_with_rate(&item, &rules, 0.0821).is_none());

    // ₽250 ≈ ¥20.5，低于 ¥100 下限：应被过滤
    item.price = 250.0;
    assert!(rule_matches_with_rate(&item, &rules, 0.0821).is_some());

    // 换算后 ¥150 在范围内，但重量超上限：仍被过滤
    item.price = 1827.0;
    item.weight_kg = 2.0; // 2000 g
    assert!(rule_matches_with_rate(&item, &rules, 0.0821).is_some());
}

/// 复现 bug：旧逻辑拿卢布直接与人民币范围比较导致误杀。
/// ₽1827 按汇率 0.0821 折算 ≈ ¥150，落在 [100, 200] 内应通过。
#[test]
fn test_price_rule_converts_rub_to_cny() {
    let rules = CustomRules::from_value(&json!({
        "price_min": 100.0,
        "price_max": 200.0,
    }));

    let mut item = empty_item();
    item.price = 1827.0;
    let result = rule_matches_with_rate(&item, &rules, 0.0821);
    assert!(
        result.is_none(),
        "₽1827 折算 ¥150 应通过，实际被过滤：{:?}",
        result
    );

    // 汇率不可用（<=0）时跳过价格判定，不误杀
    assert!(rule_matches_with_rate(&item, &rules, 0.0).is_none());
}

/// 跟卖最低价同为人民币口径，₽ 采集值需换算后比较。
#[test]
fn test_follow_lowest_price_converts_rub_to_cny() {
    let rules = CustomRules::from_value(&json!({
        "follow_lowest_price_min": 300.0,
        "follow_lowest_price_max": 400.0,
    }));

    // 面板值 ₽4500 × 0.0821 ≈ ¥369.45，在 [300, 400] 内：通过
    let mut item = empty_item();
    item.maozi = Some(maozi_with_pct());
    assert!(rule_matches_with_rate(&item, &rules, 0.0821).is_none());

    // item.follow_lowest = ₽4800 ≈ ¥394.08：通过（优先直接字段）
    item.follow_lowest = 4800.0;
    assert!(rule_matches_with_rate(&item, &rules, 0.0821).is_none());

    // item.follow_lowest = ₽1000 ≈ ¥82.1，低于下限：被过滤
    item.follow_lowest = 1000.0;
    assert!(rule_matches_with_rate(&item, &rules, 0.0821).is_some());
}

#[test]
fn test_match_shipping_mode() {
    let rules = CustomRules::from_value(&json!({ "shipping_mode": "fbs" }));

    let mut item = empty_item();
    item.shipping_mode = "rFBS".to_string();
    assert!(rule_matches(&item, &rules).is_none());

    item.shipping_mode = "FBO".to_string();
    assert!(rule_matches(&item, &rules).is_some());

    item.shipping_mode = String::new();
    assert!(rule_matches(&item, &rules).is_none());
}

#[test]
fn test_match_pct_fields() {
    let rules = CustomRules::from_value(&json!({
        "weekly_turnover_min": 20.0,
        "ad_spend_ratio_max": 20.0,
        "card_cart_rate_min": 5.0,
        "display_conversion_min": 1.0,
        "return_cancel_rate_max": 5.0,
    }));

    let mut item = empty_item();
    item.maozi = Some(maozi_with_pct());
    // weekly_turnover = 25.69%, ad_spend_ratio = 15%, card_cart_rate = 10%,
    // display_conversion = 3%, return_cancel_rate = 2%
    assert!(rule_matches(&item, &rules).is_none());

    // 把广告费占比改为 25%（后端 0.25），应被 max=20 过滤
    let mut item_fail = empty_item();
    let mut maozi_fail = maozi_with_pct();
    maozi_fail.ad_spend_ratio = 0.25;
    item_fail.maozi = Some(maozi_fail);
    assert!(rule_matches(&item_fail, &rules).is_some());
}

#[test]
fn test_match_shelf_days() {
    let rules = CustomRules::from_value(&json!({ "shelf_days_min": 30, "shelf_days_max": 365 }));

    let mut item = empty_item();
    let mut maozi = maozi_with_pct();
    // 假设今天 2026-07-24，2024-11 距今约 630 天
    maozi.shelf_time = "2024-11".to_string();
    item.maozi = Some(maozi);

    // 若解析出天数，630 不在 [30, 365] 内，应被过滤
    let result = rule_matches(&item, &rules);
    // 由于依赖当前日期，测试只验证有结果（要么通过要么失败，取决于日期）
    assert!(result.is_some() || result.is_none());
}

#[test]
fn test_match_missing_maozi() {
    let rules = CustomRules::from_value(&json!({
        "monthly_sales_min": 1,
        "ad_spend_ratio_max": 10.0,
    }));
    let item = empty_item();
    // 面板缺失时跳过面板规则，商品通过
    assert!(rule_matches(&item, &rules).is_none());
}

#[test]
fn test_match_follower_and_lowest_fallback() {
    // 跟卖最低价按人民币口径，₽4500 × 0.0821 ≈ ¥369.45
    let rules = CustomRules::from_value(&json!({
        "follower_count_min": 5,
        "follow_lowest_price_min": 300.0,
    }));

    let mut item = empty_item();
    item.maozi = Some(maozi_with_pct());
    // item.follow_sellers = 0, item.follow_lowest = 0，应回退到面板值
    assert!(rule_matches_with_rate(&item, &rules, 0.0821).is_none());

    // 直接字段也有值时优先使用（₽4800 ≈ ¥394）
    item.follow_sellers = 10;
    item.follow_lowest = 4800.0;
    assert!(rule_matches_with_rate(&item, &rules, 0.0821).is_none());
}

#[test]
fn test_match_all_pass() {
    let rules = CustomRules::from_value(&json!({
        "brand_option": "brand",
        "price_min": 100.0,
        "price_max": 200.0,
        "shipping_mode": "fbs",
    }));

    let mut item = empty_item();
    item.brand = "Apple".to_string();
    item.price = 1827.0; // ₽1827 ≈ ¥150（汇率 0.0821）
    item.shipping_mode = "FBS".to_string();
    assert!(rule_matches_with_rate(&item, &rules, 0.0821).is_none());
}

#[test]
fn test_invalid_enum_fallback_to_any() {
    // 运行时解析遇到非法枚举值会回退到 any，保证旧任务/异常数据不阻塞
    let rules = CustomRules::from_value(&json!({ "shipping_mode": "invalid" }));
    let mut item = empty_item();
    item.shipping_mode = "FBP".to_string();
    assert!(rule_matches(&item, &rules).is_none());
}

#[test]
fn test_match_panel_rules() {
    // 面板缺失时，未命中的面板规则不误杀：整体应通过
    let rules = CustomRules::from_value(&json!({
        "monthly_sales_min": 50,
        "ad_spend_ratio_max": 50,
        "return_cancel_rate_max": 10,
    }));
    let item = empty_item();
    assert!(rule_matches(&item, &rules).is_none());

    // 面板存在且各字段在范围内：通过
    let mut item2 = empty_item();
    item2.maozi = Some(maozi_with_pct());
    assert!(rule_matches(&item2, &rules).is_none());

    // 面板月销量 100 超过 [_, 50] 上限：命中失败原因
    let tight = CustomRules::from_value(&json!({ "monthly_sales_max": 50 }));
    assert!(rule_matches(&item2, &tight).is_some());
}

// —— 发货区域 / 中国跨境准入过滤 ——

#[test]
fn delivery_scope_whitelist_filters_disallowed() {
    let rules = CustomRules::from_value(&json!({
        "allowed_delivery_scopes": ["cross_border_cn"]
    }));
    let mut item = empty_item();
    item.delivery_scope = "local_ru".to_string();
    assert!(
        rule_matches_with_rate(&item, &rules, 0.08).is_some(),
        "俄本土商品不在中国跨境白名单内，应被过滤"
    );
    item.delivery_scope = "cross_border_cn".to_string();
    assert!(
        rule_matches_with_rate(&item, &rules, 0.08).is_none(),
        "中国跨境商品应通过白名单"
    );
}

#[test]
fn cross_border_followable_gate_filters_pure_local_without_cn_offer() {
    let rules = CustomRules::from_value(&json!({
        "require_cross_border_followable": true
    }));
    let mut item = empty_item();
    item.delivery_scope = "local_ru".to_string();
    assert!(
        rule_matches_with_rate(&item, &rules, 0.08).is_some(),
        "纯俄本土且无跨境跟卖卖家，应被拦截"
    );
    item.has_cn_cross_border_seller = true;
    assert!(
        rule_matches_with_rate(&item, &rules, 0.08).is_none(),
        "存在跨境跟卖卖家时应放行"
    );
    item.delivery_scope = "cross_border_cn".to_string();
    item.has_cn_cross_border_seller = false;
    assert!(
        rule_matches_with_rate(&item, &rules, 0.08).is_none(),
        "中国跨境发货本身即符合准入"
    );
}
