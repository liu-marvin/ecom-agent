//! 货源搜索与利润筛选：图搜找同款、单源利润评估编排、达标判定与批量入库。

use std::sync::atomic::AtomicBool;
use std::sync::Arc;

use crate::application::now_str;
use crate::application::profit_calc::SourceProfitInfo;
use crate::collector_port::SourceCollector;
use crate::collectors;
use crate::config;
use crate::source_collector::SourceFindResult;
use crate::tariff;

use super::relevance::{context_from_item, filter_sources};
use super::relevance_ai::AiRuntime;
use super::SourcingService;

impl SourcingService {
    /// 为单个 Ozon 商品在已打开的 1688 货源会话中找同款货源：
    /// 走「用 Ozon 主图 URL 构造 1688 imageAddress 图搜结果页 → 直接导航 → 解析」链路，零插件依赖。
    ///
    /// `cancel` 透传给底层采集器，使用户点击停止后可立即中断图搜/详情页导航。
    /// 返回完整结果列表，供调用方遍历并选择最优货源（如第一条利润达标者）。
    pub async fn find_sources_for_item(
        sc: &dyn SourceCollector,
        item: &collectors::RawOzonItem,
        top_x: usize,
        cancel: Arc<AtomicBool>,
        enable_ai: bool,
        runtime: Option<Arc<AiRuntime>>,
    ) -> Vec<SourceFindResult> {
        // 无主图 → 早返回，不触发搜索（B-1）
        if let Some(r) = Self::source_find_guard(item) {
            return vec![r];
        }
        // top_x 是「最终入库的合格货源条数」：先按倍率扩召回，采集循环内用
        // 基础规则逐条判定并早停（攒够 N 条合格即不再抓详情页），AI 信号采集后兜底。
        let candidate_limit = top_x
            .max(1)
            .saturating_mul(config::source_candidate_multiplier());
        let rel_cfg = config::relevance_config();
        let gate = if rel_cfg.enabled {
            Some(super::relevance::SourceGate::new(
                context_from_item(item, crate::exchange::current_rate()),
                rel_cfg,
            ))
        } else {
            None
        };
        let raw = sc
            .search_and_extract_gated(&item.image, candidate_limit, top_x.max(1), cancel, gate)
            .await;
        let (kept, logs) = Self::apply_relevance_gate(raw, item, enable_ai, runtime).await;
        for line in &logs {
            log::info!("{}", line);
        }
        take_top_sources(kept, top_x.max(1))
    }

    /// 主链路闸门：用 Ozon 商品上下文过滤候选，拒因与「价差重点排查」汇总一并写入日志。
    pub(crate) async fn apply_relevance_gate(
        raw: Vec<SourceFindResult>,
        item: &collectors::RawOzonItem,
        enable_ai: bool,
        runtime: Option<Arc<AiRuntime>>,
    ) -> (Vec<SourceFindResult>, Vec<String>) {
        let cfg = config::relevance_config();
        if !cfg.enabled {
            return (raw, Vec::new());
        }
        let ctx = context_from_item(item, crate::exchange::current_rate());
        let mut logs = Vec::new();
        let kept = filter_sources(raw, &ctx, &cfg, enable_ai, runtime, &mut logs).await;
        (kept, logs)
    }

    /// 兼容旧接口：返回最相关的一条货源。
    /// 主采集链路建议直接调用 find_sources_for_item 遍历多条，本函数保留供低频次调用方使用。
    #[allow(dead_code)]
    pub async fn find_source_for_item(
        sc: &dyn SourceCollector,
        item: &collectors::RawOzonItem,
        top_x: usize,
        cancel: Arc<AtomicBool>,
    ) -> SourceFindResult {
        Self::find_sources_for_item(sc, item, top_x, cancel, false, None)
            .await
            .into_iter()
            .next()
            .unwrap_or(SourceFindResult::ImageSearchNoResult)
    }

    /// 早期守卫（纯函数，可单测 B-1）：商品无主图 URL 时直接返回 `NoMainImage`，
    /// 不下载、不触发文件框异常。返回 `None` 表示应继续走 URL 传图主链路。
    pub fn source_find_guard(item: &collectors::RawOzonItem) -> Option<SourceFindResult> {
        if item.image.trim().is_empty() {
            Some(SourceFindResult::NoMainImage)
        } else {
            None
        }
    }

    /// 从多条 1688/拼多多 货源中筛选出利润达标者，并在提供 product_id 时将所有候选货源写入数据库。
    pub async fn select_profitable_source(
        product_id: Option<i64>,
        it: &collectors::RawOzonItem,
        sources: &[SourceFindResult],
        provider: &str,
        method: &str,
        domestic: f64,
        agent: f64,
        other: f64,
        adr: f64,
        min_pm: f64,
        rate: f64,
        price_basis: &str,
        pricing_scope: &str,
        // 随售价流失的损耗准备金/汇损缓冲与固定包材费，与入库定价同口径。
        return_reserve_rate: f64,
        fx_buffer_rate: f64,
        packaging_fee: f64,
        vat_rate: f64,
        logs: &mut Vec<String>,
    ) -> Option<Vec<SourceProfitInfo>> {
        // 空数据集：直接返回 None，避免后续无意义计算
        if sources.is_empty() {
            log::info!("sku={} 无货源候选，跳过利润判定", it.sku);
            return None;
        }

        // 类目佣金率 / 广告费率：来自商品（毛子 ERP 面板）或任务配置，全链路共享、逐源不变，
        // 故在循环外解析一次，避免每条货源重复走网络/面板。
        // 面板三档按 Ozon 售价分档（≤1500 / ≤5000 / >5000 ₽），不能取最大值。
        let ccr_from_panel = it
            .maozi
            .as_ref()
            .and_then(|m| tariff::pick_band_rate(&m.rfbs_commission_rates, it.price));
        let (ccr, ccr_source) = match ccr_from_panel {
            Some(r) => (r, "毛子ERP面板"),
            None => match Self::resolve_commission_rate(it) {
                Some(r) => (r, "本地费率表"),
                None => {
                    log::warn!(
                        "[佣金] sku={} 面板与本地费率表均未命中，按 0 计入（会高估利润）",
                        it.sku
                    );
                    (0.0, "未解析(0)")
                }
            },
        };
        let adr_resolved = it
            .maozi
            .as_ref()
            .and_then(|m| {
                if m.ad_spend_ratio > 0.0 {
                    Some(m.ad_spend_ratio)
                } else {
                    None
                }
            })
            .unwrap_or(adr);
        println!(
            "[1688][详细] sku={} 类目佣金率: {}% (来源: {}), 广告费率: {}%",
            it.sku,
            ccr * 100.0,
            ccr_source,
            adr_resolved * 100.0
        );
        // 采集 UI 走上面的 println，这里同步写结构化日志，便于按 source 检索
        // 面板/费率表/未解析三态以及 ccr==0 的异常商品。
        log::info!(
            "[佣金] sku={} ccr={:.2}% source={} adr={:.2}%",
            it.sku,
            ccr * 100.0,
            ccr_source,
            adr_resolved * 100.0
        );

        // 门槛判定的售价基准必须与入库定价是同一个 P：按任务「核价方式」解析一次，
        // 逐条货源复用。首采只有毛子面板的聚合跟卖值，没有逐卖家报价分布（offers 为空），
        // p25 等统计口径会自动回退平均天花板并留痕。
        // 注：basis_st.fallback 只是「空报价分布」标记；collection_price / follow_lowest
        // 直取口径下售价不受 offers 影响（语义澄清见报告「已知问题」，日志串按裁决 G 冻结）。
        let (basis_rub, basis_st) =
            Self::resolve_basis_rub_for_item(it, price_basis, pricing_scope);
        log::info!(
            "[定价] sku={} 核价方式={} 判定基准={:.2}₽ 回退={} 样本={}",
            it.sku,
            price_basis,
            basis_rub,
            basis_st.fallback,
            basis_st.sample
        );

        let mut results: Vec<SourceProfitInfo> = Vec::with_capacity(sources.len());

        for (rank, source) in sources.iter().enumerate() {
            match source {
                SourceFindResult::Found(sp) => {
                    if let Some(info) = Self::evaluate_one_source(
                        it,
                        sp,
                        rank + 1,
                        provider,
                        method,
                        domestic,
                        agent,
                        other,
                        adr_resolved,
                        rate,
                        min_pm,
                        ccr,
                        basis_rub,
                        return_reserve_rate,
                        fx_buffer_rate,
                        packaging_fee,
                        vat_rate,
                        logs,
                    ) {
                        let qualifies = info.qualifies;
                        let margin = info.profit_margin;
                        results.push(info);
                        if qualifies {
                            println!("[1688][详细] sku={} 第{}条货源利润达标", it.sku, rank + 1);
                        } else {
                            println!(
                                "[1688][丢弃] ❎ sku={} 第{}条货源利润不足: 利润率{:.2}% < 要求{:.2}%, 标题={}",
                                it.sku, rank + 1, margin * 100.0, min_pm * 100.0, it.title
                            );
                            logs.push(format!(
                                "[{}] 第{}条货源利润不足（利润率 {:.1}% < 要求 {:.1}%）: {}",
                                now_str(),
                                rank + 1,
                                margin * 100.0,
                                min_pm * 100.0,
                                it.title
                            ));
                        }
                    }
                }
                ref other => {
                    // 1688 与拼多多的结果会合并到同一个 Vec 里逐条判定，这里拿不到单条的
                    // 平台归属，因此只打状态标签、不打平台前缀（打 [1688] 会误导）。
                    println!(
                        "[货源] sku={} 第{}条货源结果: {}",
                        it.sku,
                        rank + 1,
                        other.status_tag()
                    );
                    if matches!(other, SourceFindResult::Ali1688NotLoggedIn) {
                        logs.push(format!(
                            "[{}] [1688] 1688 跳登录页，需刷新 a1688_cookie / 插件登录态",
                            now_str()
                        ));
                    }
                }
            }
        }

        // 判断是否存在至少一条达标货源。整体丢弃的语义保持不变（选品门槛），
        // 但日志必须能区分「某个平台整条没采到」和「两个平台都采到了但都没利润」。
        let breakdown = platform_breakdown(sources);
        let any_qualifies = results.iter().any(|r| r.qualifies);
        if !any_qualifies {
            println!(
                "[1688] sku={} 全部 {} 条货源均未达到利润要求，整体丢弃（{}）",
                it.sku,
                results.len(),
                breakdown
            );
            logs.push(format!(
                "[{}] 丢弃 ❎（{}条货源均无利润达标或无效，{}）: {}",
                now_str(),
                results.len(),
                breakdown,
                it.title
            ));
            return None;
        }

        println!(
            "[1688] sku={} 存在达标货源，共 {} 条候选结果（{}），准备批量处理",
            it.sku,
            results.len(),
            breakdown
        );

        // 若调用方提供了 product_id，则将所有候选货源（含未达标）持久化到 product_sources
        if let Some(pid) = product_id {
            let (success, failed) = Self::persist_source_results(pid, &results, logs).await;
            println!(
                "[1688] sku={} 批量写入货源完成：成功 {} 条，失败 {} 条",
                it.sku, success, failed
            );
        }

        Some(results)
    }
}

/// 只按「成功找到的货源」计数截取前 N 条；状态类结果（无主图/登录墙/抽取失败）
/// 不占入库名额，但要保留，供上层统计与告警。
pub(crate) fn take_top_sources(
    results: Vec<SourceFindResult>,
    top_x: usize,
) -> Vec<SourceFindResult> {
    let mut found = 0usize;
    results
        .into_iter()
        .filter(|r| match r {
            SourceFindResult::Found(_) => {
                found += 1;
                found <= top_x
            }
            _ => true,
        })
        .collect()
}

/// 按平台统计本轮货源候选数，供「全部不达标」与「准备批量处理」的日志使用。
///
/// 平台判定复用 `resolve_platform`：链接域名优先，缺失时回退采集器写入的字段。
/// 非 Found 结果记入「其他/失败」，便于看出是通道没产出还是产出后没利润。
pub(crate) fn platform_breakdown(sources: &[SourceFindResult]) -> String {
    let mut n1688 = 0usize;
    let mut npdd = 0usize;
    let mut other = 0usize;
    for s in sources {
        match s {
            SourceFindResult::Found(sp) => {
                match super::persistence::resolve_platform(sp).as_str() {
                    "1688" => n1688 += 1,
                    "pdd" => npdd += 1,
                    _ => other += 1,
                }
            }
            _ => other += 1,
        }
    }
    format!("1688={} pdd={} 其他/失败={}", n1688, npdd, other)
}
