use super::*;
use crate::adapters::ozon_russia::default_balanced_policy;
use crate::application::sourcing_service::{find_v2::SourceEvalRequest, SourcingService};
use crate::collectors::{MaoziPanelData, MaoziPanelState, RawOzonItem};
use selection_core::GateEngine;
use serde_json::json;

const TARGET: &str = "R36T Игровая консоль,64ГБ TF,18000 ретро игр,3500mAh,черное";
const HEAD: &str = "AISLPC R36T RK3326 1GB DDR3 3500mAh WiFi 3.5寸 18000款游戏 全新掌机";

fn item() -> RawOzonItem {
    RawOzonItem {
        sku: 5249650090,
        title: TARGET.into(),
        brand: "AISLPC".into(),
        price: 3698.0,
        follow_lowest: 3400.0,
        weight_kg: 0.385,
        maozi_panel_state: MaoziPanelState::Present,
        maozi: Some(MaoziPanelData {
            monthly_sales: 217,
            monthly_sales_rub: 741200.0,
            seller_count: 1,
            rfbs_commission_rates: vec![0.125],
            ad_spend_ratio: 0.0633,
            weight_g: 385.0,
            ..Default::default()
        }),
        ..Default::default()
    }
}

fn evaluate(
    rows: Vec<SourceProduct>,
) -> Result<
    Vec<crate::application::profit_calc::SourceProfitInfo>,
    super::super::find_v2::PostGateRejection,
> {
    let policy = default_balanced_policy();
    let req = SourceEvalRequest {
        policy: &policy,
        gate_engine: &GateEngine::with_builtins(),
        provider: "ogl",
        method: "auto",
        domestic: 10.,
        agent: 0.,
        other: 0.,
        adr: 0.05,
        rate: 0.08,
        return_reserve_rate: 0.05,
        fx_buffer_rate: 0.,
        packaging_fee: 0.,
        vat_rate: 0.0,
    };
    let results = rows
        .into_iter()
        .map(SourceFindResult::Found)
        .collect::<Vec<_>>();
    SourcingService::select_profitable_source_v2(&item(), &results, &req, &mut vec![])
}

// 只读页面截取的黑色64G报价（非实单）。页面图文未证实的参数不能补写。
#[test]
fn replay_r36t_eight_offers() {
    let data: Vec<serde_json::Value> =
        serde_json::from_str(include_str!("fixtures/r36t_8.json")).unwrap();
    assert_eq!(data.len(), 8);
    let rows: Vec<_> = data.iter().map(SourceProduct::from_detail_json).collect();
    for (d, src) in data.iter().zip(&rows) {
        let mut sp = src.clone();
        let why = bind(TARGET, "AISLPC", &mut sp).unwrap_err();
        let expected = match d["id"].as_i64().unwrap() {
            956012663219 => "缺货",
            1042923411767 | 1044619097212 => "电池",
            _ => "起批",
        };
        println!("{} | {} | {} | {}", d["id"], src.price, src.moq, why);
        assert!(why.contains(expected), "{why}");
    }
    let err = evaluate(rows).err().expect("无满足条件的报价");
    assert_eq!(err.evaluated_count, 0);
    assert!(err.best_sources.is_empty());
}

fn example() -> SourceProduct {
    SourceProduct::from_detail_json(
        &json!({"spec":HEAD,"moq_text":"1台起批","stock_text":"999件","price_text":"¥18","skus":[
            {"spec":"黑色无卡","price":18,"stock":80},
            {"spec":"黑色64G","price":88.5,"stock":7,"moq":0},
            {"spec":"白色64G","price":55,"stock":100},
            {"spec":"黑色128G","price":101,"stock":100},
            {"spec":"黑色64G 仅配件","price":2,"stock":4}
        ]}),
    )
}

#[test]
fn exact_row_drives_profit_not_teaser_average_or_ai_choice() {
    let mut sp = example();
    sp.skus[0].selected = true;
    let first = evaluate(vec![sp.clone()]).ok().unwrap();
    let s = &first[0].source;
    assert_eq!((s.price, s.stock, s.moq), (88.5, 7, 1));
    assert_eq!(s.skus.iter().filter(|r| r.selected).count(), 1);
    assert!(s.skus[1].selected);
    sp.skus[1].price = 68.5;
    let second = evaluate(vec![sp]).ok().unwrap();
    assert_eq!(second[0].source.price, 68.5);
    assert!(second[0].profit_margin > first[0].profit_margin);
}

#[test]
fn never_borrow_availability_or_price_from_another_variant() {
    for (moq, stock) in [(10, Some(5)), (1, Some(0)), (1, None)] {
        let mut sp = example();
        sp.skus[1].moq = moq;
        sp.skus[1].stock = stock;
        assert!(bind(TARGET, "AISLPC", &mut sp).is_err());
    }
    for label in [
        "黑色64G 翻新",
        "黑色64G 二手",
        "黑色64G Max",
        "黑色64G 512MB",
        "黑色64G 保护壳",
        "黑色64G 无卡",
    ] {
        let mut sp = example();
        sp.skus[1].spec = label.into();
        assert!(bind(TARGET, "AISLPC", &mut sp).is_err(), "{label}");
    }
    let mut sp = example();
    sp.skus.push(sp.skus[1].clone());
    assert!(bind(TARGET, "AISLPC", &mut sp).is_err());
    for moq in ["10台起批", ""] {
        let mut sp = SourceProduct::from_detail_json(
            &json!({"spec":HEAD,"moq_text":moq,"skus":[{"spec":"黑色64GB","price":79,"stock":10,"moq":if moq.is_empty(){0}else{1}}]}),
        );
        assert!(bind(TARGET, "AISLPC", &mut sp).is_err());
    }
}

#[test]
fn recheck_uses_original_brand_and_sku_stock_after_storage() {
    let product =
        json!({"title":TARGET,"brand":"无品牌","maozi_panel_json":r#"{"品牌":"AISLPC"}"#});
    let sp = example();
    let stored = crate::domain::source::Source::from_value(&json!({
        "spec":HEAD, "price":1.0,"moq":1, "stock":100,
        "sku_prices":serde_json::to_string(&sp.skus).unwrap()
    }));
    let expanded = crate::domain::source::Source::from_value(&json!({
        "spec":HEAD, "price":1.0,"moq":1, "stock":100, "sku_prices":sp.skus
    }));
    assert_eq!(expanded.skus, stored.skus);
    let mut restored = SourceProduct::from(&expanded);
    for_product(&product, &mut restored).unwrap();
    assert_eq!(restored.price, 88.5);
    restored.spec = restored.spec.replace("AISLPC", "其他品牌");
    assert!(for_product(&product, &mut restored).is_err());
}

#[test]
fn generic_size_and_stock_do_not_cross_rows() {
    let mut sp =
        SourceProduct::from_detail_json(&json!({"spec":"X100 黑色","moq_text":"1个起批","skus":[
            {"spec":"黑色45cm","price":22,"stock":3},
            {"spec":"黑色60cm","price":36,"stock":7},
            {"spec":"白色60cm","price":10,"stock":30}
        ]}));
    bind("X100 черный 60 см", "", &mut sp).unwrap();
    assert_eq!(sp.price, 36.0);
    assert!(bind("X100 черный 70 см", "", &mut sp).is_err());
    assert!(bind("X200 черный 60 см", "", &mut sp).is_err());
}

#[path = "tests_follow_replay.rs"]
mod replay;

#[test]
fn missing_price_or_condition_cannot_pass() {
    let mut it = item();
    it.price = 0.;
    assert!(crate::application::profit_calc::lowest(&it).is_none());
    for bad in ["黑色64G 券后价", "黑色64G 样品价", "黑色64G 海奇", "黑色64G 不支持刷机"] {
        let mut sp = example();
        sp.skus[1].spec = bad.to_string();
        assert!(bind(TARGET, "AISLPC", &mut sp).is_err());
    }
    let mut sp = example();
    sp.spec = sp.spec.replace("1GB DDR3", "1GB赠卡 DDR3");
    sp.product_name = sp.spec.clone();
    assert!(bind(TARGET, "AISLPC", &mut sp).is_err());
    assert!(bind("未知普通商品", "", &mut example()).is_err());
}
