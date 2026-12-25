//! 单商品图搜结果处理：写入 product_sources，并对最相关货源重算主表定价。

use crate::persistence::repositories::{RusqliteSourceRepository, SourceRepository};
use crate::source_collector::{SourceFindResult, SourceProduct};

use serde_json::Value;

use super::relevance::filter_for_product_row;
use super::SourcingService;

/// 只有「本轮第 0 条 + 该商品此前没有被选货源」才置 selected=1。
///
/// 补齐链路按平台各跑一次 `process_product_sources`，若每个平台都把 rank=0
/// 置 1，同一商品会出现多条被选货源，且后跑的平台会覆盖主表定价。
pub(crate) fn should_select_source(rank: usize, has_selected: bool) -> i32 {
    if rank == 0 && !has_selected {
        1
    } else {
        0
    }
}

impl SourcingService {
    /// 处理单个商品的图搜结果：写入 product_sources，并对最相关（rank=0）货源重算主表定价。
    /// 通过可变计数器累加 collected/updated/skipped。
    pub(crate) async fn process_product_sources(
        pid: i64,
        product: &Value,
        task: &Value,
        mut results: Vec<SourceFindResult>,
        tag: &str,
        top_x: usize,
        collected: &mut i64,
        updated: &mut i64,
        skipped: &mut i64,
    ) {
        // 货源缺重量/尺寸时，从 Ozon 商品（product）回填再走闸门与写库：
        // 拼多多批发详情页不暴露重量/尺寸，若不回填直接写 NULL，会让国际运费与
        // 物流分档被系统性低估、PDD 利润被高估（2026-11-12 修复，用户确认 PDD 拿不到
        // 重量/尺寸，改由 Ozon 商品数据回填）。仅当货源侧缺值（<=0）且商品侧有值（>0）
        // 时才回填，不覆盖货源真实取得的数值；相关性尺寸/重量量级判定也因此在回填后
        // 拿到真实对比值。
        for res in &mut results {
            if let SourceFindResult::Found(sp) = res {
                // 终裁②配套① + 裁决 A/B/H：`[decision_snapshot]` 必须在 backfill 之前输出。
                // backfill_source_from_product 会把 Ozon 值固化进 sp 的 weight/dims，此处是唯一
                // 还能取到「回填前 .source.raw.* 原始值」的落点；product 是 collected_products
                // DB 行，decision_profit_margin 为覆盖前 DB 现值，非判定链 ProfitDecision.margin。
                // 独立纯文本前缀，不与批次 1 门禁键、三层定价日志前缀串台；两侧用 pid 关联。
                let snap = Self::build_decision_snapshot(pid, product, sp, task);
                log::info!(
                "[decision_snapshot] pid={} sku={} decision_profit_margin={} min_pm={} dom_decision={} dom_printed={} dom_insert={} intl_before={} tail_before={} effective_weight={} effective_provenance={} decision_input={}",
                pid,
                product["sku"],
                snap["decision_profit_margin"],
                snap["min_profit_margin"],
                snap["domestic_used"],
                snap["domestic_log_printed"],
                snap["cost"]["insert_domestic_used"],
                product["intl_logistics"],
                product["tail_logistics"],
                snap["effective"]["weight_kg"],
                snap["effective"]["provenance"]["weight"].as_str().unwrap_or("none"),
                snap,
            );
                backfill_source_from_product(sp, product);
            }
        }
        // 与主采集链路共用同一道相关性闸门，不相关货源在写库前直接丢弃。
        let results = filter_for_product_row(results, product, task, top_x).await;
        // 已有被选货源时本轮不置 selected=1，也不用本平台 rank=0 覆盖主表定价。
        // 查询失败时保守地视为「已有」，宁可少置 selected 也不制造两条被选货源。
        let has_selected = RusqliteSourceRepository::has_selected(pid)
            .await
            .unwrap_or_else(|e| {
                log::warn!(
                    "[货源] 商品 {} 查询被选货源失败: {}，本轮不置 selected",
                    pid,
                    e
                );
                true
            });
        for (rank, res) in results.into_iter().enumerate() {
            println!(
                "[{}] 商品 {} 图搜结果[{}]: {}",
                tag,
                pid,
                rank,
                res.log_prefix_with(tag)
            );
            // 4) 回写（失败保持 pending，不阻断）
            match res {
                SourceFindResult::Found(sp) => {
                    // 只在首个平台尚无被选货源时把 rank=0 置为 selected=1
                    let selected = should_select_source(rank, has_selected);
                    log::info!(
                        "[货源] 商品 {} 准备写入 product_sources，排名={}，selected={}，link={}",
                        pid,
                        rank,
                        selected,
                        sp.link
                    );
                    // 写入 product_sources；若写入失败则跳过，避免单条异常导致任务崩溃
                    match Self::insert_source_product(pid, &sp, selected).await {
                        Ok(inserted_id) => {
                            log::info!(
                                "[货源] 商品 {} 排名 {} 的货源已写入 product_sources (id={})",
                                pid,
                                rank,
                                inserted_id
                            );
                            println!(
                                "[1688] 商品 {} 排名 {} 的货源已写入 product_sources (id={})",
                                pid, rank, inserted_id
                            );
                            // 主表定价只跟随真正被选中的那条货源；第二个平台不覆盖。
                            if selected == 1 {
                                if let Err(e) =
                                    Self::recompute_source_pricing(product, task, &sp).await
                                {
                                    log::warn!(
                                        "[货源] 商品 {} 重算定价失败: {}，仍写入货源数据",
                                        pid,
                                        e
                                    );
                                    println!("[1688] 商品 {} 重算定价失败: {}", pid, e);
                                } else {
                                    log::info!("[货源] 商品 {} 主表定价已更新为排名 0 的货源", pid);
                                }
                            } else {
                                log::info!(
                                    "[货源] 商品 {} 排名 {} 的货源仅写入 product_sources，不覆盖主表定价",
                                    pid, rank
                                );
                            }
                            *collected += 1;
                            *updated += 1;
                        }
                        Err(e) => {
                            log::warn!(
                                "[货源] 商品 {} 写入 product_sources 失败: {}，保持 pending",
                                pid,
                                e
                            );
                            println!("[1688] 商品 {} 写入 product_sources 失败: {}", pid, e);
                            *skipped += 1;
                        }
                    }
                }
                ref other => {
                    log::warn!(
                        "[货源] 商品 {} 图搜结果[{}]: {}，保持 pending",
                        pid,
                        rank,
                        other.status_tag()
                    );
                    *skipped += 1;
                }
            }
        }
    }
}

/// 货源缺重量/尺寸时，从 Ozon 商品（`product` 行）回填。
///
/// 适用场景：拼多多批发详情页不暴露重量/尺寸，抽取落空为 0；1688 偶发解析失败也为 0。
/// 三条定价链的生效属性优先级由 `effective_dims`（商品 Ozon 值优先，缺值回退货源值）统一；
/// 本回填只把 Ozon 值**固化进落库数据**（供闸门对比与 product_sources 展示），避免库里
/// 重量/尺寸是 NULL 而重算时又临时回退导致数据不透明。仅当货源侧缺值（<=0）且商品侧
/// 有值（>0）时回填，绝不覆盖货源真实取得的数值。商品侧也为 0（Ozon 同样缺）时保持 0，
/// 由调用方按既有逻辑处理。
fn backfill_source_from_product(sp: &mut SourceProduct, product: &Value) {
    let pw = product
        .get("weight_kg")
        .and_then(|v| v.as_f64())
        .unwrap_or(0.0);
    let pl = product
        .get("length_cm")
        .and_then(|v| v.as_f64())
        .unwrap_or(0.0);
    let pw_w = product
        .get("width_cm")
        .and_then(|v| v.as_f64())
        .unwrap_or(0.0);
    let ph = product
        .get("height_cm")
        .and_then(|v| v.as_f64())
        .unwrap_or(0.0);
    let mut filled: Vec<&str> = Vec::new();
    if sp.weight_kg <= 0.0 && pw > 0.0 {
        sp.weight_kg = pw;
        filled.push("重量");
    }
    if sp.length_cm <= 0.0 && pl > 0.0 {
        sp.length_cm = pl;
        filled.push("长");
    }
    if sp.width_cm <= 0.0 && pw_w > 0.0 {
        sp.width_cm = pw_w;
        filled.push("宽");
    }
    if sp.height_cm <= 0.0 && ph > 0.0 {
        sp.height_cm = ph;
        filled.push("高");
    }
    if !filled.is_empty() {
        log::info!(
            "[货源] 平台={} 缺{}，已从 Ozon 商品回填（重量={}kg 尺寸={}x{}x{}cm）",
            sp.platform,
            filled.join("/"),
            sp.weight_kg,
            sp.length_cm,
            sp.width_cm,
            sp.height_cm
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn sample_sp(platform: &str) -> SourceProduct {
        SourceProduct {
            platform: platform.to_string(),
            product_name: "x".into(),
            spec: "x".into(),
            image: String::new(),
            description: String::new(),
            images: vec![],
            monthly_sales: 0,
            price: 1.0,
            stock: 0,
            moq: 1,
            link: String::new(),
            freight_price: 0.0,
            weight_kg: 0.0,
            length_cm: 0.0,
            width_cm: 0.0,
            height_cm: 0.0,
            shipping_time: String::new(),
            reference_images: vec![],
            skus: vec![],
        }
    }

    #[test]
    fn test_backfill_pdd_missing_weight_dims_from_ozon() {
        let mut sp = sample_sp("pdd");
        let product = json!({
            "weight_kg": 0.5,
            "length_cm": 10.0,
            "width_cm": 8.0,
            "height_cm": 5.0,
        });
        backfill_source_from_product(&mut sp, &product);
        assert_eq!(sp.weight_kg, 0.5);
        assert_eq!(sp.length_cm, 10.0);
        assert_eq!(sp.width_cm, 8.0);
        assert_eq!(sp.height_cm, 5.0);
    }

    #[test]
    fn test_backfill_does_not_override_real_source_value() {
        let mut sp = sample_sp("1688");
        sp.weight_kg = 0.2;
        let product = json!({ "weight_kg": 0.5 });
        backfill_source_from_product(&mut sp, &product);
        assert_eq!(sp.weight_kg, 0.2, "货源真实取得的重量不得被 Ozon 覆盖");
    }

    #[test]
    fn test_backfill_skips_when_ozon_also_missing() {
        let mut sp = sample_sp("pdd");
        let product = json!({ "weight_kg": 0.0 });
        backfill_source_from_product(&mut sp, &product);
        assert_eq!(sp.weight_kg, 0.0, "Ozon 也无重量时保持缺值，不伪造");
    }
}
