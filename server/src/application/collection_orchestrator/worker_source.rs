//! `impl CollectionWorker`：逐条候选的货源搜索、利润筛选与入库，并触发素材增强。
//!
//! 跨模块调用的方法（`process_pending_items`）提升为 `pub(crate)`。

use std::sync::atomic::Ordering;

use crate::application::enrichment_orchestrator::EnrichmentOrchestrator;
use crate::application::now_str;
use crate::application::profit_calc::SourceProfitInfo;
use crate::application::sourcing_service::attempts::{self, ChannelOutcome};
use crate::application::sourcing_service::SourcingService;
use crate::collector_port::SourceCollector;
use crate::collectors;
use crate::source_collector::SourceFindResult;

use super::CollectionWorker;

impl CollectionWorker {
    /// 逐条处理本屏候选：货源搜索 → 利润筛选 → 入库。达标即停止本屏。
    pub(crate) async fn process_pending_items(&mut self, pending: Vec<collectors::RawOzonItem>) {
        for it in pending {
            if self.cancel_flag.load(Ordering::Relaxed) {
                self.logs.push(format!(
                    "[{}] 用户请求停止任务，中断当前 URL 货源处理",
                    now_str()
                ));
                break;
            }
            self.entered_sourcing += 1;
            let sku_started = std::time::Instant::now();
            let (source_results, outcomes) = self.gather_sources(&it).await;
            let source_count = source_results.len();

            log::info!("[sys] 货源利润判定 start...");
            let profit_started = std::time::Instant::now();
            let stored = if self.enable_ai {
                let eval_req = crate::application::sourcing_service::find_v2::SourceEvalRequest {
                    policy: &self.selection_policy,
                    gate_engine: &self.gate_engine,
                    provider: &self.provider,
                    method: &self.method,
                    domestic: self.domestic,
                    agent: self.agent,
                    other: self.other,
                    adr: self.adr,
                    rate: self.rate,
                    return_reserve_rate: crate::application::f(&self.task, "return_reserve_rate"),
                    fx_buffer_rate: crate::application::f(&self.task, "fx_buffer_rate"),
                    packaging_fee: crate::application::f(&self.task, "packaging_fee"),
                    vat_rate: crate::application::task_vat_rate(&self.task),
                };
                let picked_v2 = SourcingService::select_profitable_source_v2(
                    &it,
                    &source_results,
                    &eval_req,
                    &mut self.logs,
                );
                crate::log_latency(
                    it.sku,
                    "利润判定v2",
                    profit_started,
                    &format!("候选条数={} 达标={}", source_count, picked_v2.is_ok()),
                );
                match picked_v2 {
                    Ok(results) => self.store_profitable(&it, results, &outcomes, true).await,
                    Err(rejection) => {
                        self.post_gate_rejected += 1;
                        *self
                            .post_gate_by_code
                            .entry(rejection.reject_code.clone())
                            .or_insert(0) += 1;
                        let deal_str = match (rejection.deal_price_cny, rejection.deal_price_rub) {
                            (Some(c), Some(r)) => {
                                format!("¥{:.2}({:.0}₽,{})", c, r, rejection.deal_price_source)
                            }
                            (Some(c), None) => {
                                format!("¥{:.2}({})", c, rejection.deal_price_source)
                            }
                            _ => "-".to_string(),
                        };
                        let best_src_str = rejection
                            .best_sources
                            .first()
                            .map(|s| format!("¥{:.2}[{}]", s.price, s.platform))
                            .unwrap_or_else(|| "-".to_string());
                        let intl_str = rejection
                            .intl_shipping_cny
                            .map(|v| format!("¥{:.2}", v))
                            .unwrap_or_else(|| "-".to_string());
                        let be_str = rejection
                            .breakeven_price_cny
                            .map(|v| format!("¥{:.2}", v))
                            .unwrap_or_else(|| "-".to_string());
                        let profit_str = rejection
                            .expected_profit_cny
                            .map(|v| format!("¥{:.2}", v))
                            .unwrap_or_else(|| "-".to_string());
                        let margin_str = rejection
                            .expected_margin_at_deal
                            .map(|v| format!("{:.1}%", v * 100.0))
                            .unwrap_or_else(|| "-".to_string());
                        let msg = format!(
                            "[{}] [选品门禁][搜后拦截] sku={} code={} 原因={} | 成交价={} 最优采购={} 国际运费={} 保本价={} 预期净利={} 净利率={} 有效货源={}/{}条（{}）",
                            now_str(),
                            it.sku,
                            rejection.reject_code,
                            rejection.reject_reason,
                            deal_str,
                            best_src_str,
                            intl_str,
                            be_str,
                            profit_str,
                            margin_str,
                            rejection.evaluated_count,
                            source_count,
                            it.title
                        );
                        log::info!("{}", msg);
                        self.logs.push(msg);
                        let ctx = platform_spi::ExecutionContext::local_default();
                        if let Err(e) = crate::application::rejection_service::RejectionService::record_post_gate_rejection(
                            &ctx,
                            &self.task,
                            &it,
                            &self.selection_policy,
                            self.rate,
                            &rejection,
                        )
                        .await
                        {
                            log::warn!(
                                "[选品门禁] 搜后拦截记录落库失败 sku={} code={} err={}",
                                it.sku,
                                rejection.reject_code,
                                e
                            );
                        }
                        false
                    }
                }
            } else {
                // 「运行」(enable_ai=false)：完整保留原有挂牌/跟卖基准口径，无红海拦截。
                let price_basis = self
                    .task
                    .get("price_basis")
                    .and_then(|v| v.as_str())
                    .unwrap_or("collection_price");
                let pricing_scope = self
                    .task
                    .get("pricing_scope")
                    .and_then(|v| v.as_str())
                    .unwrap_or("cross_border");
                let picked = SourcingService::select_profitable_source(
                    None,
                    &it,
                    &source_results,
                    &self.provider,
                    &self.method,
                    self.domestic,
                    self.agent,
                    self.other,
                    self.adr,
                    self.min_pm,
                    self.rate,
                    price_basis,
                    pricing_scope,
                    crate::application::f(&self.task, "return_reserve_rate"),
                    crate::application::f(&self.task, "fx_buffer_rate"),
                    crate::application::f(&self.task, "packaging_fee"),
                    crate::application::task_vat_rate(&self.task),
                    &mut self.logs,
                )
                .await;
                crate::log_latency(
                    it.sku,
                    "利润判定",
                    profit_started,
                    &format!("候选条数={}", source_count),
                );
                match picked {
                    Some(results) => self.store_profitable(&it, results, &outcomes, false).await,
                    None => {
                        self.logs.push(format!(
                            "[{}] 丢弃 ❎（{}条货源均无利润达标或无效，{}）: {}",
                            now_str(),
                            source_results.len(),
                            crate::application::sourcing_service::find::platform_breakdown(
                                &source_results
                            ),
                            it.title
                        ));
                        false
                    }
                }
            };
            // stored 是 store_profitable() 返回的「任务累计达标」判定
            //（self.inserted >= self.target_count），不是「本 SKU 是否入库」；
            // 它为 true 时下方 break 才提前结束本屏。
            crate::log_latency(
                it.sku,
                "单SKU全链路",
                sku_started,
                &format!(
                    "货源条数={} 任务累计达标={} 可提前结束={}",
                    source_count, stored, stored
                ),
            );
            if stored {
                break;
            }
        }
    }

    /// 并行跑 1688 与拼多多两条货源通道，合并结果并按通道分别记账。
    ///
    /// 两个通道使用独立 Electron session（见 worker_setup 注释），互不阻塞；
    /// 用 `tokio::join!` 并发发起，避免「等 1688 完成再跑拼多多」的串行等待。
    async fn gather_sources(
        &mut self,
        it: &collectors::RawOzonItem,
    ) -> (Vec<SourceFindResult>, Vec<ChannelOutcome>) {
        // 每 SKU 前补齐启动时开窗失败的通道，避免整批商品永久缺一个平台。
        let ensure_started = std::time::Instant::now();
        self.ensure_source_channels().await;
        crate::log_latency(it.sku, "通道补齐ensure_source_channels", ensure_started, "");
        let show_overlay = self.show_overlay;
        let source_top_x = self.source_top_x;
        let pdd_top_x = self.pdd_top_x;
        let enable_ai = self.enable_ai;
        let ai_runtime = self.ai_runtime.clone();
        let cancel = self.cancel_flag.clone();
        // 取出通道引用（immutable，仅在并发 await 期间持有，之后释放，见下方 NLL 说明）。
        let sc_ref: Option<&dyn SourceCollector> = self.source_collector.as_deref();
        let pc_ref: Option<&dyn SourceCollector> = self.pdd_collector.as_deref();

        if show_overlay {
            self.overlay.update("1688 / 拼多多 图搜中…").await;
        }

        // 并发执行两条通道：不要求彼此等待，先完成先返回。
        // 计时日志用于验证「真并发」：两通道耗时接近总耗时才说明没被串行化。
        let started = std::time::Instant::now();
        println!(
            "[货源] sku={} 1688 与拼多多并发图搜开始（1688 {} 条 / 拼多多 {} 条）",
            it.sku,
            if sc_ref.is_some() { source_top_x } else { 0 },
            if pc_ref.is_some() { pdd_top_x } else { 0 }
        );
        let (r1688, rpdd) = tokio::join!(
            async {
                let ch_started = std::time::Instant::now();
                let ch_available = sc_ref.is_some();
                let r = match sc_ref {
                    Some(sc) => {
                        SourcingService::find_sources_for_item(
                            sc,
                            it,
                            source_top_x,
                            cancel.clone(),
                            enable_ai,
                            ai_runtime.clone(),
                        )
                        .await
                    }
                    None => Vec::new(),
                };
                crate::log_latency(
                    it.sku,
                    "1688通道",
                    ch_started,
                    &format!("结果条数={} 通道可用={}", r.len(), ch_available),
                );
                r
            },
            async {
                let ch_started = std::time::Instant::now();
                let ch_available = pc_ref.is_some();
                let r = match pc_ref {
                    Some(pc) => {
                        SourcingService::find_sources_for_item(
                            pc,
                            it,
                            pdd_top_x,
                            cancel.clone(),
                            enable_ai,
                            ai_runtime.clone(),
                        )
                        .await
                    }
                    None => Vec::new(),
                };
                crate::log_latency(
                    it.sku,
                    "拼多多通道",
                    ch_started,
                    &format!("结果条数={} 通道可用={}", r.len(), ch_available),
                );
                r
            },
        );
        crate::log_latency(
            it.sku,
            "并发图搜join总耗时",
            started,
            &format!("1688={}条 拼多多={}条", r1688.len(), rpdd.len()),
        );
        println!(
            "[货源] sku={} 并发图搜完成（耗时 {:.1}s）: 1688 {} 条 / 拼多多 {} 条",
            it.sku,
            started.elapsed().as_secs_f64(),
            r1688.len(),
            rpdd.len()
        );

        // 只对已启用的通道记终态：开关关闭的通道不写，避免被误记成「采集失败」。
        let mut outcomes = Vec::new();
        if sc_ref.is_some() {
            outcomes.push(attempts::summarize("1688", &r1688));
        }
        if pc_ref.is_some() {
            outcomes.push(attempts::summarize("pdd", &rpdd));
        }

        let mut all: Vec<SourceFindResult> = Vec::new();
        // 1688 通道记账
        for s in &r1688 {
            println!("[1688] sku={} 货源结果: {}", it.sku, s.log_prefix());
            self.stats.record(s);
        }
        all.extend(r1688);
        // 拼多多通道记账
        for s in &rpdd {
            println!(
                "[拼多多] sku={} 货源结果: {}",
                it.sku,
                s.log_prefix_with("拼多多")
            );
            self.pdd_stats.record(s);
        }
        all.extend(rpdd);
        (all, outcomes)
    }

    /// 入库达标货源并触发素材增强。返回 true 表示已达成目标入库数。
    async fn store_profitable(
        &mut self,
        it: &collectors::RawOzonItem,
        results: Vec<SourceProfitInfo>,
        outcomes: &[ChannelOutcome],
        use_v2_policy: bool,
    ) -> bool {
        let selected = results
            .iter()
            .find(|r| r.qualifies)
            .expect("已确认存在达标货源");
        println!(
            "[{}][入库] ✅ sku={} 存在达标货源（共{}条候选），准备写入数据库...",
            selected.source.platform,
            it.sku,
            results.len()
        );
        let db_started = std::time::Instant::now();
        let policy_opt = use_v2_policy.then_some(&self.selection_policy);
        let insert_res = SourcingService::insert_product_with_policy(
            &self.task,
            it,
            Some(&selected.source),
            selected.weight,
            selected.length,
            selected.width,
            selected.height,
            selected.intl_logistics,
            0.0, // OGL 官方费率已含尾程，不再使用 tail_logistics
            selected.category_commission_rate,
            selected.ad_fee_rate,
            policy_opt,
        )
        .await;
        crate::log_latency(
            it.sku,
            "入库写库insert_product",
            db_started,
            &format!("结果={}", if insert_res.is_ok() { "ok" } else { "err" }),
        );
        match insert_res {
            Ok((product_id, product_created)) => {
                // T4-2/4-3：AI 链路对入库商品计算蓝海评分并写回，供列表徽章展示。
                if self.enable_ai {
                    if let Err(e) = crate::application::rejection_service::RejectionService::score_and_write_product(product_id).await {
                        log::warn!("[蓝海评分] 商品 {} 评分写回失败: {}", product_id, e);
                    }
                }
                // 商品 ID 此时才存在，按平台落终态：后续补齐任务据此判断哪个平台需要重跑。
                // results 是本次真正写入 product_sources 的候选；通道有返回但全被闸门拒时
                // 记 no_result，而不是误记 found（否则该平台永远等不到补采）。
                let task_id = self.task.get("id").and_then(|v| v.as_i64()).unwrap_or(0);
                let written: Vec<String> = results
                    .iter()
                    .map(|r| {
                        let p = crate::application::sourcing_service::persistence::resolve_platform(
                            &r.source,
                        );
                        if p.is_empty() {
                            r.source.platform.clone()
                        } else {
                            p
                        }
                    })
                    .collect();
                let mut outcomes = outcomes.to_vec();
                for o in outcomes.iter_mut() {
                    let n = written
                        .iter()
                        .filter(|p| p.as_str() == o.platform.as_str())
                        .count() as i64;
                    attempts::mark_written(o, n);
                }
                attempts::record(product_id, task_id, &outcomes).await;
                println!(
                    "[{}][入库] sku={} 主商品记录已确认, product_id={}, 新建={}",
                    selected.source.platform, it.sku, product_id, product_created
                );
                let persist_started = std::time::Instant::now();
                let (success, failed) =
                    SourcingService::persist_source_results(product_id, &results, &mut self.logs)
                        .await;
                crate::log_latency(
                    it.sku,
                    "入库写库persist_source_results",
                    persist_started,
                    &format!("成功={} 失败={}", success, failed),
                );
                let enrich_res = EnrichmentOrchestrator::ensure_job(product_id).await;
                if enrich_res.get("ok").and_then(|v| v.as_bool()) != Some(true) {
                    log::warn!(
                        "[enrichment] 自动触发素材增强未成功: {}",
                        enrich_res
                            .get("error")
                            .and_then(|v| v.as_str())
                            .unwrap_or("unknown")
                    );
                } else {
                    log::info!("[enrichment] 已自动触发素材增强, product_id={}", product_id);
                }
                println!(
                    "[{}][成功] sku={} 写入 product_sources 完成：成功 {} 条，失败 {} 条",
                    selected.source.platform, it.sku, success, failed
                );
                if product_created {
                    self.inserted += 1;
                    self.persist_funnel_stats().await;
                } else {
                    self.logs.push(format!(
                        "[{}] [幂等] SKU {} 已存在，仅补写货源，不重复计数",
                        now_str(),
                        it.sku
                    ));
                }
                self.push_progress().await;
                if self.show_overlay {
                    self.overlay.update("命中货源").await;
                }
                self.inserted >= self.target_count as i64
            }
            Err(e) => {
                println!("[1688][失败] sku={} 写入数据库失败: {}", it.sku, e);
                log::error!("[入库] 商品插入失败: {}", e);
                self.logs.push(format!(
                    "[{}] [入库] 商品插入失败（跳过）: {} | 错误: {}",
                    now_str(),
                    it.title,
                    e
                ));
                false
            }
        }
    }
}
