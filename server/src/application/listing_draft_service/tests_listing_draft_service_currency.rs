//! 合同币种归一化 / VAT 修正 / 导入结果聚合的测试。
//!
//! 背景（2026-11-07 上架被拒事故）：Eastbuy2 为中国主体（合同币种 CNY），
//! 草稿按 RUB 提交被 Ozon 以 `currency_differs_from_contract` 拒绝；且
//! `/v3/product/import` 返回 task_id ≠ 上架成功，必须消费
//! `/v1/product/import/info` 的逐条校验结果。

use super::*;

/// /v1/seller/info 解析：提取 company.currency 与 company.country。
#[test]
fn test_contract_currency_parse() {
    let info = json!({"company": {"name": "EastBuy2", "currency": "CNY", "country": "CHN"}});
    assert_eq!(contract_currency(&info), Some("CNY".to_string()));
    assert_eq!(contract_country(&info), Some("CHN".to_string()));
    // 小写/带空白也要归一。
    let lower = json!({"company": {"currency": " cny ", "country": " chn "}});
    assert_eq!(contract_currency(&lower), Some("CNY".to_string()));
    // 缺失/空值 → None（调用方按降级路径处理）。
    assert_eq!(contract_currency(&json!({})), None);
    assert_eq!(
        contract_currency(&json!({"company": {"currency": ""}})),
        None
    );
    assert_eq!(contract_country(&json!({})), None);
}

/// 换算：RUB→CNY 乘「1 RUB 兑 CNY」比率，CNY→RUB 除回；四舍五入到分。
#[test]
fn test_convert_price_rub_cny() {
    let r = 0.0821;
    assert!((convert_price(1242.0, "RUB", "CNY", r) - 101.97).abs() < 0.01);
    assert!((convert_price(101.97, "CNY", "RUB", r) - 1242.02).abs() < 0.01);
    // 同币种直通。
    assert_eq!(convert_price(100.0, "CNY", "CNY", r), 100.0);
    // 汇率未就绪 / 不支持币种对：原样返回（上层负责拦截报错）。
    assert_eq!(convert_price(100.0, "RUB", "CNY", 0.0), 100.0);
    assert_eq!(convert_price(100.0, "USD", "CNY", r), 100.0);
    assert_eq!(convert_price(0.0, "RUB", "CNY", r), 0.0);
}

/// 草稿归一化：价格字段整体换算 + currency_code 改写；同币种幂等；不支持币种对不动。
#[test]
fn test_normalize_draft_currency() {
    let mut draft = json!({
        "currency_code": "RUB",
        "price": 1242.0,
        "old_price": 1500.0,
        "extra_data": {"commercial": {"min_ozon_price": 1200.0, "old_ozon_price": 1400.0}}
    });
    assert!(normalize_draft_currency(&mut draft, "CNY", 0.0821));
    assert_eq!(draft["currency_code"], json!("CNY"));
    assert!((draft["price"].as_f64().unwrap() - 101.97).abs() < 0.01);
    assert!((draft["old_price"].as_f64().unwrap() - 123.15).abs() < 0.01);
    assert!(
        (draft["extra_data"]["commercial"]["min_ozon_price"]
            .as_f64()
            .unwrap()
            - 98.52)
            .abs()
            < 0.01
    );
    // 幂等：币种已一致时不做任何改动。
    assert!(!normalize_draft_currency(&mut draft, "CNY", 0.0821));
    // 币种对不支持：草稿原样保留。
    let mut d2 = json!({"currency_code": "RUB", "price": 100.0});
    assert!(!normalize_draft_currency(&mut d2, "USD", 0.0821));
    assert_eq!(d2["price"], json!(100.0));
}

/// 变体 SKU 价格同口径换算（事故复盘：主价转 CNY 了，variants 还留在 RUB）。
#[test]
fn test_normalize_draft_currency_converts_variants() {
    let mut draft = json!({
        "currency_code": "RUB",
        "price": 1242.0,
        "variants": [
            {"sku_name": "Цвет: фиолетовый", "price": 1222.0, "old_price": 6100.0},
            {"sku_name": "Цвет: разноцветный", "price": 1222.0, "old_price": 6100.0}
        ]
    });
    assert!(normalize_draft_currency(&mut draft, "CNY", 0.0821));
    for v in draft["variants"].as_array().unwrap() {
        assert!((v["price"].as_f64().unwrap() - 100.33).abs() < 0.01);
        assert!((v["old_price"].as_f64().unwrap() - 500.81).abs() < 0.01);
    }
}

/// VAT：中国主体固定 0%（Ozon 警告 vat_not_zero_banned_in_country）。
#[test]
fn test_normalize_vat_for_country() {
    let mut draft = json!({"vat": 20.0});
    normalize_vat_for_country(&mut draft, "CHN");
    assert_eq!(draft["vat"], json!(0.0));
    // 非中国主体不干预。
    let mut d2 = json!({"vat": 20.0});
    normalize_vat_for_country(&mut d2, "RUS");
    assert_eq!(d2["vat"], json!(20.0));
}

/// 导入结果聚合：imported / failed / skipped / pending 四类样本。
#[test]
fn test_aggregate_import_result() {
    let ok = json!({"result": {"items": [
        {"offer_id": "a", "status": "imported", "product_id": 123}
    ], "total": 1}});
    assert!(matches!(
        aggregate_import_result(&ok),
        ImportOutcome::Imported
    ));

    let fail = json!({"result": {"items": [
        {"offer_id": "a", "status": "failed", "errors": [
            {"message": "Неверно указана валюта", "level": "error"}
        ]}
    ], "total": 1}});
    match aggregate_import_result(&fail) {
        ImportOutcome::Failed(msg) => assert!(msg.contains("валюта"), "应携带 Ozon 文案: {}", msg),
        other => panic!("应判定为失败，实为 {:?}", other_str(&other)),
    }

    // skipped 且无 errors（重复提交场景）→ 也要给通用说明，不能当作成功。
    let skip = json!({"result": {"items": [
        {"offer_id": "a", "status": "skipped", "errors": []}
    ], "total": 1}});
    assert!(matches!(
        aggregate_import_result(&skip),
        ImportOutcome::Failed(_)
    ));

    let pending = json!({"result": {"items": [
        {"offer_id": "a", "status": "pending", "errors": []}
    ], "total": 1}});
    assert!(matches!(
        aggregate_import_result(&pending),
        ImportOutcome::Pending
    ));

    // 响应缺 result/items → Pending（Ozon 尚未受理完）。
    assert!(matches!(
        aggregate_import_result(&json!({})),
        ImportOutcome::Pending
    ));
}

/// ImportOutcome 无 Debug，测试断言失败时用这个给出可读文案。
fn other_str(o: &ImportOutcome) -> String {
    match o {
        ImportOutcome::Imported => "Imported".to_string(),
        ImportOutcome::Pending => "Pending".to_string(),
        ImportOutcome::Failed(m) => format!("Failed({})", m),
    }
}
