use super::*;
use crate::domain::source::SourceSku;
#[test]
fn variant_bound_to_its_own_single_unit_and_lowest_price() {
    let parent = json!({"sku":1,"price":8000,"follow_lowest_price":6000,"title":"Портативная игровая приставка G7","brand":"无品牌"});
    let mut row = json!({"sku":"2","blackPrice":1250,"aspectValues":{"Цвет":"Светло-зеленый"},"follow_lowest_price":1125.0,"follow_status":"ok","weight_g":148,"length_mm":120,"width_mm":80,"height_mm":30});
    let sku = |spec: &str, price: f64| SourceSku {
        spec: spec.into(),
        price,
        moq: 1,
        stock: Some(10),
        selected: false,
    };
    let source = Source {
        platform: "1688".into(),
        id: 4,
        price: 9.,
        moq: 1,
        product_name: "G7复古掌机游戏机".into(),
        skus: vec![sku("G7蓝色", 9.), sku("G7浅绿色", 35.)],
        ..Default::default()
    };
    assert_eq!(
        assess(&parent, &mut row, None, &[source], 0.08),
        Err("缺少任务费用配置")
    );
    assert_eq!(row["purchase_price"], 35.);
    let t = target(&parent, &row);
    assert_eq!(t["follow_lowest_price"], 1125.);
    let sp = SourceProduct {
        price: 35.,
        ..Default::default()
    };
    let eff = SourcingService::resolve_effective_attributes(&t, &sp);
    let calc = |r: &Value| {
        SourcingService::compute_recompute_pricing(
            &sp,
            r,
            &json!({}),
            &eff,
            0.12,
            0.,
            10.,
            0.,
            0.08,
        )
        .competitor_profit
    };
    let a = calc(&t);
    let mut other = t.clone();
    other["follow_lowest_price"] = json!(500.);
    assert!(a > 0. && calc(&other) < 0.);
}

#[test]
fn no_follow_or_bulk_never_quotes_parent_cost() {
    let parent = json!({"source_price":78,"price":5800,"title":"Смарт часы женские"});
    let mut row = json!({"sku":"9","price":5068});
    let src = Source {
        platform: "1688".into(),
        moq: 2,
        price: 78.,
        ..Default::default()
    };
    assert!(assess(&parent, &mut row, None, &[], 0.08).is_err());
    row["follow_status"] = json!("ok");
    row["follow_lowest_price"] = json!(3328.);
    assert_eq!(
        assess(&parent, &mut row, None, &[src], 0.08),
        Err("商品起批量超过一件")
    );
    assert!(row["purchase_price"].is_null() && row["profit_cny"].is_null());
}

#[test]
fn variant_keyword_uses_model_then_brand_and_deduplicates() {
    use crate::source_collector::{merge_candidates, ImageSearchProbe};
    let ctx = crate::domain::relevance::RelevanceContext {
        title: "Смарт часы женские".into(),
        brand: "BESTTIME".into(),
        ..Default::default()
    };
    let gate = relevance::SourceGate::new(ctx, Default::default()).for_variant("银色");
    let (anchor, query) = gate.search_terms().unwrap();
    assert_eq!(query, "BESTTIME 智能手表");
    let mut a = ImageSearchProbe::default();
    a.first_few_hrefs = vec!["https://detail.1688.com/offer/123.html".into()];
    let mut b = ImageSearchProbe::default();
    let winner = "https://detail.1688.com/offer/234.html";
    b.first_few_hrefs = vec![
        winner.into(),
        "https://detail.1688.com/offer/123.html?spm=1".into(),
    ];
    b.card_title_by_href
        .insert(winner.into(), "BESTTIME 智能手表".into());
    merge_candidates(&mut a, b, &anchor);
    assert_eq!(a.first_href, winner);
    assert_eq!(a.count, 2);
}

#[test]
fn no_seller_can_still_find_source_but_never_use_display_price() {
    let p = json!({"title":"Портативная игровая приставка G7","brand":"无品牌"});
    let mut v = json!({"sku":"999","price":9999,"aspectValues":{"Цвет":"Серый"},"follow_status":"no-public-offers"});
    let sp = Source {
        id: 42,
        platform: "1688".into(),
        moq: 1,
        price: 2.,
        product_name: "G7复古掌机".into(),
        skus: vec![SourceSku {
            spec: "G7单人/灰色".into(),
            price: 41.8,
            stock: Some(5),
            moq: 1,
            selected: false,
        }],
        ..Default::default()
    };
    let result = assess(&p, &mut v, None, &[sp], 0.08);
    assert!(result.is_err());
    assert_eq!(v["purchase_price"], 41.8);
    assert!(v["profit_cny"].is_null() && v["margin"].is_null());
}

#[test]
fn recall_reuses_detail_not_color_and_filters_straps_before_limit() {
    use super::super::variant_recall::{Pool, Recall};
    let p = json!({"characteristics_all":[{"name":"Диагональ экрана, дюймы","value":"1,45"},
        {"name":"Разрешение экрана","value":"466×466"}]});
    let t = json!({"title":"Смарт часы женские"});
    let pool = Pool::default();
    let first = Recall::new(pool.clone(), &p, &t, "besttime".into());
    assert!(first.terms[0].1.contains("1.45 466x466"));
    first.record(
        "https://detail.1688.com/offer/123.html",
        &SourceProduct::default(),
    );
    let next = Recall::new(pool.clone(), &p, &t, "besttime".into());
    let mut probe = crate::source_collector::ImageSearchProbe::default();
    for (i, title) in [
        "重复",
        "适用于智能手表替换表带",
        "智能手表",
        "1.45寸466*466智能手表",
        "BESTTIME 智能手表",
    ]
    .iter()
    .enumerate()
    {
        let u = format!("https://detail.1688.com/offer/{}.html?spm=1", 123 + i);
        probe.first_few_hrefs.push(u.clone());
        probe.card_title_by_href.insert(u, title.to_string());
    }
    first.remember_query("同一关键字", &probe);
    assert!(next.cached_query("不同关键字").is_none());
    assert_eq!(next.cached_query("同一关键字").unwrap().first_few_hrefs.len(),5);
    next.rank(&mut probe);
    assert_eq!(probe.count, 3);
    assert!(probe.first_few_hrefs[0].contains("/127.html"));
    assert!(probe.first_few_hrefs[1].contains("/126.html"));
    assert_eq!(pool.rows().len(), 1);
}
