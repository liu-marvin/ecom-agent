//! 已绑定单件货源的商品：用与重算相同的输入重放最低跟卖价，并标明与上次存储结果是否一致。
use super::{unit_quote, SourcingService};
use crate::application::offer_stats::product_quote;
use crate::persistence::repositories::{RusqliteSourceRepository, SourceRepository};
use crate::source_collector::SourceProduct;
use serde_json::{json, Value};

pub(crate) async fn read(pid: i64, p: &Value, task: &Value) -> Option<Value> {
    if p["price_basis"] != "follow_lowest" || p["my_price"].as_f64()? <= 0.0 {
        return None;
    }
    let rows = RusqliteSourceRepository::list_for_product(pid).await.ok()?;
    let mut selected = rows.iter().filter(|s| s.selected == 1);
    let source = selected.next()?;
    if selected.next().is_some() {
        return None;
    }
    let mut sp = SourceProduct::from(source);
    unit_quote::for_product(p, &mut sp).ok()?;
    let low = product_quote(p)?;
    let rate = crate::exchange::current_rate();
    let intl = p["intl_logistics"].as_f64()?;
    let ccr = p["category_commission_rate"].as_f64()?;
    let ad = p["ad_fee_rate"].as_f64()?;
    if rate <= 0.0 || intl <= 0.0 || ccr <= 0.0 {
        return None;
    }
    let eff = SourcingService::resolve_effective_attributes(p, &sp);
    let calc =
        SourcingService::compute_recompute_pricing(&sp, p, task, &eff, ccr, ad, intl, 0., rate);
    let sale = low * rate;
    let margin = crate::profit::actual_margin_at(sale, &calc.costs);
    let matched = (sale - p["my_price"].as_f64()?).abs() < 0.005
        && (margin - p["profit_margin"].as_f64()?).abs() < 0.00005
        && (sp.price - p["source_price"].as_f64()?).abs() < 0.005;
    Some(
        json!({"sku":p["sku"],"source_id":source.id,"spec":sp.skus.iter().find(|s|s.selected).map(|s|s.spec.as_str()).unwrap_or(&sp.spec),
        "price_rub":low,"exchange_rate":rate,"shipping_weight_kg":eff.weight.max(sp.weight_kg),
        "inputs":calc.costs,"result":crate::profit::profit_at_price(sale,&calc.costs),"matches_saved":matched}),
    )
}
