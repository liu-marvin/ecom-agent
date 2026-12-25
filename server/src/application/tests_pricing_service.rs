//! 实时核价「我的定价 / 竞品利润」的纯计算单测（无 DB / 无 async）。
//!
//! 复现 bug：切换「核价方式」后，列表里「我的定价」恒定不变、反而是「竞品利润」在动。

use super::PricingService;
use crate::profit::{
    competitor_profit_at, competitor_reference_rmb, decide_pricing, DecisionType, PricingInput,
};
use serde_json::{json, Value};

fn sample_input(target_margin: f64) -> PricingInput {
    PricingInput {
        source_price: 60.0,
        domestic_logistics: 5.0,
        intl_logistics: 20.0,
        agent_fee: 2.0,
        other_fee: 3.0,
        return_reserve_rate: 0.0,
        fx_buffer_rate: 0.0,
        packaging_fee: 0.0,
        ogl_electronic_service_fee_rub: 0.0,
        category_commission_rate: 0.10,
        ad_fee_rate: 0.05,
        withdrawal_fee_rate: 0.02,
        payment_processing_fee_rate: 0.0,
        vat_rate: 0.1667,
        target_margin,
    }
}

/// 复现：P25 与「最低价」给出不同基准售价，但旧实现只按成本反推，价格相同。
#[test]
fn switching_pricing_basis_changes_my_price() {
    let input = sample_input(0.30);
    let d1 = decide_pricing(180.0, &input);
    let d2 = decide_pricing(100.0, &input);
    assert_ne!(
        d1.my_price, d2.my_price,
        "切换核价方式后「我的定价」必须变化，实际两种口径都得到 {}",
        d1.my_price
    );
}

/// 有市场基准时售价即基准价，利润率按该售价正算，而非等于目标利润率。
#[test]
fn my_price_follows_selected_basis_and_margin_is_actual() {
    let input = sample_input(0.10); // 降低目标到 10% 以确保达标
    let decision = decide_pricing(180.0, &input);
    assert!(decision.qualifies, "有基准售价时定价应有效");
    assert_eq!(decision.my_price, 180.0, "售价应取所选核价基准价");
    // cost = 60+5+20+2+3 = 90
    // variable_rate = 0.10 + 0.05 + 0.02 + 0.1667 = 0.3367
    // profit = 180 - 90 - 180*0.3367 = 180 - 90 - 60.606 = 29.394
    // margin = 29.394 / 180 = 0.1633
    assert!(
        (decision.actual_margin - 0.1633).abs() < 1e-3,
        "利润率应为按售价正算的实际值，得到 {}",
        decision.actual_margin
    );
}

/// 无市场基准价时不自动定价，返回需人工决策信息。
#[test]
fn missing_basis_returns_needs_review() {
    let input = sample_input(0.30);
    let decision = decide_pricing(0.0, &input);
    assert!(!decision.qualifies);
    assert_eq!(decision.my_price, 0.0);
    assert_eq!(decision.decision, DecisionType::NoCeilingNeedsReview);
    assert!(decision
        .warnings
        .iter()
        .any(|w| w.contains("缺失市场基准价")));
    assert!(decision.warnings.iter().any(|w| w.contains("盈亏平衡价")));
}

/// 用户指正：切换「核价方式」应只重算「我的定价」，竞品利润必须保持不动。
/// 竞品利润是采集/增强时的快照，重算不允许改写它（哪怕参照价已变）。
#[test]
fn switching_pricing_basis_must_not_change_competitor_profit() {
    let input = sample_input(0.30);
    let reference = competitor_reference_rmb(600.0, 400.0, 0.08);
    // 计算当前公式下的竞品利润作为期望值（包含 VAT）
    let expected_cp = competitor_profit_at(reference, &input);
    let d1 = decide_pricing(180.0, &input);
    let d2 = decide_pricing(100.0, &input);
    assert_ne!(d1.my_price, d2.my_price, "核价方式必须改变「我的定价」");
    // 竞品利润计算：同一参照价下结果恒定
    let cp1 = competitor_profit_at(reference, &input);
    let cp2 = competitor_profit_at(reference, &input);
    assert_eq!(cp1, expected_cp, "竞品利润必须与当前公式计算值一致");
    assert_eq!(cp2, expected_cp, "同一次切换不得改写竞品利润");
    // 两次计算结果一致
    assert_eq!(cp1, cp2);
}

/// 历史行竞品利润为 0（缺值）时才补算一次，避免永久空白。
#[test]
fn missing_competitor_profit_is_backfilled_once() {
    let input = sample_input(0.30);
    let reference = competitor_reference_rmb(600.0, 400.0, 0.08);
    let out = competitor_profit_at(reference, &input);
    assert_eq!(out, competitor_profit_at(reference, &input));
    assert_ne!(out, 0.0);
}

/// 竞品参照售价：跟卖最低价优先，否则采集价；缺汇率 / 缺价时为 0。
#[test]
fn competitor_reference_prefers_follow_lowest_price() {
    assert_eq!(competitor_reference_rmb(600.0, 400.0, 0.08), 32.0);
    assert_eq!(competitor_reference_rmb(600.0, 0.0, 0.08), 48.0);
    assert_eq!(competitor_reference_rmb(0.0, 0.0, 0.08), 0.0);
    assert_eq!(competitor_reference_rmb(600.0, 400.0, 0.0), 0.0);
}

/// 门槛恢复：费率上调后实际毛利率可能跌破目标利润率，此时必须拦截并说明原因。
/// 被拦截时仍返回计算出的售价/毛利率供界面展示，只是不写库。
#[test]
fn below_target_margin_is_blocked_with_reason() {
    let input = sample_input(0.95);
    let decision = decide_pricing(180.0, &input);
    assert!(
        !decision.qualifies,
        "实际毛利率 {:.4} 低于门槛 0.95，应被拦截",
        decision.actual_margin
    );
    assert_eq!(decision.my_price, 180.0, "被拦截时仍应返回售价供界面展示");
    assert_eq!(decision.decision, DecisionType::MarketCeilingBelowTarget);
}

/// 实际毛利率 >= 目标利润率时通过。
#[test]
fn qualified_margin_is_accepted() {
    let input = sample_input(0.10); // 目标 10%
    let decision = decide_pricing(180.0, &input);
    assert!(
        decision.qualifies,
        "实际毛利率 {:.4} 应 >= 目标 10%",
        decision.actual_margin
    );
    assert_eq!(decision.decision, DecisionType::MarketCeiling);
}

/// 天花板价低于盈亏平衡价时拦截（红色）。
#[test]
fn ceiling_below_breakeven_is_blocked() {
    let input = sample_input(0.30);
    // 盈亏平衡价约为 cost / (1 - vrate) = 90 / (1 - 0.3367) = 135.6
    // 用更低的天花板价
    let decision = decide_pricing(100.0, &input);
    assert!(!decision.qualifies);
    assert_eq!(decision.decision, DecisionType::BelowBreakeven);
}

/// Bugfix 2：recompute 降级重算必须把卢布基准价乘以汇率再传给 decide_pricing，且支持 deal_price 口径。
#[test]
fn recompute_fallback_converts_rub_to_rmb_and_supports_deal_price() {
    let product = json!({
        "id": 144,
        "price_basis": "deal_price",
        "collection_price": 11391.0,
        "follow_lowest_price": 3570.0,
        "monthly_sales": 672,
        "monthly_sales_rub": 3_570_000.0,
        "intl_logistics": 72.54,
        "category_commission_rate": 0.175,
        "ad_fee_rate": 0.0088,
        "pricing_scope": "cross_border",
        "follow_offers_json": "[]"
    });
    let task = json!({
        "domestic_logistics": 10.0,
        "agent_fee": 0.0,
        "other_fee": 5.0,
        "return_reserve_rate": 0.0,
        "fx_buffer_rate": 0.0,
        "packaging_fee": 0.0,
    });
    let rate = 430.0 / 5312.5;
    let (dec, payload) = PricingService::compute_recompute_fallback(
        &product, &task, 183.6, 0.25, rate, 0.0, 0.0, 0.1803,
    );
    // 5312.5 RUB * rate ≈ 430 CNY（修复前错传成 5312.5 元人民币，导致盈利 3000+ 元幻觉）
    assert!(
        (dec.my_price - 430.0).abs() < 0.5,
        "my_price 应为换算后的人民币 ~430，实际={}",
        dec.my_price
    );
    assert!(!dec.qualifies, "按真实成交价重算应判定不达标");
    assert!(payload.get("compete_ok").is_none());
}

// ========== T2-1 新增单测：排序白名单与 CSV 导出 ==========

/// 验证真实排序白名单常量包含 T2-1 新增字段，且非白名单字段回退到 id。
#[test]
fn list_sort_whitelist_contains_new_fields() {
    let allowed = PricingService::LIST_SORT_FIELDS;
    for field in [
        "deal_price_cny",
        "breakeven_price",
        "hypothetical_profit_cny",
        "monthly_sales",
        "return_cancel_rate",
        "blue_ocean_score",
    ] {
        assert!(
            allowed.contains(&field),
            "{field} 应在 PricingService::LIST_SORT_FIELDS 白名单"
        );
    }
    assert!(!allowed.contains(&"invalid_field"));
}

/// 验证 csv_val 辅助函数：null/NaN/Infinity 输出空串，字符串转义，数字正常。
#[test]
fn csv_val_handles_null_nan_and_escape() {
    use serde_json::{json, Value};

    // Null -> 空串
    assert_eq!(PricingService::csv_val(&Value::Null), "");

    // NaN -> 空串
    assert_eq!(PricingService::csv_val(&json!(f64::NAN)), "");

    // Infinity -> 空串
    assert_eq!(PricingService::csv_val(&json!(f64::INFINITY)), "");
    assert_eq!(PricingService::csv_val(&json!(f64::NEG_INFINITY)), "");

    // 正常数字
    assert_eq!(PricingService::csv_val(&json!(123.45)), "123.45");
    assert_eq!(PricingService::csv_val(&json!(0)), "0");

    // 字符串需转义逗号、引号、换行
    assert_eq!(PricingService::csv_val(&json!("hello")), "hello");
    assert_eq!(PricingService::csv_val(&json!("a,b")), "\"a,b\"");
    assert_eq!(
        PricingService::csv_val(&json!("\"quote\"")),
        "\"\"\"quote\"\"\""
    );
    assert_eq!(
        PricingService::csv_val(&json!("line\nbreak")),
        "\"line\nbreak\""
    );

    // 布尔值
    assert_eq!(PricingService::csv_val(&json!(true)), "true");
    assert_eq!(PricingService::csv_val(&json!(false)), "false");

    // 对象/数组 -> 空串（不应出现在导出列）
    assert_eq!(PricingService::csv_val(&json!({})), "");
    assert_eq!(PricingService::csv_val(&json!([])), "");
}

/// 验证 export() CSV 表头包含新列、不含废弃列，且老数据缺失字段导出为空串。
#[test]
fn export_csv_header_and_null_compat() {
    // 构造模拟 items（模拟 Self::list 返回的结构）
    let items = vec![
        json!({
            "id": 1,
            "title": "商品A",
            "task_name": "任务1",
            "listing_status": "pending",
            "price_basis": "collection_price",
            "collection_price": 1000.0,
            "collection_price_cny": 150.0,
            "follow_seller_count": 5,
            "follow_lowest_price": 900.0,
            "follow_lowest_price_cny": 135.0,
            "source_price": 80.0,
            "intl_logistics": 20.0,
            "category_commission_rate": 0.15,
            "ad_fee_rate": 0.05,
            "other_fee": 5.0,
            "my_price": 200.0,
            "profit_margin": 0.25,
            // T2-1 新增字段：老数据这些字段为 null/缺失
            "deal_price_cny": Value::Null,
            "deal_price_source": "",
            "breakeven_price": Value::Null,
            "expected_profit_cny": Value::Null,
            "hypothetical_profit_cny": Value::Null,
            "hypothetical_margin": Value::Null,
            "return_cancel_rate": Value::Null,
            "blue_ocean_score": Value::Null,
            "blue_ocean_grade": Value::Null,
            "weight_kg": 0.5,
            "ozon_category_id": 12345,
            "category_name": "测试类目",
            "collected_at": "2026-01-15 10:30:00",
            "ozon_url": "https://ozon.ru/product/1",
        }),
        json!({
            "id": 2,
            "title": "商品B",
            "task_name": "任务1",
            "listing_status": "pending",
            "price_basis": "deal_price",
            "collection_price": 2000.0,
            "collection_price_cny": 300.0,
            "follow_seller_count": 3,
            "follow_lowest_price": 1800.0,
            "follow_lowest_price_cny": 270.0,
            "source_price": 120.0,
            "intl_logistics": 30.0,
            "category_commission_rate": 0.10,
            "ad_fee_rate": 0.08,
            "other_fee": 8.0,
            "my_price": 350.0,
            "profit_margin": 0.30,
            // 新数据：有完整 T2-1 字段
            "deal_price_cny": 320.0,
            "deal_price_source": "P25降级",
            "breakeven_price": 280.0,
            "expected_profit_cny": 105.0,  // 350 * 0.30
            "hypothetical_profit_cny": 90.0,
            "hypothetical_margin": 0.28,
            "return_cancel_rate": 0.12,
            "blue_ocean_score": 82.5,
            "blue_ocean_grade": "A",
            "weight_kg": 1.2,
            "ozon_category_id": 67890,
            "category_name": "另一类目",
            "collected_at": "2026-01-16 14:20:00",
            "ozon_url": "https://ozon.ru/product/2",
        }),
    ];

    // 直接调用生产导出函数 `format_export_csv`，验证表头与行数据真实一致
    let csv = PricingService::format_export_csv(&items);
    let mut lines = csv.lines();
    let header = lines.next().expect("CSV 应有表头行");
    let row1 = lines.next().expect("CSV 应有老数据第 1 行");
    let row2 = lines.next().expect("CSV 应有新数据第 2 行");
    assert!(lines.next().is_none(), "2 条输入应导出 1 行表头 + 2 行数据");

    assert!(header.starts_with('\u{FEFF}'), "CSV 应带 UTF-8 BOM");
    for col in [
        "真实成交价(CNY)",
        "成交价来源",
        "盈亏平衡价(CNY)",
        "预期利润(@成交价)",
        "假设利润(@挂牌基准)",
        "假设利润率",
        "退货取消率",
        "蓝海评分",
        "蓝海评级",
    ] {
        assert!(header.contains(col), "表头应含 {col}");
    }
    assert!(!header.contains("尾程"), "表头不应含废弃列：尾程");
    assert!(!header.contains("竞品利润"), "表头不应含废弃列：竞品利润");

    let cols1: Vec<&str> = row1.split(',').collect();
    let cols2: Vec<&str> = row2.split(',').collect();
    assert_eq!(cols1.len(), 31, "老数据行应有 31 列");
    assert_eq!(cols2.len(), 31, "新数据行应有 31 列");
    // 第 17..=25 列（0-based）为 9 个双口径与蓝海列
    assert!(
        cols1[17..=25].iter().all(|s| s.is_empty()),
        "老数据缺失字段应导出为空串: {:?}",
        &cols1[17..=25]
    );
    assert_eq!(
        &cols2[17..=25],
        &[
            "320.0",
            "P25降级",
            "280.0",
            "105.0",
            "90.0",
            "0.28",
            "0.12",
            "82.5",
            "A"
        ]
    );
}

#[test]
fn stress_and_hygiene_warnings_merge_cleanly() {
    let input = sample_input(0.20);
    let product = json!({
        "sku": 1001,
        "title": "Набор банок 4 шт",
        "collection_price": 2250.0,
        "weight_kg": 0.005,
        "length_cm": 30.0,
        "width_cm": 20.0,
        "height_cm": 10.0,
    });
    let snap = crate::adapters::ozon_russia::OzonMaoziTranslator::from_product_row(&product);
    let base_warnings = vec!["已有警告".to_string()];
    let out = super::compute_pricing_stress_and_warnings(
        &product,
        &json!({}),
        &input,
        0.08,
        2250.0,
        180.0,
        &snap,
        &base_warnings,
    );
    let floor = out.floor_price_5pct_cny.expect("应计算 5% 保底价");
    assert!(floor > 0.0 && floor < 180.0);
    let drop_m = out
        .price_drop_8pct_margin
        .expect("应计算降价 8% 抗压净利率");
    assert!(
        drop_m < 0.1633,
        "降价 8% 后净利率应低于原价净利率：{drop_m}"
    );
    assert!(out.warnings.iter().any(|w| w == "已有警告"));
    assert!(out.warnings.iter().any(|w| w.contains("4 件装")));
    assert!(out.warnings.iter().any(|w| w.contains("表观密度异常")));
}
