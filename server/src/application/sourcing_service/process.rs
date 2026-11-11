//! 单商品图搜结果处理：写入 product_sources，并对最相关货源重算主表定价。

use crate::persistence::repositories::{RusqliteSourceRepository, SourceRepository};
use crate::source_collector::SourceFindResult;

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
        results: Vec<SourceFindResult>,
        tag: &str,
        top_x: usize,
        collected: &mut i64,
        updated: &mut i64,
        skipped: &mut i64,
    ) {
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
