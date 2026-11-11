//! Electron 模式 1688 货源采集实现。
//!
//! 复用已启动的 Electron 应用（通过 ElectronDriver RPC），在独立窗口中完成：
//! 打开 1688 会话 → 图搜结果页 → 检测登录 → 解析卡片 → 进详情页 → 抽取采购价/运费/尺寸/重量。
//!
//! 不启动本地 Chrome，与 CDP 实现共享 `SourceCollectorTrait` 接口与业务逻辑。
use crate::collector_port::SourceCollector;
use crate::electron_driver::ElectronDriver;
use crate::source_collector::{
    build_1688_image_search_url, classify_image_search, parse_image_search_probe, SourceFindResult,
    SourceProduct, CHECK_1688_LOGIN_JS, PARSE_RESULT_JS,
};
use anyhow::{anyhow, Result};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

/// Electron 货源采集器：持有 ElectronDriver 引用，通过 RPC 控制 1688 窗口。
pub struct ElectronSourceCollector {
    driver: Arc<ElectronDriver>,
    /// 标记窗口是否已失效（导航失败或窗口崩溃后置为 true，后续调用直接返回错误）
    window_dead: std::sync::atomic::AtomicBool,
}

/// 图搜结果页的探测结局。
enum ProbeOutcome {
    /// 已解析到结果卡片（或页面明确「无结果」），可继续筛选取数。
    Ready(crate::source_collector::ImageSearchProbe),
    /// 页面停在 1688 登录页。
    Login,
    /// 探测期间收到用户取消。
    Cancelled,
    /// 10s 内始终没解析出结果卡片。
    Timeout,
}

impl ElectronSourceCollector {
    /// 在已启动的 Electron 会话中打开 1688 货源窗口，并注入 1688 cookie。
    pub async fn open(driver: Arc<ElectronDriver>, cookie: &str) -> Result<Self> {
        {
            let d: &ElectronDriver = &driver;
            d.source_open(cookie).await?;
        }
        Ok(ElectronSourceCollector {
            driver,
            window_dead: std::sync::atomic::AtomicBool::new(false),
        })
    }

    /// 标记窗口已失效
    fn mark_dead(&self) {
        self.window_dead
            .store(true, std::sync::atomic::Ordering::SeqCst);
        log::warn!("[1688][Electron] 货源窗口已标记为失效，后续调用将跳过");
    }

    /// 检查窗口是否已失效
    fn is_dead(&self) -> bool {
        self.window_dead.load(std::sync::atomic::Ordering::SeqCst)
    }

    fn clear_dead(&self) {
        self.window_dead
            .store(false, std::sync::atomic::Ordering::SeqCst);
    }

    /// 窗口级探测：还能响应 evaluate 就说明只是页面/网络抖动，窗口本身没崩。
    async fn window_is_gone(&self) -> bool {
        let d: &ElectronDriver = &self.driver;
        d.source_evaluate("document.readyState").await.is_err()
    }

    /// 只在窗口确实无法响应时置失效标记。旧实现把一次导航抖动也当成窗口死亡，
    /// 导致该任务后续每个 SKU 的 1688 通道整批跳过。
    async fn mark_dead_if_window_gone(&self) {
        if self.window_is_gone().await {
            self.mark_dead();
        }
    }

    /// 入口自愈：被标记失效的窗口先探活一次，能响应就清标记继续采集。
    async fn try_recover(&self) -> bool {
        if !self.is_dead() {
            return true;
        }
        if self.window_is_gone().await {
            return false;
        }
        self.clear_dead();
        println!("[1688][Electron] 货源窗口已恢复，清除失效标记");
        true
    }

    /// 等待货源窗口页面到达 complete 状态（最多 10 秒）。
    async fn wait_page_ready(&self) -> Result<()> {
        for _i in 1..=20 {
            let ready = {
                let d: &ElectronDriver = &self.driver;
                d.source_evaluate("document.readyState === 'complete'")
                    .await?
            };
            if ready.as_bool() == Some(true) {
                return Ok(());
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
        Err(anyhow!("货源窗口页面加载超时"))
    }

    /// 在 1688 详情页 URL 直接抽取 `SourceProduct`（供「添加货源」单条抓取）。
    ///
    /// 等价原 CDP 版 `extract_by_url` 逻辑（CDP 实现已删除）：导航到详情页 → 判登录 → 抽取详情。
    /// 复用已打开的 1688 货源窗口（由 `open` 调用 `source_open` 建立），不再单独拉起会话。
    pub async fn extract_by_url(&self, detail_url: &str) -> Result<SourceProduct> {
        if !self.try_recover().await {
            return Err(anyhow!("[1688][Electron] 货源窗口已失效，无法抽取详情"));
        }
        // 导航到目标 1688 详情页
        {
            let d: &ElectronDriver = &self.driver;
            if let Err(e) = d.source_navigate(detail_url).await {
                self.mark_dead_if_window_gone().await;
                return Err(anyhow!("进入 1688 详情页失败: {}", e));
            }
        }
        // 等待详情页渲染完成
        self.wait_page_ready().await?;
        // 登录态检测：未登录则无法抽取，直接报错
        let login = {
            let d: &ElectronDriver = &self.driver;
            d.source_evaluate(CHECK_1688_LOGIN_JS).await?
        };
        if login.as_bool() == Some(true) {
            return Err(anyhow!("[1688][Electron] 1688 未登录，无法抽取详情页"));
        }
        // 抽取详情
        self.extract_detail().await
    }

    /// 图搜入口：预热 1688 首页后导航到结果页（最多重试 3 次）。
    ///
    /// 返回 `Some(results)` 表示应直接把它当作本次采集结果返回（用户取消 / 导航彻底失败），
    /// `None` 表示页面已就绪，可继续解析。
    async fn open_image_search_page(
        &self,
        search_url: &str,
        cancel: &Arc<AtomicBool>,
    ) -> Option<Vec<SourceFindResult>> {
        // 预热：先回到 1688 首页建立/刷新登录态上下文，避免图片搜入口被风控直接中断
        // （ERR_ABORTED/ERR_FAILED 多为瞬时或 session 不新鲜导致，先访问入口页再跳目标可显著降低）。
        {
            let d: &ElectronDriver = &self.driver;
            let _ = d.source_navigate("https://www.1688.com/").await;
        }

        // 导航到图片搜索页：带重试。ERR_ABORTED 多为瞬时中断，重试可恢复；
        // 仅当重试全部失败才标记窗口失效（避免单次抖动拖垮整批采集）。
        let mut navigated = false;
        let mut last_err: Option<String> = None;
        for attempt in 1..=3u32 {
            if cancel.load(Ordering::Relaxed) {
                println!(
                    "[1688][Electron] 导航重试第{}次前收到取消信号，直接返回",
                    attempt
                );
                return Some(vec![]);
            }
            {
                let d: &ElectronDriver = &self.driver;
                match d.source_navigate(search_url).await {
                    Ok(_) => {
                        navigated = true;
                        break;
                    }
                    Err(e) => {
                        last_err = Some(e.to_string());
                        println!("[1688][Electron] 图搜页导航第{}次失败: {}", attempt, e);
                        tokio::time::sleep(std::time::Duration::from_secs(1)).await;
                    }
                }
            }
        }
        if !navigated {
            println!(
                "[1688][Electron] 页面异常: 导航 1688 图搜页失败(重试3次): {:?}",
                last_err
            );
            self.mark_dead_if_window_gone().await;
            return Some(vec![SourceFindResult::PageError(format!(
                "导航 1688 图搜页失败(重试3次): {:?}",
                last_err
            ))]);
        }
        None
    }

    /// 等待图搜结果页完成 SPA 渲染（最多 10s，每轮 500ms）。
    ///
    /// 命中结果卡片、明确无结果、或页面内容连续两轮稳定即返回；期间检出登录态则立即返回 `Login`。
    async fn wait_result_probe(&self, cancel: &Arc<AtomicBool>) -> ProbeOutcome {
        let mut prev_count: Option<u64> = None;
        let mut prev_body_len: Option<usize> = None;
        let mut stable_ticks = 0usize;
        const STABLE_THRESHOLD: usize = 50;
        const REQUIRED_STABLE_TICKS: usize = 2;

        for i in 1..=20 {
            if cancel.load(Ordering::Relaxed) {
                println!("[1688][Electron] 第{}次探测前收到取消信号，提前返回", i);
                return ProbeOutcome::Cancelled;
            }
            let login_res = {
                let d: &ElectronDriver = &self.driver;
                d.source_evaluate(CHECK_1688_LOGIN_JS).await
            };
            if let Ok(v) = login_res {
                if v.as_bool() == Some(true) {
                    return ProbeOutcome::Login;
                }
            }

            let parse_res = {
                let d: &ElectronDriver = &self.driver;
                d.source_evaluate(PARSE_RESULT_JS).await
            };
            match parse_res {
                Ok(v) => {
                    let p = parse_image_search_probe(&v);
                    let few: Vec<String> =
                        p.first_few_hrefs.iter().map(|s| truncate(s, 80)).collect();
                    println!(
                        "[1688][Electron] 第{}次探测：count={} firstHref={} firstFewHrefs={:?} stage={} noResult={} bodyTextLength={} title={} url={} sampleClasses={:?}",
                        i,
                        p.count,
                        truncate(&p.first_href, 120),
                        few,
                        p.stage,
                        p.no_result,
                        p.body_text_length,
                        truncate(&p.title, 80),
                        truncate(&p.url, 120),
                        p.sample_classes
                    );

                    if p.count > 0 && !p.first_href.is_empty() {
                        return ProbeOutcome::Ready(p);
                    }

                    if p.no_result {
                        return ProbeOutcome::Ready(p);
                    }

                    let stable = if let (Some(pc), Some(pl)) = (prev_count, prev_body_len) {
                        p.count == pc && p.body_text_length.abs_diff(pl) <= STABLE_THRESHOLD
                    } else {
                        false
                    };
                    if stable {
                        stable_ticks += 1;
                        if stable_ticks >= REQUIRED_STABLE_TICKS {
                            return ProbeOutcome::Ready(p);
                        }
                    } else {
                        stable_ticks = 0;
                    }
                    prev_count = Some(p.count);
                    prev_body_len = Some(p.body_text_length);
                }
                Err(e) => {
                    println!("[1688][Electron] 第{}次探测：解析脚本执行异常: {}", i, e);
                }
            }

            tokio::time::sleep(Duration::from_millis(500)).await;
        }

        ProbeOutcome::Timeout
    }

    /// 按相似度顺序逐条进入详情页抽取货源（只看前 `actual_count` 条）。
    async fn extract_top_results(
        &self,
        probe: &crate::source_collector::ImageSearchProbe,
        actual_count: usize,
        cancel: &Arc<AtomicBool>,
        gate: Option<&crate::application::sourcing_service::relevance::SourceGate>,
        target: usize,
    ) -> Vec<SourceFindResult> {
        let mut results: Vec<SourceFindResult> = Vec::with_capacity(actual_count);
        let mut accepted = 0usize;

        for (idx, href) in probe.first_few_hrefs.iter().take(actual_count).enumerate() {
            if cancel.load(Ordering::Relaxed) {
                println!(
                    "[1688][Electron] 处理第{}条详情页前收到取消信号，已处理{}条，提前返回",
                    idx + 1,
                    results.len()
                );
                break;
            }
            let detail_url = crate::source_collector::normalize_1688_url(href);
            println!(
                "[1688][Electron] 进入第 {}/{} 条详情页（相似度排名 {}）: {}",
                idx + 1,
                actual_count,
                idx + 1,
                truncate(&detail_url, 120)
            );

            {
                let d: &ElectronDriver = &self.driver;
                if let Err(e) = d.source_navigate(&detail_url).await {
                    println!(
                        "[1688][Electron] 页面异常: 进入第 {} 条详情页失败: {}",
                        idx + 1,
                        e
                    );
                    results.push(SourceFindResult::PageError(format!(
                        "进入第 {} 条详情页失败: {}",
                        idx + 1,
                        e
                    )));
                    continue;
                }
            }

            // 等待详情页渲染
            let _ = self.wait_page_ready().await;

            // 详情页图片策略失效（或撞反爬页只抽到空图）时，回落到结果页卡片图。
            // 结果页与详情页是同一张卡，兜底图不会串到别的商品。
            let fallback_image = probe.image_by_href.get(href).cloned().unwrap_or_default();
            let extract: Result<SourceProduct, String> = match self.extract_detail().await {
                Ok(mut sp) => {
                    if sp.image.is_empty() && !fallback_image.is_empty() {
                        println!(
                            "[1688][Electron] 第 {} 条详情未取到主图，改用结果页卡片图",
                            idx + 1
                        );
                        sp.image = fallback_image;
                    }
                    Ok(sp)
                }
                Err(e) => {
                    println!("[1688][Electron] 第 {} 条详情抽取失败: {}", idx + 1, e);
                    Err(format!("{}", e))
                }
            };

            let result = classify_image_search(false, probe.count, probe.no_result, href, extract);

            match &result {
                SourceFindResult::DetailExtractFailed { reason } => {
                    println!("[1688][Electron] 第 {} 条详情抽取失败: {}", idx + 1, reason);
                }
                SourceFindResult::Found(sp) => {
                    // 基础相关性闸门：不相关货源当场丢弃，不计入早停名额。
                    if let Some(reason) = gate.and_then(|g| g.reject_reason(sp)) {
                        println!(
                            "[1688][Electron] 第 {} 条货源不相关，丢弃 | 原因={} | 标题={}",
                            idx + 1,
                            reason,
                            truncate(&sp.spec, 60)
                        );
                        continue;
                    }
                    println!(
                        "[1688][Electron] 第 {} 条已找到货源: {} 价格={} 相似度排名={}",
                        idx + 1,
                        sp.spec,
                        sp.price,
                        idx + 1
                    );
                }
                SourceFindResult::PageError(reason) => {
                    println!("[1688][Electron] 第 {} 条页面异常: {}", idx + 1, reason);
                }
                _ => {}
            }

            results.push(result);
            if gate.is_some() && target > 0 {
                if let Some(last) = results.last() {
                    if matches!(last, SourceFindResult::Found(_)) {
                        accepted += 1;
                        if accepted >= target {
                            println!(
                                "[1688][Electron] 已攒够 {} 条合格货源，停止抓取剩余 {} 条候选详情页",
                                accepted,
                                actual_count - idx - 1
                            );
                            break;
                        }
                    }
                }
            }
        }

        println!(
            "[1688][Electron] 本次采集完成，共处理 {} 条结果，成功 {} 条",
            results.len(),
            results
                .iter()
                .filter(|r| matches!(r, SourceFindResult::Found(_)))
                .count()
        );

        results
    }

    /// 图搜主流程：开结果页 → 等渲染 → 取前 `limit` 条候选逐条抓详情。
    /// `gate` 存在时逐条做基础相关性判定并按 `target` 早停（见 trait 的 gated 方法）。
    async fn run_image_search(
        &self,
        main_image_url: &str,
        limit: usize,
        cancel: Arc<AtomicBool>,
        gate: Option<&crate::application::sourcing_service::relevance::SourceGate>,
        target: usize,
    ) -> Vec<SourceFindResult> {
        // 窗口已失效或已取消，快速返回，避免继续调用已崩溃的窗口或执行无意义操作
        if !self.try_recover().await {
            println!("[1688][Electron] 货源窗口已失效且无法恢复，跳过本次采集");
            return vec![SourceFindResult::PageError("货源窗口已失效".to_string())];
        }
        if cancel.load(Ordering::Relaxed) {
            println!("[1688][Electron] 入口收到取消信号，直接返回");
            return vec![];
        }

        let search_url = build_1688_image_search_url(main_image_url, None, None, None);
        println!(
            "[1688][Electron] 进入图片搜索页: {}",
            truncate(&search_url, 120)
        );

        if let Some(early) = self.open_image_search_page(&search_url, &cancel).await {
            return early;
        }

        // 等待 SPA 渲染：先判登录页，再判结果卡片
        let probe = match self.wait_result_probe(&cancel).await {
            ProbeOutcome::Cancelled => return vec![],
            ProbeOutcome::Login => return vec![SourceFindResult::Ali1688NotLoggedIn],
            ProbeOutcome::Timeout => {
                println!("[1688][Electron] 页面异常: 图搜结果页渲染超时，未解析到结果卡片");
                return vec![SourceFindResult::PageError(
                    "图搜结果页渲染超时，未解析到结果卡片".to_string(),
                )];
            }
            ProbeOutcome::Ready(p) => p,
        };

        if probe.count == 0 || probe.no_result || probe.first_few_hrefs.is_empty() {
            return vec![SourceFindResult::ImageSearchNoResult];
        }

        // 按相似度取前 limit 条结果（1688 返回的 first_few_hrefs 已是按相关度排序）
        let limit = if limit < 1 { 1 } else { limit };
        let actual_count = probe.first_few_hrefs.len().min(limit);

        // 结果数量不足时的日志
        if probe.first_few_hrefs.len() < limit {
            println!(
                "[1688][Electron] 图搜结果仅 {} 条，不足配置的 {} 条，将采集全部可用结果",
                probe.first_few_hrefs.len(),
                limit
            );
        }

        println!(
            "[1688][Electron] 命中结果卡片 {} 个，按相似度取前 {} 条进入详情页抽取",
            probe.count, actual_count
        );

        self.extract_top_results(&probe, actual_count, &cancel, gate, target)
            .await
    }
}

#[async_trait::async_trait]
impl SourceCollector for ElectronSourceCollector {
    async fn search_and_extract_by_url(
        &self,
        main_image_url: &str,
        top_x: usize,
        cancel: Arc<AtomicBool>,
    ) -> Vec<SourceFindResult> {
        self.run_image_search(main_image_url, top_x, cancel, None, 0)
            .await
    }

    async fn search_and_extract_gated(
        &self,
        main_image_url: &str,
        candidate_limit: usize,
        target: usize,
        cancel: Arc<AtomicBool>,
        gate: Option<crate::application::sourcing_service::relevance::SourceGate>,
    ) -> Vec<SourceFindResult> {
        self.run_image_search(main_image_url, candidate_limit, cancel, gate.as_ref(), target)
            .await
    }

    async fn extract_detail(&self) -> Result<SourceProduct> {
        log::info!("[1688详情][Electron] 开始抽取详情页数据");
        let raw = {
            let d: &ElectronDriver = &self.driver;
            // 使用专用 RPC：Electron 端已用 JSON.stringify 序列化，避免 structured clone 限制
            // 与 source_evaluate 不同，source_extract_detail 会对脚本做 try/catch 包装，
            // 内部抛错会结构化返回而不是让 executeJavaScript 整体失败。
            d.source_extract_detail().await?
        };
        // log::info!("[1688详情][Electron] 探针返回原始数据: {}", raw);

        // 打印调试信息，帮助定位提取失败原因
        if let Some(debug) = raw.get("debug") {
            if let Some(image_strategy) = debug.get("image_strategy").and_then(|v| v.as_str()) {
                log::info!("[1688详情][调试] 图片提取策略: {}", image_strategy);
            } else {
                log::warn!("[1688详情][调试] 图片提取策略: 未命中任何策略");
            }
            if let Some(candidates) = debug.get("image_candidates").and_then(|v| v.as_array()) {
                if !candidates.is_empty() {
                    log::info!("[1688详情][调试] 图片候选数: {}", candidates.len());
                }
            }
            if let Some(price_strategy) = debug.get("price_strategy").and_then(|v| v.as_str()) {
                log::info!("[1688详情][调试] 价格提取策略: {}", price_strategy);
            } else {
                log::warn!("[1688详情][调试] 价格提取策略: 未命中任何策略");
            }
            if let Some(weight_strategy) = debug.get("weight_strategy").and_then(|v| v.as_str()) {
                log::info!("[1688详情][调试] 重量提取策略: {}", weight_strategy);
            } else {
                log::warn!("[1688详情][调试] 重量提取策略: 未命中任何策略");
            }
            if let Some(dims_strategy) = debug.get("dims_strategy").and_then(|v| v.as_str()) {
                log::info!("[1688详情][调试] 尺寸提取策略: {}", dims_strategy);
            } else {
                log::warn!("[1688详情][调试] 尺寸提取策略: 未命中任何策略");
            }
            if let Some(moq_strategy) = debug.get("moq_strategy").and_then(|v| v.as_str()) {
                log::info!("[1688详情][调试] MOQ提取策略: {}", moq_strategy);
            } else {
                log::warn!("[1688详情][调试] MOQ提取策略: 未命中任何策略");
            }

            // 打印原始文本，便于调试
            if let Some(raw_prices) = debug.get("raw_price_texts").and_then(|v| v.as_array()) {
                log::info!("[1688详情][调试] 原始价格文本: {:?}", raw_prices);
            }
            if let Some(raw_weights) = debug.get("raw_weight_texts").and_then(|v| v.as_array()) {
                log::info!("[1688详情][调试] 原始重量文本: {:?}", raw_weights);
            }
            if let Some(raw_dims) = debug.get("raw_dims_texts").and_then(|v| v.as_array()) {
                log::info!("[1688详情][调试] 原始尺寸文本: {:?}", raw_dims);
            }
            if let Some(errors) = debug.get("errors").and_then(|v| v.as_array()) {
                if !errors.is_empty() {
                    log::warn!("[1688详情][调试] JS执行错误: {:?}", errors);
                }
            }
        }

        let sp = SourceProduct::from_detail_json(&raw);
        // 主图缺失时显式告警，但不阻塞后续字段解析
        if sp.image.is_empty() {
            log::warn!("[1688详情][Electron] 未提取到商品主图，链接={}", sp.link);
        }
        // 严格模式：SKU 明细（具体价格/起批数）为空时告警，便于发现探针失效或页面结构变更
        if sp.skus.is_empty() {
            log::warn!(
                "[1688详情][Electron] 未提取到任何 SKU 明细（具体价格/起批数）。可能为单规格商品，或 1688 页面结构变更导致探针失效，需排查 extract_detail.js 的 SKU 选择器。链接={}",
                sp.link
            );
        } else {
            log::info!(
                "[1688详情][Electron] 解析到 {} 个 SKU 明细（最低价 ¥{:.2} / 最小起批 {} 件）",
                sp.skus.len(),
                sp.price,
                sp.moq
            );
        }
        log::info!(
            "[1688详情][Electron] 解析完成: 标题={}, 价格={}, 运费={}, 重量={}kg, 尺寸={}x{}x{}cm, MOQ={}, 主图={}",
            sp.spec,
            sp.price,
            sp.freight_price,
            sp.weight_kg,
            sp.length_cm,
            sp.width_cm,
            sp.height_cm,
            sp.moq,
            if sp.image.is_empty() { "无" } else { "有" }
        );
        Ok(sp)
    }

    async fn close(&mut self) {
        let d: &ElectronDriver = &self.driver;
        let _ = d.source_close().await;
    }
}

/// 按字符数截断字符串，过长时加省略号。
fn truncate(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        s.to_string()
    } else {
        format!("{}...", s.chars().take(n).collect::<String>())
    }
}
