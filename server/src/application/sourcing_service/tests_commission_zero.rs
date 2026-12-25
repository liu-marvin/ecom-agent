//! 复现「采集箱类目佣金 / 广告率全为 0」的失败测试。
//! 修复前这些用例必须失败；修复后作为回归保护保留。
//!
//! 注意：其它测试会把 `DATA_DIR` 指向临时目录（`tests_support.rs`），
//! 因此这里只测不读磁盘的纯函数，避免用例间互相污染。
use super::*;
use crate::application::offer_stats::{DeliveryScope, FollowOffer};
use crate::application::profit_calc::InsertPricing;
use crate::tariff;
use serde_json::{json, Value};
use std::collections::HashMap;

fn tariffs_fixture() -> HashMap<String, Value> {
    HashMap::from([
        (
            "住宅和花园".to_string(),
            json!({"rfbs":[0.12,0.14,0.20],"fbp":[0.11,0.13,0.19]}),
        ),
        (
            "户外花园家具".to_string(),
            json!({"rfbs":[0.10,0.10,0.10],"fbp":[0.09,0.09,0.09]}),
        ),
    ])
}

/// 面板「类目」是路径串，末级不在费率表时须回退到精确命中的父级，
/// 否则整条佣金链断掉、静默写成 0。
#[test]
fn test_lookup_category_key_matches_path_parent() {
    let tariffs = tariffs_fixture();
    let matched = tariff::lookup_category_key(&tariffs, "住宅和花园/沥水篮");
    assert_eq!(matched.as_deref(), Some("住宅和花园"));
}

/// 末级在费率表中精确存在时必须采用末级，不能用父级大类费率。
#[test]
fn test_lookup_category_key_prefers_leaf_segment() {
    let tariffs = tariffs_fixture();
    let matched = tariff::lookup_category_key(&tariffs, "住宅和花园/户外花园家具");
    assert_eq!(matched.as_deref(), Some("户外花园家具"));
}

/// 无类目信息 / 未知类目不得伪造；禁止子串模糊匹配（防「篮」误配「篮球架」）。
#[test]
fn test_lookup_category_key_rejects_unknown_and_fuzzy() {
    let tariffs = tariffs_fixture();
    assert_eq!(tariff::lookup_category_key(&tariffs, ""), None);
    assert_eq!(
        tariff::lookup_category_key(&tariffs, "不存在的类目XYZ"),
        None
    );
    assert_eq!(tariff::lookup_category_key(&tariffs, "住宅和花园XYZ"), None);
    assert_eq!(tariff::rate_for_category("", "rfbs", 1000.0), None);
}

/// 面板 label 带后缀（插件真实渲染可能如此）时，佣金与广告率都应被解析出来。
#[test]
fn test_panel_fields_accepts_commission_and_ad_aliases() {
    let product = json!({
        "maozi_panel_json": r#"{"类目":"住宅和花园/沥水篮","rFBS佣金（按售价）":"12%14%20%","广告费占比（近30天）":"8.5%","月销量":"120"}"#
    });
    let pf = SourcingService::resolve_panel_fields(&product);
    assert!(
        pf.commission_rate.is_some(),
        "面板佣金率应被解析，实际 None"
    );
    assert!(pf.ad_rate.is_some(), "面板广告费率应被解析，实际 None");
}

/// 真实运行库快照：面板 JSON 完整、佣金 12%、广告率 3.19%，
/// 但 `category_commission_rate`/`ad_fee_rate` 落库为 0（时序：主采集早于面板数据）。
#[test]
fn test_panel_fields_parses_real_snapshot() {
    let product = json!({
        "maozi_panel_json": r#"{"SKU":"1874389945","类目":"爱好和创作/室内微缩拼装模型","rFBS佣金":"12%","广告费占比":"3.19%","月销量":"284","发货模式":"rFBS"}"#
    });
    let pf = SourcingService::resolve_panel_fields(&product);
    assert_eq!(pf.commission_rate, Some(0.12), "真实面板佣金 12% 应被解析");
    assert!(pf.ad_rate.is_some() && (pf.ad_rate.unwrap() - 0.0319).abs() < 1e-9);
}

/// 面板 JSON 缺失时，须能回退到已落库的面板派生列，否则重算会把费率抹成 0。
#[test]
fn test_panel_fields_falls_back_to_persisted_rates() {
    let product = json!({
        "maozi_panel_json": "",
        "rfbs_commission_rates": "[0.12]",
        "ad_spend_ratio": 0.0319
    });
    let pf = SourcingService::resolve_panel_fields(&product);
    assert_eq!(pf.commission_rate, Some(0.12));
    assert!(pf.ad_rate.is_some() && (pf.ad_rate.unwrap() - 0.0319).abs() < 1e-9);
}

/// G10a：面板与本地费率表都未命中时，重算不得把主采集已落库的非零
/// 佣金/广告率覆盖回 0（历史「全 0」的成因之一）。
#[test]
fn test_recompute_rates_keep_stored_nonzero_when_no_upstream_hit() {
    let product = json!({
        "sku": 1874389945,
        "category_name": "",
        "collection_price": 1290.0,
        "maozi_panel_json": "",
        "rfbs_commission_rates": "[]",
        "ad_spend_ratio": 0.0,
        "category_commission_rate": 0.12,
        "ad_fee_rate": 0.0319
    });
    let task = json!({});
    let panel = SourcingService::resolve_panel_fields(&product);
    assert_eq!(panel.commission_rate, None);
    assert_eq!(panel.ad_rate, None);
    let (ccr, adr) = SourcingService::resolve_recompute_rates(&product, &task, &panel);
    assert!((ccr - 0.12).abs() < 1e-9, "重算抹掉了已落库佣金: {}", ccr);
    assert!(
        (adr - 0.0319).abs() < 1e-9,
        "重算抹掉了已落库广告率: {}",
        adr
    );
}

/// 面板 JSON 缺失但派生列已落库时，重算必须用到派生列，而不是把费率归零。
#[test]
fn test_recompute_rates_uses_persisted_panel_columns() {
    let product = json!({
        "sku": 1874389945,
        "category_name": "",
        "collection_price": 1290.0,
        "maozi_panel_json": "",
        "rfbs_commission_rates": "[0.12]",
        "ad_spend_ratio": 0.0319,
        "category_commission_rate": 0.0,
        "ad_fee_rate": 0.0
    });
    let task = json!({});
    let panel = SourcingService::resolve_panel_fields(&product);
    let (ccr, adr) = SourcingService::resolve_recompute_rates(&product, &task, &panel);
    assert!((ccr - 0.12).abs() < 1e-9, "派生列佣金未生效: {}", ccr);
    assert!((adr - 0.0319).abs() < 1e-9, "派生列广告率未生效: {}", adr);
}

/// 优先级：面板值 > 任务配置/费率表 > 已落库值，面板有效时不得被旧值污染。
#[test]
fn test_recompute_rates_panel_takes_priority() {
    let product = json!({
        "sku": 1874389945,
        "category_name": "",
        "collection_price": 0.0,
        "maozi_panel_json": r#"{"rFBS佣金":"14%","广告费占比":"5%"}"#,
        "category_commission_rate": 0.12,
        "ad_fee_rate": 0.0319
    });
    let task = json!({"ad_fee_rate": 0.08});
    let panel = SourcingService::resolve_panel_fields(&product);
    let (ccr, adr) = SourcingService::resolve_recompute_rates(&product, &task, &panel);
    assert!((ccr - 0.14).abs() < 1e-9, "面板佣金应优先: {}", ccr);
    assert!((adr - 0.05).abs() < 1e-9, "面板广告率应优先: {}", adr);
}

/// 广告率第二优先级是任务配置（task_service 修复后用户设置不再被写成 0）。
#[test]
fn test_recompute_rates_falls_back_to_task_ad_rate() {
    let product = json!({
        "sku": 1874389945,
        "category_name": "",
        "collection_price": 0.0,
        "maozi_panel_json": "",
        "category_commission_rate": 0.0,
        "ad_fee_rate": 0.0319
    });
    let task = json!({"ad_fee_rate": 0.05});
    let panel = SourcingService::resolve_panel_fields(&product);
    let (ccr, adr) = SourcingService::resolve_recompute_rates(&product, &task, &panel);
    assert_eq!(ccr, 0.0, "无来源时佣金只能按 0 计（并有强告警）");
    assert!(
        (adr - 0.05).abs() < 1e-9,
        "任务广告率应优先于已存值: {}",
        adr
    );
}

/// rFBS 三档佣金必须按卢布售价选档（≤1500 / ≤5000 / >5000），不能 fold(max)。
/// 真实库曾因取最大值让 17/24 行高估佣金 2~4 个百分点。
#[test]
fn test_commission_band_picks_by_price() {
    let rates = vec![0.12, 0.14, 0.16];
    assert_eq!(tariff::pick_band_rate(&rates, 1497.0), Some(0.12));
    assert_eq!(tariff::pick_band_rate(&rates, 1649.0), Some(0.14));
    assert_eq!(tariff::pick_band_rate(&rates, 5901.0), Some(0.16));
    assert_eq!(tariff::pick_band_rate(&[], 1649.0), None, "空档位不得伪造");
    assert_eq!(
        tariff::pick_band_rate(&[0.12], 5901.0),
        Some(0.12),
        "插件简版只给单值时不得退化成 0"
    );
}

/// 重算链路读面板派生列时同样要按售价选档，否则主采集修好也会被重算改回最高档。
#[test]
fn test_panel_fields_picks_band_by_price() {
    let product = json!({
        "maozi_panel_json": "",
        "rfbs_commission_rates": "[0.12,0.14,0.16]",
        "collection_price": 1649.0,
        "ad_spend_ratio": 0.0
    });
    let pf = SourcingService::resolve_panel_fields(&product);
    assert_eq!(
        pf.commission_rate,
        Some(0.14),
        "1649₽ 应选第二档 14%%，实际 {:?}",
        pf.commission_rate
    );
}

/// 面板 JSON 里的三档同样按售价选档。
#[test]
fn test_panel_json_picks_band_by_price() {
    let product = json!({
        "maozi_panel_json": r#"{"rFBS佣金":"12%14%16%","广告费占比":"3.19%"}"#,
        "collection_price": 5901.0
    });
    let pf = SourcingService::resolve_panel_fields(&product);
    assert_eq!(pf.commission_rate, Some(0.16));
}

// ——— 列表页毛子 ERP 跟卖报价分布（webSellerList）贯通 ———

fn follow_offers_fixture() -> Vec<FollowOffer> {
    vec![
        FollowOffer::new(1200.0, DeliveryScope::CrossBorder),
        FollowOffer::new(1400.0, DeliveryScope::CrossBorder),
        FollowOffer::new(1600.0, DeliveryScope::CrossBorder),
        FollowOffer::new(1800.0, DeliveryScope::CrossBorder),
        FollowOffer::new(9000.0, DeliveryScope::Local),
    ]
}

/// 面板 JSON 里的逐卖家报价数组必须解析成带官方配送分类的 FollowOffer，
/// 不能只把「跟卖列表」当摘要字符串取卖家数。
#[test]
fn test_panel_fields_parse_follow_offers() {
    let raw = json!({
        "111111": {
            "类目": "爱好和创作/积木",
            "rFBS佣金": "12%",
            "follow_offers": [
                {"price": 1494.0, "scope": "cross_border", "seller": "A", "delivery": ""},
                {"price": 1786.0, "scope": "local", "seller": "B", "delivery": ""},
                {"price": 2458.0, "scope": "unknown", "seller": "C", "delivery": ""}
            ]
        }
    });
    let map = crate::collectors::parse_maozi_panel_page(&raw);
    let data = map.get(&111111).expect("面板应被解析");
    assert_eq!(data.follow_offers.len(), 3, "三条报价都应保留");
    assert_eq!(data.follow_offers[0].price, 1494.0);
    assert_eq!(data.follow_offers[0].scope, DeliveryScope::CrossBorder);
    assert_eq!(data.follow_offers[1].scope, DeliveryScope::Local);
    assert_eq!(data.follow_offers[2].scope, DeliveryScope::Unknown);
    assert_eq!(data.follow_offers[0].seller, "A");
}

/// 面板数据须把报价数组回写到 RawOzonItem，供判定与入库共用。
#[test]
fn test_apply_panel_writes_follow_offers_to_item() {
    let mut it = crate::collectors::RawOzonItem::default();
    let mut data = crate::collectors::MaoziPanelData::default();
    data.follow_offers = follow_offers_fixture();
    crate::collectors::apply_maozi_panel(&mut it, &data);
    assert_eq!(it.follow_offers.len(), 5, "报价数组应写入 item");
    assert_eq!(it.follow_offers[0].price, 1200.0);
}

/// 首采选 p25 时，判定/入库共用的基准解析必须真正用上列表页报价分布，
/// 而不是恒回退「(采集价 + 跟卖最低价)/2」。本地仓报价应被跨境过滤排除。
#[test]
fn test_insert_basis_uses_list_page_offers_instead_of_average_ceiling() {
    let mut it = crate::collectors::RawOzonItem::default();
    it.price = 3000.0;
    it.follow_lowest = 1000.0;
    it.follow_offers = follow_offers_fixture();
    let (basis, st) = SourcingService::resolve_basis_rub_for_item(&it, "p25", "cross_border");
    assert!(
        !st.fallback,
        "有报价分布时不得回退平均天花板: {:?}",
        st.reason
    );
    assert_eq!(st.sample, 4, "本地仓 9000₽ 应被跨境过滤排除");
    assert!(
        (1200.0..=1400.0).contains(&basis),
        "P25 应落在 1200~1400₽，实际 {}（平均天花板会是 2000₽）",
        basis
    );
}

/// 入库行必须带上 follow_offers_json，否则后续重算/核价弹窗读不到首采采到的分布。
#[test]
fn test_build_product_raw_persists_follow_offers_json() {
    let task = json!({"id": 92, "name": "测试任务"});
    let mut it = crate::collectors::RawOzonItem::default();
    it.sku = 111111;
    it.price = 2000.0;
    it.follow_offers = follow_offers_fixture();
    let pricing = InsertPricing {
        price_basis: "p25".to_string(),
        other: 0.0,
        source_price: 10.0,
        source_freight_price: 0.0,
        my_price: 100.0,
        margin: 0.3,
        competitor_profit: 0.0,
        source_status: "pending",
        pricing_decision: "market_ceiling".to_string(),
        pricing_warnings: "[]".to_string(),
        breakeven_price: 50.0,
        ..Default::default()
    };
    let raw = SourcingService::build_product_raw(&task, &it, None, &pricing, [0.0; 4], [0.0; 4]);
    let stored: Value = serde_json::from_str(raw["follow_offers_json"].as_str().unwrap_or("[]"))
        .unwrap_or(json!([]));
    let arr = stored.as_array().expect("follow_offers_json 应为数组");
    assert_eq!(arr.len(), 5, "5 条报价都应落库");
    assert_eq!(arr[0]["price"].as_f64(), Some(1200.0));
    assert_eq!(arr[0]["scope"].as_str(), Some("cross_border"));
}

/// 回归：入库 raw 的列名与值必须严格按位置对齐。
/// 历史 bug：brand 的三个值插在 listing_status 之后、列名却在数组末尾，
/// 导致 zip 后整段错位 3 位——SKU 落进 rating、URL 落进 review_count、
/// maozi 面板 JSON 落进 monthly_sales，前端显示为商品ID/链接/[object Object]。
#[test]
fn test_build_product_raw_columns_aligned() {
    let task = json!({"id": 7, "name": "对齐测试"});
    let mut it = crate::collectors::RawOzonItem::default();
    it.sku = 3417203486;
    it.url = "https://www.ozon.ru/product/x/".to_string();
    it.seo_url = "https://www.ozon.ru/product/x-seo/".to_string();
    it.rating = 4.8;
    it.review_count = 496;
    let pricing = InsertPricing {
        price_basis: "p25".to_string(),
        other: 0.0,
        source_price: 10.0,
        source_freight_price: 0.0,
        my_price: 100.0,
        margin: 0.3,
        competitor_profit: 0.0,
        source_status: "pending",
        pricing_decision: "market_ceiling".to_string(),
        pricing_warnings: "[]".to_string(),
        breakeven_price: 50.0,
        ..Default::default()
    };
    let raw = SourcingService::build_product_raw(&task, &it, None, &pricing, [0.0; 4], [0.0; 4]);

    assert_eq!(raw["sku"].as_i64(), Some(3417203486), "sku 必须落在 sku 列");
    assert_eq!(
        raw["rating"].as_f64(),
        Some(4.8),
        "评分必须落在 rating 列，不能是 SKU"
    );
    assert_eq!(
        raw["review_count"].as_i64(),
        Some(496),
        "评价数必须落在 review_count 列，不能是 URL"
    );
    assert_eq!(
        raw["ozon_url"].as_str(),
        Some("https://www.ozon.ru/product/x/")
    );
    assert_eq!(
        raw["pricing_decision"].as_str(),
        Some("market_ceiling"),
        "Bugfix 1: pricing_decision 必须写入 raw"
    );
    assert_eq!(
        raw["breakeven_price"].as_f64(),
        Some(50.0),
        "Bugfix 1: breakeven_price 必须写入 raw"
    );
    assert_eq!(raw["platform"].as_str(), Some("ozon"));
    assert_eq!(
        raw["seo_url"].as_str(),
        Some("https://www.ozon.ru/product/x-seo/")
    );
    assert_eq!(
        raw["price_basis"].as_str(),
        Some("p25"),
        "price_basis 不能被品牌值挤走"
    );
    assert_eq!(raw["brand"].as_str(), Some("无品牌"), "品牌必须在 brand 列");
}

/// 端到端冒烟：用真实 `server/data/ozon_tariffs.json` 验证路径类目能算出佣金率。
/// 依赖 DATA_DIR 指向真实数据目录，故标记 ignored 单独执行：
/// `cd server && cargo test --lib real_tariffs_smoke -- --ignored --nocapture`
#[test]
#[ignore]
fn test_real_tariffs_smoke() {
    let rate = tariff::rate_for_category("住宅和花园/沥水篮", "rfbs", 1000.0);
    assert!(
        rate.is_some() && (rate.unwrap() - 0.12).abs() < 1e-9,
        "真实费率表应命中 12%，实际 {:?}",
        rate
    );
}
