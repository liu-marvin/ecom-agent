//! 复核刚采集的详情快照。默认只试算；仅明确传入本地任务编号时保存达标商品。无刊登能力。
use ai_tool_core::{
    application::{
        sourcing_service::{
            relevance::{context_from_item, SourceGate},
            SourcingService,
        },
        task_service::TaskService,
    },
    collectors,
    source_collector::{SourceFindResult, SourceProduct},
};
use serde_json::Value;

#[tokio::main]
async fn main() -> Result<(), String> {
    ai_tool_core::egress::enforce_direct_egress();
    let snap: Value = serde_json::from_reader(std::io::stdin()).map_err(|e| e.to_string())?;
    let sku = snap["sku"].as_i64().ok_or("缺 SKU")?;
    let url = format!("https://www.ozon.ru/product/{sku}/");
    let mut it = collectors::RawOzonItem {
        sku,
        url,
        title: snap["title"].as_str().unwrap_or_default().into(),
        price: snap["listing"].as_f64().unwrap_or_default(),
        image: snap["image"].as_str().unwrap_or_default().into(),
        ..Default::default()
    };
    let data = collectors::parse_maozi_panel_page(&snap["panel"])
        .remove(&sku)
        .ok_or("未取得同 SKU 面板")?;
    if data.monthly_sales <= 0
        || data.follow_lowest_rub <= 0.
        || it.price <= 0.
        || data.weight_g <= 0.
        || it.title.is_empty()
        || it.image.is_empty()
    {
        return Err("缺少有效的销量、双价格、图片、标题或重量".into());
    }
    collectors::apply_maozi_panel(&mut it, &data);
    it.maozi_panel_state = collectors::MaoziPanelState::Present;
    it.pdp = Some(collectors::parse_pdp_fields(&snap["detail"]));
    let rate = ai_tool_core::exchange::ensure_rate().await;
    let raw = &snap["source"];
    let sp = SourceProduct::from_detail_json(raw);
    if !sp.link.starts_with("https://detail.1688.com/offer/")
        || sp.skus.is_empty()
        || raw["freight_text"].as_str().unwrap_or_default().is_empty()
    {
        return Err("需提供真实 1688 详情页、规格行与运费".into());
    }
    if let Some(reason) =
        SourceGate::new(context_from_item(&it, rate), Default::default()).reject_reason(&sp)
    {
        return Err(reason);
    }
    let mut logs = vec![];
    let rows = SourcingService::select_profitable_source(
        None,
        &it,
        &[SourceFindResult::Found(sp)],
        "ogl",
        "auto",
        0.,
        0.,
        0.,
        0.05,
        0.20,
        rate,
        "follow_lowest",
        "all",
        0.,
        0.,
        0.,
        0.1803,
        &mut logs,
    )
    .await;
    let Some(q) = rows.as_ref().and_then(|v| v.iter().find(|q| q.qualifies)) else {
        return Err(logs.join(";"));
    };
    let sp = &q.source;
    println!("SKU={} 主价={} 跟卖={} 汇率={} 选中={:?} 单件={} 运费={} 重量={} 国际运费={} 佣金={} 广告={} 利润率={}",sku,it.price,it.follow_lowest,rate,sp.skus.iter().find(|s|s.selected).map(|s|&s.spec),sp.price,sp.freight_price,q.weight,q.intl_logistics,q.category_commission_rate,q.ad_fee_rate,q.profit_margin);
    if q.profit_margin < 0.20 || q.intl_logistics <= 0. || q.category_commission_rate <= 0. {
        return Err("门槛未通过".into());
    }
    let Some(id) = std::env::args().nth(1) else {
        return Ok(());
    };
    let task = TaskService::get(id.parse().map_err(|_| "需要任务编号")?)
        .await
        .ok_or("任务不存在")?;
    if task["price_basis"] != "follow_lowest"
        || task["min_profit_margin"].as_f64().is_none_or(|v| v < 0.2)
        || !task["target_urls"].to_string().contains(&sku.to_string())
    {
        return Err("任务与目标不匹配".into());
    }
    let (pid, new) = SourcingService::insert_product(
        &task,
        &it,
        Some(sp),
        q.weight,
        q.length,
        q.width,
        q.height,
        q.intl_logistics,
        0.,
        q.category_commission_rate,
        q.ad_fee_rate,
    )
    .await?;
    if !new {
        return Err("该任务重复 SKU，未写入".into());
    }
    let sid = SourcingService::insert_source_product(pid, sp, 1).await?;
    println!("入库商品编号={pid} 货源编号={sid}");
    Ok(())
}
