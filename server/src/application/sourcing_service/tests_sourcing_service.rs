//! `sourcing_service.rs` 中 `mod tests` 的测试代码。
//!
//! 从生产文件抽出，避免实现与测试混排；模块内 `use super::*;` 指向原生产模块，
//! 语义与抽出前一致。

use super::*;
use crate::collectors::{RawOzonItem, SourceStatus};
use crate::source_collector::SourceProduct;

/// 抽取后的定价纯函数：货源状态判定（complete / partial / 采集侧判定）与货源取值。
#[test]
fn test_compute_insert_pricing_source_status_and_source_values() {
    let task = json!({});
    let it = RawOzonItem::default();

    // 无货源：沿用采集侧判定，价格/运费为 0。
    let p = SourcingService::compute_insert_pricing(
        &task, &it, None, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0,
    );
    assert_eq!(p.source_status, it.resolve_source_status().as_str());
    assert_eq!(p.source_price, 0.0);
    assert_eq!(p.source_freight_price, 0.0);
    assert_eq!(p.price_basis, "collection_price", "缺省定价基准应为采集价");

    // 有货源且「价格 + 长宽高 + 重量」齐全 → complete。
    let src = SourceProduct {
        price: 10.0,
        freight_price: 2.0,
        ..Default::default()
    };
    let p = SourcingService::compute_insert_pricing(
        &task,
        &it,
        Some(&src),
        1.0,
        2.0,
        3.0,
        4.0,
        0.0,
        0.0,
        0.0,
        0.0,
        0.0,
    );
    assert_eq!(p.source_status, "complete");
    assert_eq!(p.source_price, 10.0, "货源采购价应带出");
    assert_eq!(p.source_freight_price, 2.0, "货源运费应带出");

    // 有货源但缺一维尺寸 → partial（不得误判 complete）。
    let p = SourcingService::compute_insert_pricing(
        &task,
        &it,
        Some(&src),
        1.0,
        0.0,
        3.0,
        4.0,
        0.0,
        0.0,
        0.0,
        0.0,
        0.0,
    );
    assert_eq!(p.source_status, "partial", "缺一维尺寸应降级为 partial");
}

/// task 字段读取：`price_basis` 与 `other_fee` 需原样带出（下游要回填商品行）。
#[test]
fn test_compute_insert_pricing_reads_task_fields() {
    let task = json!({ "price_basis": "follow_lowest", "other_fee": 3.5 });
    let it = RawOzonItem::default();
    let p = SourcingService::compute_insert_pricing(
        &task, &it, None, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0,
    );
    assert_eq!(p.price_basis, "follow_lowest");
    assert!((p.other - 3.5).abs() < 1e-9, "other_fee 应原样返回");
}

/// 无跟卖数据（basis_rmb<=0）→ 纳入人工判断，qualifies=true（设计 §7.6）。
#[test]
fn test_evaluate_profit_no_basis_qualifies() {
    // 即使成本很高、利润为负，basis_rmb=0 也应达标（纳人工）
    let d = SourcingService::evaluate_profit(0.0, 100.0, 50.0, 0.0, 0.0, 0.0, 0.15, 0.0, 0.3);
    assert!(d.qualifies, "无跟卖数据应纳入人工（qualifies=true）");
    assert!((d.margin - 1.0).abs() < 1e-9);
}

/// 利润率达标 → qualifies=true（应入库）。
#[test]
fn test_evaluate_profit_qualifies() {
    // basis_rmb=200，成本合计 100（source 50 + intl_tail 30 + domestic 10 + agent 5 + other 5），
    // ccr=0.1, adr=0 → 利润约 200 - 100 - 20 - 0 = 80，margin=0.4 >= 0.3
    let d =
        SourcingService::evaluate_profit(200.0, 50.0, 30.0 + 10.0, 5.0, 5.0, 5.0, 0.1, 0.0, 0.3);
    assert!(d.qualifies, "margin {:.3} 应达标", d.margin);
    assert!(d.margin >= 0.3 - 1e-9);
}

/// 利润率不足 → qualifies=false（应丢弃，不入库）。
#[test]
fn test_evaluate_profit_insufficient() {
    // basis_rmb=100，成本合计 95（source 80 + intl_tail 10 + domestic 3 + agent 1 + other 1），
    // ccr=0.1, adr=0 → 利润约 100 - 95 - 10 - 0 = -5，margin 为负 < 0.3
    let d = SourcingService::evaluate_profit(100.0, 80.0, 10.0 + 0.0, 3.0, 1.0, 1.0, 0.1, 0.0, 0.3);
    assert!(!d.qualifies, "margin {:.3} 不足，应丢弃", d.margin);
}

/// 利润率恰在阈值（含 epsilon 容差）→ 达标。
///
/// 不写死「margin == 0.3」：`evaluate_profit` 内部会扣 `config::withdrawal_fee_rate()`
/// （读全局 app_config），该值随环境与测试执行顺序变化，写死阈值会让本用例变成
/// 顺序相关的不稳定测试。这里先用同一组成本项探出真实 margin，再把它当阈值传入，
/// 只验证「等于阈值即达标」这条边界契约。
#[test]
fn test_evaluate_profit_at_threshold() {
    let probe = SourcingService::evaluate_profit(100.0, 40.0, 20.0, 0.0, 0.0, 0.0, 0.1, 0.0, 0.0);
    let d =
        SourcingService::evaluate_profit(100.0, 40.0, 20.0, 0.0, 0.0, 0.0, 0.1, 0.0, probe.margin);
    assert!(
        d.qualifies,
        "margin {} 恰为阈值 {} 应达标（>= 含容差）",
        d.margin, probe.margin
    );
}

/// 货源运费落库值：有来源时「包邮(=0)」应写真实 0 而非 NULL，
/// 与同处「有来源时写真实运费」一致；无来源才 NULL（区分「免费」与「未知」）。
#[test]
fn test_source_freight_db_value_free_shipping_not_null() {
    let s = SourceProduct {
        platform: "1688".to_string(),
        product_name: "测试商品".to_string(),
        spec: "测试商品".to_string(),
        image: String::new(),
        description: String::new(),
        images: vec![],
        monthly_sales: 0,
        price: 10.0,
        stock: 0,
        moq: 1,
        link: String::new(),
        freight_price: 0.0,
        weight_kg: 1.0,
        length_cm: 1.0,
        width_cm: 1.0,
        height_cm: 1.0,
        shipping_time: String::new(),
        reference_images: vec![],
        skus: vec![],
    };
    // 有来源 + 包邮（freight=0）→ 写数值 0，不写 NULL
    let v = SourcingService::source_freight_db_value(Some(&s), 0.0);
    assert!(v.is_number(), "包邮应写真实值 0 而非 NULL，实际: {}", v);
    assert!((v.as_f64().unwrap() - 0.0).abs() < 1e-9);
    // 有来源 + 付费运费 → 写真实值
    let v2 = SourcingService::source_freight_db_value(Some(&s), 12.5);
    assert!((v2.as_f64().unwrap() - 12.5).abs() < 1e-9);
    // 无来源 → NULL（真实「未知」）
    let v3 = SourcingService::source_freight_db_value(None, 0.0);
    assert!(v3.is_null(), "无来源应写 NULL，实际: {}", v3);
}

/// B-1：无主图 → source_find_guard 返回 NoMainImage（不抛文件框异常）。
#[test]
fn test_source_find_guard_no_main_image() {
    let mut it = RawOzonItem {
        sku: 1,
        skus: vec![],
        title: "t".to_string(),
        url: String::new(),
        image: String::new(),
        images: vec![],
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
        source_status: SourceStatus::Pending,
        plugin_weight_kg: 0.0,
        plugin_length_cm: 0.0,
        plugin_width_cm: 0.0,
        plugin_height_cm: 0.0,
        maozi: None,
        available_stock: -1,
        pdp: None,
    };
    assert!(
        matches!(
            SourcingService::source_find_guard(&it),
            Some(SourceFindResult::NoMainImage)
        ),
        "无主图应返回 NoMainImage"
    );
    it.image = "https://img.ozon.ru/x.jpg".to_string();
    assert!(
        SourcingService::source_find_guard(&it).is_none(),
        "有主图应继续走主链路"
    );
}

/// B-7：汇率 rate<=0 视为无效（避免「全部合格」误判）。
#[test]
fn test_rate_valid() {
    assert!(!SourcingService::rate_valid(0.0), "0 应无效");
    assert!(!SourcingService::rate_valid(-1.0), "负值应无效");
    assert!(SourcingService::rate_valid(0.0001), "极小正值应有效");
    assert!(SourcingService::rate_valid(12.0), "正常值应有效");
}

/// 国际运费：有效 provider + method + 重量/尺寸 → 返回非零运费（按实际重量计费）。
#[test]
fn test_compute_intl_logistics_by_actual_weight() {
    let mut logs = Vec::new();
    let freight = SourcingService::compute_intl_logistics(
        "ogl",
        "ogl_small",
        2.0,
        10.0,
        10.0,
        10.0,
        2000.0,
        &mut logs,
    );
    // 体积重量 = 10*10*10/12000 = 0.083 kg < 2.0 kg，按实际重量计费
    // OGL 官方 ogl_small: fixed=15.48, per_kg=24.2（按实际重量）
    // 预期运费 = 15.48 + 2.0 * 24.2 = 63.88
    assert!(
        (freight - 63.88).abs() < 1e-6,
        "按实际重量计费应返回 63.88，实际 {}",
        freight
    );
}

/// 国际运费：体积重大于实际重 → 按体积重量计费。
#[test]
fn test_compute_intl_logistics_by_volumetric_weight() {
    let mut logs = Vec::new();
    // 50*40*30 / 12000 = 5.0 kg > 0.5 kg，应按体积重量计费
    let freight = SourcingService::compute_intl_logistics(
        "ogl",
        "ogl_big",
        0.5,
        50.0,
        40.0,
        30.0,
        2000.0,
        &mut logs,
    );
    // OGL 官方 ogl_big: fixed=34.82, per_kg=16.4（max(实重,体积重)）
    // 预期运费 = 34.82 + 5.0 * 16.4 = 116.82
    assert!(
        (freight - 116.82).abs() < 1e-6,
        "按体积重量计费应返回 116.82，实际 {}",
        freight
    );
}

/// 国际运费：未配置 provider 或 method → 返回 0 并记录日志。
#[test]
fn test_compute_intl_logistics_missing_config() {
    let mut logs = Vec::new();
    assert_eq!(
        SourcingService::compute_intl_logistics(
            "",
            "all_methods",
            1.0,
            10.0,
            10.0,
            10.0,
            0.0,
            &mut logs
        ),
        0.0
    );
    assert_eq!(
        SourcingService::compute_intl_logistics("ogl", "", 1.0, 10.0, 10.0, 10.0, 0.0, &mut logs),
        0.0
    );
    assert!(!logs.is_empty(), "缺少配置时应记录日志");
}

/// 国际运费：不存在 provider/method → 返回 0。
#[test]
fn test_compute_intl_logistics_unknown_provider() {
    let mut logs = Vec::new();
    let freight = SourcingService::compute_intl_logistics(
        "not_exist",
        "not_exist",
        1.0,
        10.0,
        10.0,
        10.0,
        0.0,
        &mut logs,
    );
    assert_eq!(freight, 0.0, "未知物流商应返回 0");
}

/// 尾程运费：默认区域 Москва + 有效重量/尺寸 → 返回非零运费。
#[test]
fn test_compute_tail_logistics_default_region() {
    let mut logs = Vec::new();
    let freight = SourcingService::compute_tail_logistics(1.5, 20.0, 15.0, 10.0, &mut logs);
    // 体积重量 = 20*15*10/12000 = 0.25 kg < 1.5 kg，按实际重量计费
    // Москва 固定费 8.0，每公斤 18.0
    // 预期运费 = 8.0 + 1.5 * 18.0 = 35.0
    assert!(
        (freight - 35.0).abs() < 1e-6,
        "尾程默认区域应返回 35.0，实际 {}",
        freight
    );
}

/// 尾程运费：体积重大于实际重 → 按体积重量计费。
#[test]
fn test_compute_tail_logistics_volumetric() {
    let mut logs = Vec::new();
    // 60*40*30 / 12000 = 6.0 kg > 1.0 kg，按体积重量计费
    let freight = SourcingService::compute_tail_logistics(1.0, 60.0, 40.0, 30.0, &mut logs);
    // 预期运费 = 8.0 + 6.0 * 18.0 = 116.0
    assert!(
        (freight - 116.0).abs() < 1e-6,
        "尾程按体积重量计费应返回 116.0，实际 {}",
        freight
    );
}

/// 单源利润评估：无汇率（basis_rmb=0）→ 纳入人工（qualifies=true, margin=1.0）；
/// 生效重量优先取商品侧值。与 `select_profitable_source` 主循环解耦后的单职责护栏。
#[test]
fn test_evaluate_one_source_no_rate_qualifies() {
    let it = RawOzonItem {
        sku: 1,
        weight_kg: 2.0,
        price: 100.0,
        follow_lowest: 0.0,
        ..Default::default()
    };
    let sp = SourceProduct {
        price: 10.0,
        freight_price: 0.0,
        weight_kg: 1.0,
        length_cm: 10.0,
        width_cm: 10.0,
        height_cm: 10.0,
        ..Default::default()
    };
    let mut logs = Vec::new();
    let info = SourcingService::evaluate_one_source(
        &it,
        &sp,
        1,
        "atc",
        "all_methods",
        0.0,
        0.0,
        0.0,
        0.0,
        0.0,
        0.3,
        0.1,
        0.0,
        &mut logs,
    );
    let info = info.expect("有效货源应返回 SourceProfitInfo");
    assert!(info.qualifies, "无汇率(basis_rmb=0) 应纳入人工判断");
    assert!((info.profit_margin - 1.0).abs() < 1e-9, "margin 应为 1.0");
    // 生效重量优先取商品侧 2.0（it.weight_kg > sp.weight_kg）
    assert!((info.weight - 2.0).abs() < 1e-9, "生效重量应取商品侧 2.0");
}

#[test]
fn test_resolve_driver_config_defaults() {
    let cfg = serde_json::json!({});
    let (driver, path) = SourcingService::resolve_driver_config(&cfg);
    assert_eq!(driver, "electron");
    assert_eq!(path, "./electron-app");
}

#[test]
fn test_resolve_driver_config_custom() {
    let cfg = serde_json::json!({
        "driver": "chromium",
        "electron_app_path": "/opt/app"
    });
    let (driver, path) = SourcingService::resolve_driver_config(&cfg);
    assert_eq!(driver, "chromium");
    assert_eq!(path, "/opt/app");
}

#[test]
fn test_resolve_effective_attributes_source_priority() {
    let source = SourceProduct {
        weight_kg: 2.0,
        length_cm: 10.0,
        width_cm: 5.0,
        height_cm: 3.0,
        ..Default::default()
    };
    let product = serde_json::json!({
        "weight_kg": 1.0, "length_cm": 9.0, "width_cm": 4.0, "height_cm": 2.0
    });
    let eff = SourcingService::resolve_effective_attributes(&product, &source);
    assert!((eff.weight - 2.0).abs() < 1e-9);
    assert!((eff.length - 10.0).abs() < 1e-9);
    assert!((eff.width - 5.0).abs() < 1e-9);
    assert!((eff.height - 3.0).abs() < 1e-9);
}

#[test]
fn test_resolve_effective_attributes_product_fallback() {
    let source = SourceProduct::default();
    let product = serde_json::json!({
        "weight_kg": 1.0, "length_cm": 9.0, "width_cm": 4.0, "height_cm": 2.0
    });
    let eff = SourcingService::resolve_effective_attributes(&product, &source);
    assert!((eff.weight - 1.0).abs() < 1e-9);
    assert!((eff.length - 9.0).abs() < 1e-9);
    assert!((eff.width - 4.0).abs() < 1e-9);
    assert!((eff.height - 2.0).abs() < 1e-9);
}

#[test]
fn test_resolve_panel_fields_empty_yields_zeros() {
    let product = serde_json::json!({ "maozi_panel_json": "{}" });
    let panel = SourcingService::resolve_panel_fields(&product);
    assert!(panel.ad_rate.is_none());
    assert!(panel.commission_rate.is_none());
    assert!(panel.supp_weight.abs() < 1e-9);
    assert!(panel.supp_length.abs() < 1e-9);
    assert!(panel.supp_width.abs() < 1e-9);
    assert!(panel.supp_height.abs() < 1e-9);
}

#[test]
fn test_resolve_panel_fields_invalid_json_yields_zeros() {
    let product = serde_json::json!({ "maozi_panel_json": "这不是 json" });
    let panel = SourcingService::resolve_panel_fields(&product);
    assert!(panel.ad_rate.is_none());
    assert!(panel.commission_rate.is_none());
    assert!(panel.supp_weight.abs() < 1e-9);
}

#[test]
fn test_plugin_field_positive_and_null() {
    assert_eq!(SourcingService::plugin_field(2.0), serde_json::json!(2.0));
    assert_eq!(SourcingService::plugin_field(0.0), serde_json::Value::Null);
    assert_eq!(SourcingService::plugin_field(-1.0), serde_json::Value::Null);
}

/// 同款守卫：¥0.1 塑料袋 vs 采集价 51 913₽（≈¥4 262）的笔记本 → 采购价不足 5%，必须拦。
#[test]
fn test_source_mismatch_price_too_low() {
    let it = RawOzonItem {
        sku: 4985838107,
        price: 51913.0,
        weight_kg: 1.6,
        ..Default::default()
    };
    let sp = SourceProduct {
        price: 0.1,
        weight_kg: 0.2,
        ..Default::default()
    };
    let reason = SourcingService::source_mismatch_reason(&it, &sp, 4262.0)
        .expect("¥0.1 塑料袋必须被判为非同款");
    assert!(reason.contains("不足商品人民币价"), "原因应说明价格量级: {}", reason);
}

/// 同款守卫：¥638 全息风扇（价格勉强过线）但重量 0.2kg vs 商品 1.6kg → 按重量偏差拦。
#[test]
fn test_source_mismatch_weight_deviation() {
    let it = RawOzonItem {
        sku: 1,
        price: 51913.0,
        weight_kg: 1.6,
        ..Default::default()
    };
    let sp = SourceProduct {
        price: 638.0,
        weight_kg: 0.2,
        ..Default::default()
    };
    let reason = SourcingService::source_mismatch_reason(&it, &sp, 4262.0)
        .expect("重量相差 8 倍必须被判为非同款");
    assert!(reason.contains("相差"), "原因应说明重量倍数: {}", reason);
}

/// 同款守卫：同重量、价格在合理区间的真实同款必须放行（不能误杀）。
#[test]
fn test_source_mismatch_allows_plausible_same_item() {
    let it = RawOzonItem {
        sku: 1,
        price: 51913.0,
        weight_kg: 1.6,
        ..Default::default()
    };
    let sp = SourceProduct {
        price: 3000.0,
        weight_kg: 1.5,
        ..Default::default()
    };
    assert!(
        SourcingService::source_mismatch_reason(&it, &sp, 4262.0).is_none(),
        "合理同款不应被拦截"
    );
}

/// 端到端：被守卫拦下的货源不得判为达标（qualifies=false），利润率记 0。
#[test]
fn test_evaluate_one_source_rejects_mismatched_item() {
    let it = RawOzonItem {
        sku: 4985838107,
        price: 51913.0,
        follow_lowest: 64844.0,
        weight_kg: 1.6,
        length_cm: 44.0,
        width_cm: 40.0,
        height_cm: 12.0,
        ..Default::default()
    };
    let sp = SourceProduct {
        price: 0.1,
        freight_price: 3.0,
        weight_kg: 0.2,
        length_cm: 32.0,
        width_cm: 16.0,
        height_cm: 0.5,
        ..Default::default()
    };
    let mut logs = Vec::new();
    let info = SourcingService::evaluate_one_source(
        &it,
        &sp,
        1,
        "atc",
        "all_methods",
        3.0,
        0.0,
        0.0,
        0.106,
        0.0821,
        0.3,
        0.07,
        58378.5,
        &mut logs,
    )
    .expect("命中守卫仍应返回该货源（留档为未达标）");
    assert!(!info.qualifies, "非同款货源不得达标");
    assert_eq!(info.profit_margin, 0.0, "非同款货源的利润率应记 0");
    assert!(
        logs.iter().any(|l| l.contains("非同款")),
        "日志应记录拦截原因: {:?}",
        logs
    );
}

// —— 入库定价与实时核价 / 货源重算共用基准解析，30% 只作门槛 ——

/// 默认 price_basis=collection_price：售价 = 采集价 × 汇率，与核价弹窗一致，
/// 不再恒按 (采集价+跟卖最低价)/2，避免首采价与弹窗价跳变。
#[test]
fn test_compute_insert_pricing_uses_selected_basis() {
    let task = json!({ "min_profit_margin": 0.3, "domestic_logistics": 5.0 });
    let it = RawOzonItem {
        price: 3000.0,
        follow_lowest: 1000.0,
        ..Default::default()
    };
    // 3000 卢布 × 0.1 = 300 元
    let p = SourcingService::compute_insert_pricing(
        &task, &it, None, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.15, 0.0, 0.1,
    );
    assert!(
        (p.my_price - 300.0).abs() < 1e-9,
        "售价应按所选基准取 300 元，得到 {}",
        p.my_price
    );
    assert!(
        p.margin > 0.3,
        "按市场基准定价应吃到高于门槛的实际毛利率，得到 {}",
        p.margin
    );
}

/// 统计口径 p25 且入库阶段没有报价分布时，回退平均天花板，同样与实时核价一致。
#[test]
fn test_compute_insert_pricing_p25_falls_back_to_ceiling() {
    let task = json!({
        "min_profit_margin": 0.3,
        "domestic_logistics": 5.0,
        "price_basis": "p25"
    });
    let it = RawOzonItem {
        price: 3000.0,
        follow_lowest: 1000.0,
        ..Default::default()
    };
    let p = SourcingService::compute_insert_pricing(
        &task, &it, None, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.15, 0.0, 0.1,
    );
    // (3000 + 1000) / 2 = 2000 卢布 × 0.1 = 200 元
    assert!(
        (p.my_price - 200.0).abs() < 1e-9,
        "无报价分布应回退平均天花板 200 元，得到 {}",
        p.my_price
    );
}

/// 两个市场价都缺失时不丢弃，回退按门槛利润率反推成本定价。
#[test]
fn test_compute_insert_pricing_no_market_price_falls_back() {
    let task = json!({ "min_profit_margin": 0.3, "domestic_logistics": 10.0 });
    let p = SourcingService::compute_insert_pricing(
        &task,
        &RawOzonItem::default(),
        None,
        0.0,
        0.0,
        0.0,
        0.0,
        0.0,
        0.0,
        0.1,
        0.0,
        0.1,
    );
    assert!(
        p.my_price > 10.0,
        "无市场基准应回退到成本反推定价，得到 {}",
        p.my_price
    );
    assert!(
        (p.margin - 0.3).abs() < 0.01,
        "回退定价的毛利率应约为门槛 30%，得到 {}",
        p.margin
    );
}

/// 门槛判定必须使用调用方按「核价方式」解析出的基准售价，不再自己算平均天花板。
#[test]
fn test_evaluate_one_source_uses_given_basis() {
    let base = SourceProduct {
        price: 50.0,
        weight_kg: 1.0,
        length_cm: 10.0,
        width_cm: 10.0,
        height_cm: 10.0,
        ..Default::default()
    };
    let it = RawOzonItem {
        sku: 2,
        price: 3000.0,
        follow_lowest: 1000.0,
        ..Default::default()
    };
    let mut logs = Vec::new();
    // 基准 2000₽ × 0.1 = 200 元，成本 50 元 → 达标
    let keep = SourcingService::evaluate_one_source(
        &it, &base, 1, "", "", 0.0, 0.0, 0.0, 0.0, 0.1, 0.3, 0.1, 2000.0, &mut logs,
    )
    .expect("有效货源应返回 SourceProfitInfo");
    assert!(
        keep.qualifies,
        "基准 200 元应达标，得到 {:.2}%",
        keep.profit_margin * 100.0
    );
    // 同一个商品，基准换成 200₽ = 20 元 → 亏损，必须丢弃
    let drop = SourcingService::evaluate_one_source(
        &it, &base, 1, "", "", 0.0, 0.0, 0.0, 0.0, 0.1, 0.3, 0.1, 200.0, &mut logs,
    )
    .expect("有效货源应返回 SourceProfitInfo");
    assert!(
        !drop.qualifies,
        "基准 20 元应不达标，得到 {:.2}%",
        drop.profit_margin * 100.0
    );
}

/// 判定基准的解析：按任务核价方式取值，首采无报价分布时统计口径回退平均天花板。
#[test]
fn test_resolve_basis_rub_for_item_uses_price_basis() {
    let it = RawOzonItem {
        price: 3000.0,
        follow_lowest: 1000.0,
        ..Default::default()
    };
    let (by_collection, _) =
        SourcingService::resolve_basis_rub_for_item(&it, "collection_price", "cross_border");
    assert_eq!(by_collection, 3000.0, "按采集价应取 3000₽");
    let (by_follow, _) =
        SourcingService::resolve_basis_rub_for_item(&it, "follow_lowest", "cross_border");
    assert_eq!(by_follow, 1000.0, "按跟卖最低价应取 1000₽");
    let (p25, st) = SourcingService::resolve_basis_rub_for_item(&it, "p25", "cross_border");
    assert_eq!(p25, 2000.0, "首采无分布应回退 (3000+1000)/2");
    assert!(st.fallback, "回退必须留痕");
}

/// 判定与入库定价必须用同一个 P，否则「按最低利润率拦截」与写进库的售价脱节。
#[test]
fn test_decision_basis_matches_insert_price() {
    let task = json!({
        "min_profit_margin": 0.3,
        "price_basis": "collection_price",
        "domestic_logistics": 5.0
    });
    let it = RawOzonItem {
        price: 3000.0,
        follow_lowest: 1000.0,
        weight_kg: 1.0,
        length_cm: 10.0,
        width_cm: 10.0,
        height_cm: 10.0,
        ..Default::default()
    };
    let (basis_rub, _) = SourcingService::resolve_basis_rub_for_item(&it, "collection_price", "");
    let pricing = SourcingService::compute_insert_pricing(
        &task, &it, None, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.12, 0.03, 0.1,
    );
    assert!(
        (pricing.my_price - basis_rub * 0.1).abs() < 1e-9,
        "入库售价应等于判定基准 × 汇率，得到 {}",
        pricing.my_price
    );
    let sp = SourceProduct {
        price: 50.0,
        weight_kg: 1.0,
        length_cm: 10.0,
        width_cm: 10.0,
        height_cm: 10.0,
        ..Default::default()
    };
    let mut logs = Vec::new();
    let by_basis = SourcingService::evaluate_one_source(
        &it, &sp, 1, "", "", 5.0, 0.0, 0.0, 0.03, 0.1, 0.3, 0.12, basis_rub, &mut logs,
    )
    .expect("有效货源应返回 SourceProfitInfo");
    let old_ceiling = crate::profit::market_ceiling_rub(it.price, it.follow_lowest);
    let by_ceiling = SourcingService::evaluate_one_source(
        &it, &sp, 1, "", "", 5.0, 0.0, 0.0, 0.03, 0.1, 0.3, 0.12, old_ceiling, &mut logs,
    )
    .expect("有效货源应返回 SourceProfitInfo");
    assert!(
        (by_basis.profit_margin - by_ceiling.profit_margin).abs() > 1e-6,
        "判定改用核价方式后不应再得到平均天花板口径的利润率"
    );
}
