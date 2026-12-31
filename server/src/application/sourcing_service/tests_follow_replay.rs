use super::*;
use crate::application::offer_stats::FollowOffer;
use crate::application::profit_calc::{follow_deal, lowest};

fn g7() -> RawOzonItem {
    RawOzonItem {
        sku: 3089767016,
        title: "Портативная игровая приставка G7 / Ретро игры / Консоль с играми от Nintendo NES"
            .into(),
        brand: "无品牌".into(),
        price: 2269.,
        follow_lowest: 1125.,
        maozi: Some(MaoziPanelData {
            rfbs_commission_rates: vec![0.125],
            ad_spend_ratio: 0.0144,
            ..Default::default()
        }),
        weight_kg: 0.148,
        pdp: Some(crate::collectors::parse_pdp_fields(&json!({
            "characteristics":[{"name":"Цвет","value":"Светло-зеленый"}]
        }))),
        ..Default::default()
    }
}

fn offer(spec: &str) -> SourceProduct {
    SourceProduct::from_detail_json(&json!({
        "spec":"跨境掌上游戏机超薄G7G5便携复古怀旧666合1高清彩色FC游戏卡片机",
        "moq_text":"1件起批","freight_text":"¥5",
        "skus":[{"spec":spec,"moq":1,"price":35,"stock":20}]
    }))
}

#[test]
fn g7_conflicting_minimum_color_and_model() {
    let it = g7();
    let target = item_target(&it);
    let mut sp = offer("G7单打3.5屏 混批500个起定/蓝色");
    assert_eq!(sp.skus[0].moq, 500);
    assert!(bind(&target, &it.brand, &mut sp).is_err());
    // 历史记录中数字起批字段错误，不能仅靠新探针。
    sp.moq = 1;
    sp.skus[0].moq = 1;
    assert!(bind(&target, &it.brand, &mut sp)
        .unwrap_err()
        .contains("批量"));
    let stored = json!({"title":it.title,"characteristics": {"raw":{"Цвет":"Светло-зеленый"}}});
    for spec in [
        "G7浅绿色保护壳",
        "G7单打3.5屏/蓝色",
        "G7绿色",
        "G5浅绿色",
        "G7浅绿 2台起订",
    ] {
        assert!(
            bind(&target, &it.brand, &mut offer(spec)).is_err(),
            "{spec}"
        );
        assert!(for_product(&stored, &mut offer(spec)).is_err());
    }
    let mut ok = offer("G7单打3.5屏/浅绿色");
    bind(&target, &it.brand, &mut ok).unwrap();
    for_product(&stored, &mut ok).unwrap();
    assert_eq!((ok.price, ok.moq), (35., 1));
}

#[tokio::test]
async fn g7_lowest_margin_even_when_task_uses_listing_price() {
    let mut it = g7();
    let mut sp = offer("G7单打3.5屏/浅绿色");
    sp.freight_price = 5.;
    let task = json!({"price_basis":"collection_price","min_profit_margin":0.20,"vat_rate":0.1803});
    let p = SourcingService::compute_insert_pricing(
        &task,
        &it,
        Some(&sp),
        0.148,
        0.,
        0.,
        0.,
        19.06,
        0.,
        0.125,
        0.0144,
        0.0815,
    );
    assert_eq!(p.price_basis, "follow_lowest");
    assert!((p.my_price - 91.69).abs() < 0.01);
    println!(
        "G7 固定运费复算：售价 {:.2}，利润 {:.2}，利润率 {:.4}",
        p.my_price,
        p.my_price * p.margin,
        p.margin
    );
    assert!(p.margin < 0.20);
    assert!((p.my_price * p.margin - 1.48).abs() < 0.02);
    let mut logs = vec![];
    let result = SourcingService::select_profitable_source(
        None,
        &it,
        &[SourceFindResult::Found(sp.clone())],
        "ogl",
        "auto",
        0.,
        0.,
        0.,
        0.0144,
        0.2,
        0.0815,
        "collection_price",
        "all",
        0.,
        0.,
        0.,
        0.1803,
        &mut logs,
    )
    .await;
    assert!(result.is_none(), "挂牌价可达标也不能放行低利润跟卖");
    assert_eq!(follow_deal(&it).effective_price.unwrap().to_f64(), 1125.);
    it.follow_offers
        .push(FollowOffer::new(1100., Default::default()));
    assert_eq!(lowest(&it), Some(1100.));
    it.follow_offers.clear();
    it.follow_lowest = 0.;
    assert!(follow_deal(&it).effective_price.is_none());
    let mut logs = vec![];
    assert!(SourcingService::select_profitable_source(
        None,
        &it,
        &[SourceFindResult::Found(sp)],
        "ogl",
        "auto",
        0.,
        0.,
        0.,
        0.05,
        0.2,
        0.0815,
        "collection_price",
        "all",
        0.,
        0.,
        0.,
        0.1803,
        &mut logs
    )
    .await
    .is_none());
    assert!(logs.iter().any(|l| l.contains("无有效最低跟卖价")));
}

#[test]
fn r36t_black_and_red_actual_rejections_and_attribute_controls() {
    // 本轮 5378771329：前后两条仅保留页面起批信息，不能用展示价代替单件报价。
    for minimum in [3, 2] {
        let mut sp = example();
        sp.moq = minimum;
        assert!(bind("CRT R36T/64GB черный", "CRT", &mut sp)
            .unwrap_err()
            .contains("起批"));
    }
    let mut gray = SourceProduct::from_detail_json(
        &json!({"spec":"1个 颜色：灰色 材质：塑料 （不带TF卡）R36T掌上游戏机Linux系统","moq_text":"1台起批","price_text":"0","stock_text":"1件"}),
    );
    assert!(bind("CRT R36T/64GB черный", "CRT", &mut gray).is_err());
    // 本轮 5907938521 返回的是螺丝，假设能单买也不能通过。
    assert!(bind(
        "AISLPC R36T 64 Гб красный",
        "AISLPC",
        &mut offer("GB798发黑活节螺丝")
    )
    .is_err());
    let mut product = json!({"title":"AISLPC R36T","brand":"AISLPC","characteristics_all":[{"name":"Цвет","value":"Черный"},{"name":"Объем встроенной памяти, ГБ","value":"64"}]});
    let mut sp = example();
    for_product(&product, &mut sp).unwrap();
    assert_eq!(sp.price, 88.5);
    product["characteristics_all"][1]["value"] = json!("256");
    assert!(for_product(&product, &mut sp).is_err());
}
