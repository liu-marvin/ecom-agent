//! 仅手动运行：用真实详情页验证缺价补采，历史货源仅供试算，不写商品库。
use super::*;
use crate::application::{profit_calc, sourcing_service::SourcingService};
use crate::browser_driver::ego_lite::EgoLiteDriver;
use crate::source_collector::SourceProduct;

#[tokio::test]
#[ignore = "需要已登录的毛子面板和实际网络"]
async fn handheld_live_follow() {
    let mut config = crate::config::browser_driver_config();
    config.egolite_space_name = "handheld-follow-validation".into();
    config.egolite_timeout_ms = 90000;
    config.egolite_keep_pages = false;
    let driver = Arc::new(EgoLiteDriver::launch(&config).await.unwrap());
    let mut passed = 0;
    let rate = crate::exchange::ensure_rate().await;
    for (sku, cost, freight, weight) in [
        (6684856585_i64, 108., 7., 0.324),
        (5249650090, 221.99, 0., 0.385),
        (4156557759, 85., 5., 0.500),
    ] {
        let item = collectors::RawOzonItem {
            sku,
            url: format!("https://www.ozon.ru/product/{sku}/"),
            ..Default::default()
        };
        let (tx, mut rx) = mpsc::channel(1);
        let job = spawn_pdp_enrich(driver.clone(), vec![item], 1, tx);
        let Some(Ok(it)) = rx.recv().await else { break };
        job.await.unwrap();
        println!(
            "核对 {sku} 主价={} 跟卖={} 卖家={} 月销={:?}",
            it.price,
            it.follow_lowest,
            it.follow_sellers,
            it.maozi.as_ref().map(|m| m.monthly_sales)
        );
        let Some(rub) = profit_calc::lowest(&it) else {
            continue;
        };
        let Some(m) = it.maozi.as_ref() else { continue };
        let Some(ccr) = crate::tariff::pick_band_rate(&m.rfbs_commission_rates, rub) else {
            continue;
        };
        let ad = if m.ad_spend_ratio > 0. {
            m.ad_spend_ratio
        } else {
            0.05
        };
        let sp = SourceProduct {
            price: cost,
            freight_price: freight,
            ..Default::default()
        };
        let intl = SourcingService::compute_intl_logistics(
            "ogl",
            "auto",
            weight,
            0.,
            0.,
            0.,
            rub,
            &mut vec![],
        );
        let task = serde_json::json!({"price_basis":"follow_lowest","vat_rate":0.1803,"min_profit_margin":0.2});
        let result = SourcingService::compute_insert_pricing(
            &task,
            &it,
            Some(&sp),
            weight,
            0.,
            0.,
            0.,
            intl,
            0.,
            ccr,
            ad,
            rate,
        );
        println!("试算 {sku} 核价={rub} 汇率={rate} 佣金={ccr} 广告={ad} 运费={intl} 售价={} 利润={} 利润率={}",result.my_price,result.competitor_profit,result.margin);
        if it.price > 0.
            && it.follow_lowest > 0.
            && rub == it.price.min(it.follow_lowest)
            && intl > 0.
            && rate > 0.
            && (result.my_price - rub * rate).abs() < 0.01
        {
            passed += 1;
        }
    }
    driver.close().await.unwrap();
    assert_eq!(passed, 3);
}
