//! Electron 模式 1688 货源采集实现。
//!
//! 复用已启动的 Electron 应用（通过 ElectronDriver RPC），在独立窗口中完成：
//! 打开 1688 会话 → 图搜结果页 → 检测登录 → 解析卡片 → 进详情页 → 抽取采购价/运费/尺寸/重量。
//!
//! 不启动本地 Chrome，与 CDP 实现共享 `SourceCollectorTrait` 接口与业务逻辑。
use crate::browser_driver::BrowserDriver;
use crate::collector_port::SourceCollector;
use crate::source_collector::{
    build_1688_image_search_url, classify_image_search, parse_image_search_probe, SourceFindResult,
    SourceProduct, CHECK_1688_LOGIN_JS, PARSE_RESULT_JS,
};
use anyhow::{anyhow, Result};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

/// 探针经 `wrapSharedJs` 的 `ok:false` 错误通道回传的反爬标记；两端必须一致。
const ALI_BLOCK_MARK: &str = "反爬拦截页";
/// 详情请求间随机抖动的跨度；目标间隔下界由 `config::source_detail_interval_ms()` 给出。
/// 等间隔请求本身就是机器人特征，抖动不可去掉。
const ALI_DETAIL_INTERVAL_SPAN_MS: u64 = 3_000;
/// 连续命中反爬的冷却：45 → 90 → 180s 封顶，与拼多多一致。
const ALI_COOLDOWN_BASE_SECS: u64 = 45;
const ALI_COOLDOWN_MAX_SECS: u64 = 180;
/// 节流/冷却等待切片，保证用户取消不被长 sleep 卡住。
const ALI_WAIT_TICK: Duration = Duration::from_millis(500);

/// 进程级冷却截止时刻：worker 会话冷却会重建采集器实例，实例状态会归零，
/// 与拼多多 `PDD_LOGIN_PROMPT_MS` 同理必须放在进程级。
static ALI_BLOCK_UNTIL_MS: AtomicU64 = AtomicU64::new(0);
static ALI_BLOCK_STREAK: AtomicU32 = AtomicU32::new(0);

fn ali_now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn ali_jitter_seed() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.subsec_nanos() as u64)
        .unwrap_or(0)
}

/// 相邻两条详情请求**起点**之间的目标间隔（含导航 + 抽取耗时）。
///
/// 旧版无条件先 sleep [3s,7s) 再花 2~4s 处理，实际间隔 5~11s：慢导航会与
/// 长 sleep 叠成 10s+ 长尾，用户直观感受是「优化后反而更慢」。现改为按上一条
/// 请求起点补差，节奏仍随机且均值与旧版持平（默认 6.5~9.5s），只削掉长尾，
/// 不提高请求密度 —— 阿里「访问被拒绝」风控是提速的硬约束，不能靠删节流解决。
fn ali_detail_interval() -> Duration {
    Duration::from_millis(crate::config::source_detail_interval_ms())
        + Duration::from_millis(ali_jitter_seed() % ALI_DETAIL_INTERVAL_SPAN_MS)
}

/// 相邻两条详情请求还需补等多久：目标间隔减去「距上一条请求起点已过去的时间」。
/// 用起点计时，任何 continue 分支都不会漏记；首条不等待，已耗时超过目标时归零，
/// 不再让慢导航与固定长 sleep 叠加。
fn ali_detail_wait(last_request_at: Option<std::time::Instant>) -> Duration {
    match last_request_at {
        Some(t) => ali_detail_interval().saturating_sub(t.elapsed()),
        None => Duration::ZERO,
    }
}

/// O5：详情页抽出但没有任何可用商务字段的「空壳」货源，不再进入后续定价 /
/// 入库链路。任务 164 实测 13 次空明细；仅「重量=0」但仍有价格/SKU 的行
/// 按项目「缺失即 NULL」约定放行，交 O2 护栏处理，避免重演 O1 的缺值误杀。
/// 纯函数，可直接单测。
pub(crate) fn empty_shell_reason(sp: &SourceProduct) -> Option<String> {
    let has_price = sp.price > 0.0;
    let has_dims =
        sp.weight_kg > 0.0 || sp.length_cm > 0.0 || sp.width_cm > 0.0 || sp.height_cm > 0.0;
    if !has_price && !has_dims && sp.skus.is_empty() {
        Some("空壳货源（无价格/重量尺寸/SKU）".to_string())
    } else {
        None
    }
}

fn ali_block_remaining() -> Duration {
    let until = ALI_BLOCK_UNTIL_MS.load(Ordering::SeqCst);
    let now = ali_now_ms();
    if until <= now {
        Duration::ZERO
    } else {
        Duration::from_millis(until - now)
    }
}

/// 命中反爬后按连续次数指数退避；冷却期内入口排队等待，期间不发业务请求。
fn ali_block_start() {
    let streak = ALI_BLOCK_STREAK
        .fetch_add(1, Ordering::SeqCst)
        .saturating_add(1);
    let secs = (ALI_COOLDOWN_BASE_SECS << (streak - 1).min(2)).min(ALI_COOLDOWN_MAX_SECS);
    ALI_BLOCK_UNTIL_MS.store(ali_now_ms() + secs * 1_000, Ordering::SeqCst);
    log::info!(
        "event=ali_guard state=triggered streak={} mark={}",
        streak,
        ALI_BLOCK_MARK
    );
    log::warn!(
        "[1688] 连续第 {} 次命中反爬拦截，进入 {}s 冷却（期间不发业务请求）",
        streak,
        secs
    );
}

fn ali_block_reset() {
    // swap 与原先的 store(0) 等价；只在「确实从冷却态恢复」时落 clear，避免每次 Found 刷屏。
    let prev = ALI_BLOCK_STREAK.swap(0, Ordering::SeqCst);
    if prev > 0 {
        log::info!(
            "event=ali_guard state=clear streak=0 mark={}",
            ALI_BLOCK_MARK
        );
    }
}

fn is_ali_blocked_error(reason: &str) -> bool {
    reason.contains(ALI_BLOCK_MARK) || reason.contains("访问被拒绝")
}

/// 可取消的长等待：返回 false 表示等待期间收到取消信号。
async fn ali_sleep(dur: Duration, cancel: &AtomicBool) -> bool {
    let mut left = dur;
    while !left.is_zero() {
        if cancel.load(Ordering::Relaxed) {
            return false;
        }
        let step = left.min(ALI_WAIT_TICK);
        tokio::time::sleep(step).await;
        left = left.saturating_sub(step);
    }
    !cancel.load(Ordering::Relaxed)
}

/// 货源采集器：持有统一驱动引用，通过 RPC 控制 1688 窗口。
pub struct ElectronSourceCollector {
    driver: Arc<dyn BrowserDriver>,
    /// 标记窗口是否已失效（导航失败或窗口崩溃后置为 true，后续调用直接返回错误）
    window_dead: std::sync::atomic::AtomicBool,
}

fn needs_verification(title: &str, url: &str) -> bool {
    title.contains("验证码拦截") || title.contains("滑块验证") || url.contains("/_____tmd")
}

/// 图搜结果页的探测结局。
enum ProbeOutcome {
    /// 已解析到结果卡片（或页面明确「无结果」），可继续筛选取数。
    Ready(crate::source_collector::ImageSearchProbe),
    /// 页面停在 1688 登录页。
    Login,
    /// 人工验证未完成，不能记为无结果。
    Verification,
    /// 探测期间收到用户取消。
    Cancelled,
    /// 10s 内始终没解析出结果卡片。
    Timeout,
}

impl ElectronSourceCollector {
    /// 在已启动的 Electron 会话中打开 1688 货源窗口，并注入 1688 cookie。
    pub async fn open(driver: Arc<dyn BrowserDriver>, cookie: &str) -> Result<Self> {
        {
            let d: &dyn BrowserDriver = driver.as_ref();
            d.source_open(cookie).await?;
        }
        // O6：会话启动时打印一次实际节流配置，用于核对 6.5~9.5s 目标间隔基准。
        log::info!(
            "[1688] 节流配置 detail_interval_ms={} jitter_span_ms={}",
            crate::config::source_detail_interval_ms(),
            ALI_DETAIL_INTERVAL_SPAN_MS
        );
        Ok(ElectronSourceCollector {
            driver,
            window_dead: std::sync::atomic::AtomicBool::new(false),
        })
    }

    /// 标记窗口已失效
    fn mark_dead(&self) {
        self.window_dead
            .store(true, std::sync::atomic::Ordering::SeqCst);
        log::warn!("[1688] 货源窗口已标记为失效，后续调用将跳过");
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
        let d: &dyn BrowserDriver = self.driver.as_ref();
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
        log::info!("[1688] 货源窗口已恢复，清除失效标记");
        true
    }

    /// 等待货源窗口页面到达 complete 状态（最多 2 秒）。
    async fn wait_page_ready(&self) -> Result<()> {
        for _i in 1..=8 {
            let ready = {
                let d: &dyn BrowserDriver = self.driver.as_ref();
                d.source_evaluate("document.readyState === 'complete'")
                    .await?
            };
            if ready.as_bool() == Some(true) {
                return Ok(());
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
        Err(anyhow!("货源窗口页面加载超时"))
    }

    /// 在 1688 详情页 URL 直接抽取 `SourceProduct`（供「添加货源」单条抓取）。
    ///
    /// 等价原 CDP 版 `extract_by_url` 逻辑（CDP 实现已删除）：导航到详情页 → 判登录 → 抽取详情。
    /// 复用已打开的 1688 货源窗口（由 `open` 调用 `source_open` 建立），不再单独拉起会话。
    pub async fn extract_by_url(&self, detail_url: &str) -> Result<SourceProduct> {
        if !self.try_recover().await {
            return Err(anyhow!("[1688] 货源窗口已失效，无法抽取详情"));
        }
        // 导航到目标 1688 详情页
        {
            let d: &dyn BrowserDriver = self.driver.as_ref();
            if let Err(e) = d.source_navigate(detail_url).await {
                self.mark_dead_if_window_gone().await;
                return Err(anyhow!("进入 1688 详情页失败: {}", e));
            }
        }
        // 等待详情页渲染完成
        self.wait_page_ready().await?;
        // 登录态检测：未登录则无法抽取，直接报错
        let login = {
            let d: &dyn BrowserDriver = self.driver.as_ref();
            d.source_evaluate(CHECK_1688_LOGIN_JS).await?
        };
        if login.as_bool() == Some(true) {
            return Err(anyhow!("[1688] 1688 未登录，无法抽取详情页"));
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
            let d: &dyn BrowserDriver = self.driver.as_ref();
            let _ = d.source_navigate("https://www.1688.com/").await;
        }

        // 导航到图片搜索页：带重试。ERR_ABORTED 多为瞬时中断，重试可恢复；
        // 仅当重试全部失败才标记窗口失效（避免单次抖动拖垮整批采集）。
        let mut navigated = false;
        let mut last_err: Option<String> = None;
        for attempt in 1..=3u32 {
            if cancel.load(Ordering::Relaxed) {
                log::info!("[1688] 导航重试第{}次前收到取消信号，直接返回", attempt);
                return Some(vec![]);
            }
            {
                let d: &dyn BrowserDriver = self.driver.as_ref();
                match d.source_navigate(search_url).await {
                    Ok(_) => {
                        navigated = true;
                        break;
                    }
                    Err(e) => {
                        last_err = Some(e.to_string());
                        log::error!("[1688] 图搜页导航第{}次失败: {}", attempt, e);
                        tokio::time::sleep(std::time::Duration::from_secs(1)).await;
                    }
                }
            }
        }
        if !navigated {
            log::info!(
                "[1688] 页面异常: 导航 1688 图搜页失败(重试3次): {:?}",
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
        let mut handed_off = false;
        let mut prev_count: Option<u64> = None;
        let mut prev_body_len: Option<usize> = None;
        let mut stable_ticks = 0usize;
        const STABLE_THRESHOLD: usize = 50;
        const REQUIRED_STABLE_TICKS: usize = 2;

        for i in 1..=20 {
            if cancel.load(Ordering::Relaxed) {
                log::info!("[1688] 第{}次探测前收到取消信号，提前返回", i);
                return ProbeOutcome::Cancelled;
            }
            let login_res = {
                let d: &dyn BrowserDriver = self.driver.as_ref();
                d.source_evaluate(CHECK_1688_LOGIN_JS).await
            };
            if let Ok(v) = login_res {
                if v.as_bool() == Some(true) {
                    return ProbeOutcome::Login;
                }
            }

            let parse_res = {
                let d: &dyn BrowserDriver = self.driver.as_ref();
                d.source_evaluate(PARSE_RESULT_JS).await
            };
            match parse_res {
                Ok(v) => {
                    let p = parse_image_search_probe(&v);
                    if needs_verification(&p.title, &p.url) {
                        log::warn!("[1688] 搜索需人工验证，暂停后续请求");
                        if handed_off || self.driver.hand_off("请在 1688 完成搜索验证").await.is_err()
                            || self.driver.wait_for_control(0).await.is_err() {
                            return ProbeOutcome::Verification;
                        }
                        handed_off = true;
                        continue;
                    }
                    // let few: Vec<String> =
                    //     p.first_few_hrefs.iter().map(|s| truncate(s, 80)).collect();
                    // O6/O11：判据是 grep -cF 'sampleClasses'（不带级别前缀），
                    // 仅降 DEBUG 仍会被计入，故把高频诊断字面串从日志格式串移除并同时降级。
                    // 诊断值仍保留在 diag 返回值里交给 Rust，排障能力不丢失。
                    log::debug!(
                        "[1688] 第{}次探测：count={} firstHref={} stage={} noResult={} title={} url={}",
                        i,
                        p.count,
                        truncate(&p.first_href, 120),
                        p.stage,
                        p.no_result,
                        truncate(&p.title, 80),
                        truncate(&p.url, 120)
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
                    log::warn!("[1688] 第{}次探测：解析脚本执行异常: {}", i, e);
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
        let ch_started = std::time::Instant::now();
        let mut results: Vec<SourceFindResult> = Vec::with_capacity(actual_count);
        let mut accepted = 0usize;
        // 连续全拒早停：候选详情页连续 N 条被闸门拒绝即提前收工，与已攒合格货源数无关。
        // 判定只看 consecutive_rejects（旧注释「且尚无合格货源」与实现相反，已订正）。
        // 阈值可配（0 关闭），避免「图搜召回整体跑偏」时仍逐条跑满 30 个详情页。
        let early_stop_rejects = crate::config::source_early_stop_rejects();
        let mut consecutive_rejects = 0usize;
        // 以下两个计数仅用于耗时埋点汇总，不参与任何业务判定。
        let mut processed = 0usize;
        let mut dropped = 0usize;
        // 上一条详情请求的**起点**。用起点而非结束点计时，任何 continue 分支
        // （闸门拒绝 / 抽取失败）都不会漏记，补差始终准确。
        let mut last_request_at: Option<std::time::Instant> = None;
        // O5：JS 侧已按 href 字面去重；Rust 侧再按规范化 URL 折叠同一 offer 的
        // 变体链接（?spm= / 协议相对 / 大小写），避免重复详情页占掉节流名额。
        let candidates: Vec<String> = probe
            .first_few_hrefs
            .iter()
            .take(actual_count)
            .cloned()
            .collect();
        let hrefs = crate::source_collector::dedupe_probe_hrefs(&candidates);
        let deduped = candidates.len().saturating_sub(hrefs.len());
        let mut prescreened = 0usize;
        if deduped > 0 {
            log::info!(
                "[1688][预筛] 候选 {} 条折叠重复 offer {} 条，实际进入详情判定 {} 条",
                candidates.len(),
                deduped,
                hrefs.len()
            );
        }

        for (idx, href) in hrefs.iter().enumerate() {
            let remaining = hrefs.len() - idx - 1;
            if cancel.load(Ordering::Relaxed) {
                log::info!(
                    "[1688] 处理第{}条详情页前收到取消信号，已处理{}条，提前返回",
                    idx + 1,
                    results.len()
                );
                break;
            }
            // O5：结果页卡片粗预筛必须放在节流等待**之前**——被跳过的候选不产生
            // 请求，也不该占用 6.5~9.5s 的节流名额。只在同源可比时否决（价格量级 /
            // 品类族冲突），跨语言 token 零重合一律放行。
            let card_title = probe
                .card_title_by_href
                .get(href)
                .map(String::as_str)
                .unwrap_or("");
            let card_price = probe.card_price_by_href.get(href).copied().unwrap_or(0.0);
            if let Some(reason) = gate.and_then(|g| g.prescreen_card(card_title, card_price)) {
                prescreened += 1;
                log::info!(
                    "[1688][预筛] 第{}条结果页卡片跳过详情页 | 原因={} | 标题={}",
                    idx + 1,
                    reason,
                    truncate(card_title, 60)
                );
                continue;
            }
            // 相邻详情请求补差到目标间隔：保持请求密度不高于旧版（2026-11-12 阿里
            // 「访问被拒绝」是提速的硬约束，节流不能删），但不再让慢导航与固定长
            // sleep 叠加成 10s+ 长尾。首条之前的图搜结果页导航已耗时数秒，不再等。
            let wait = ali_detail_wait(last_request_at);
            let target_ms = wait.as_millis();
            let detail_interval_ms = crate::config::source_detail_interval_ms();
            let throttle_started = std::time::Instant::now();
            if !wait.is_zero() && !ali_sleep(wait, cancel.as_ref()).await {
                log::info!("[1688] 节流等待中收到取消信号，提前返回");
                break;
            }
            // O6：每详情 1 行节流心跳；waited_ms=0 && target_ms>0 表示节流被绕过。
            // 该层拿不到 Ozon SKU，sku 如实记 na，不臆造。
            log::info!(
                "event=ali_throttle target_ms={} waited_ms={} idx={} sku=na detail_interval_ms={}",
                target_ms,
                throttle_started.elapsed().as_millis(),
                idx + 1,
                detail_interval_ms
            );
            last_request_at = Some(std::time::Instant::now());
            processed += 1;
            let detail_url = crate::source_collector::normalize_1688_url(href);
            log::info!(
                "[1688] 进入第 {}/{} 条详情页（相似度排名 {}）: {}",
                idx + 1,
                actual_count,
                idx + 1,
                truncate(&detail_url, 120)
            );

            let nav_started = std::time::Instant::now();
            {
                let d: &dyn BrowserDriver = self.driver.as_ref();
                if let Err(e) = d.source_navigate(&detail_url).await {
                    crate::log_latency(
                        "-",
                        "1688-详情导航",
                        nav_started,
                        &format!("条序={}/{} 结果=失败", idx + 1, actual_count),
                    );
                    log::warn!("[1688] 页面异常: 进入第 {} 条详情页失败: {}", idx + 1, e);
                    results.push(SourceFindResult::PageError(format!(
                        "进入第 {} 条详情页失败: {}",
                        idx + 1,
                        e
                    )));
                    continue;
                }
            }
            crate::log_latency(
                "-",
                "1688-详情导航",
                nav_started,
                &format!("条序={}/{} 结果=成功", idx + 1, actual_count),
            );

            // 等待详情页渲染
            let ready_started = std::time::Instant::now();
            let _ = self.wait_page_ready().await;
            crate::log_latency(
                "-",
                "1688-详情等待就绪",
                ready_started,
                &format!("条序={}/{}", idx + 1, actual_count),
            );

            // 详情页图片策略失效（或撞反爬页只抽到空图）时，回落到结果页卡片图。
            // 结果页与详情页是同一张卡，兜底图不会串到别的商品。
            let fallback_image = probe.image_by_href.get(href).cloned().unwrap_or_default();
            let extract_started = std::time::Instant::now();
            let mut ali_blocked = false;
            let extract: Result<SourceProduct, String> = match self.extract_detail().await {
                Ok(mut sp) => {
                    if sp.image.is_empty() && !fallback_image.is_empty() {
                        log::info!("[1688] 第 {} 条详情未取到主图，改用结果页卡片图", idx + 1);
                        sp.image = fallback_image;
                    }
                    Ok(sp)
                }
                Err(e) => {
                    let reason = format!("{}", e);
                    ali_blocked = is_ali_blocked_error(&reason);
                    log::warn!("[1688] 第 {} 条详情抽取失败: {}", idx + 1, reason);
                    Err(reason)
                }
            };
            crate::log_latency(
                "-",
                "1688-详情抽取",
                extract_started,
                &format!(
                    "条序={}/{} 结果={}",
                    idx + 1,
                    actual_count,
                    if extract.is_ok() { "ok" } else { "err" }
                ),
            );

            let classify_started = std::time::Instant::now();
            let mut result =
                classify_image_search(false, probe.count, probe.no_result, href, extract);
            if ali_blocked {
                // 反爬页不能走 DetailExtractFailed / Found：必须明确记为页面异常并
                // 立刻停掉本轮，否则是在风控未解除的窗口里继续打请求，越撞越深。
                result = SourceFindResult::PageError(
                    "1688 反爬拦截页（访问被拒绝）：已停止本轮剩余详情页采集并进入冷却".to_string(),
                );
            }
            crate::log_latency(
                "-",
                "1688-结果分类",
                classify_started,
                &format!("条序={}/{}", idx + 1, actual_count),
            );

            match &result {
                SourceFindResult::DetailExtractFailed { reason } => {
                    log::info!("[1688] 第 {} 条详情抽取失败: {}", idx + 1, reason);
                }
                SourceFindResult::Found(sp) => {
                    // 基础相关性闸门：不相关货源当场丢弃，并计入连续拒绝早停名额
                    //（下方 consecutive_rejects += 1，旧注释「不计入」与实现相反，已订正）。
                    let gate_started = std::time::Instant::now();
                    // O5：空壳货源（无价格/重量尺寸/SKU）与闸门拒绝走同一条早停名额，
                    // 不再进入定价/入库链路；闸门已拒绝时不做重复检查。
                    if let Some(plan) = gate.and_then(|g|g.recall.as_ref()) {
                        if empty_shell_reason(sp).is_none() {
                            plan.record(href, sp);
                        }
                    }
                    let rejected = gate
                        .and_then(|g| g.reject_reason(sp))
                        .or_else(|| empty_shell_reason(sp));
                    crate::log_latency(
                        "-",
                        "1688-相关性闸门",
                        gate_started,
                        &format!(
                            "条序={}/{} 结果={}",
                            idx + 1,
                            actual_count,
                            if rejected.is_some() {
                                "拒绝"
                            } else {
                                "通过"
                            }
                        ),
                    );
                    if let Some(reason) = rejected {
                        log::info!(
                            "[1688] 第 {} 条货源不相关，丢弃 | 原因={} | 标题={}",
                            idx + 1,
                            reason,
                            truncate(&sp.spec, 60)
                        );
                        dropped += 1;
                        consecutive_rejects += 1;
                        if early_stop_rejects > 0 && consecutive_rejects >= early_stop_rejects {
                            // task_id / price_basis 需从任务上游透传；本层 extract_top_results
                            // 签名无此上下文，如实记 na 不臆造（透传属后续批次，本批零逻辑改动）。
                            log::info!(
                                "[1688][早停] 连续 {} 条候选全被相关性闸门拒绝（已攒合格 {} 条 / 目标 {} 条），判定剩余候选整体不相关；跳过剩余 {} 条详情页（阈值={}，可用 source.early_stop_rejects=0 关闭） task_id=na price_basis=na",
                                consecutive_rejects,
                                accepted,
                                target,
                                remaining,
                                early_stop_rejects
                            );
                            break;
                        }
                        continue;
                    }
                    log::info!(
                        "[1688] 第 {} 条已找到货源: {} 价格={} 相似度排名={}",
                        idx + 1,
                        sp.spec,
                        sp.price,
                        idx + 1
                    );
                }
                SourceFindResult::PageError(reason) => {
                    log::warn!("[1688] 第 {} 条页面异常: {}", idx + 1, reason);
                }
                _ => {}
            }

            if !ali_blocked && matches!(&result, SourceFindResult::Found(_)) {
                ali_block_reset();
            }
            results.push(result);
            if ali_blocked {
                ali_block_start();
                log::warn!(
                    "[1688] 命中反爬拦截，终止本次剩余 {} 条详情页采集；后续 SKU 入口会先冷却",
                    remaining
                );
                break;
            }
            // 只有「被闸门拒绝」才累加连续拒因；被拒条目走 continue 不会到这里，
            // 因此能走到 push 的一律清零，页面异常/抽取失败不会被误判成召回跑偏。
            consecutive_rejects = 0;
            if gate.is_some() && target > 0 {
                if let Some(last) = results.last() {
                    if matches!(last, SourceFindResult::Found(_)) {
                        accepted += 1;
                        if accepted >= target {
                            log::info!(
                                "[1688] 已攒够 {} 条合格货源，停止抓取剩余 {} 条候选详情页",
                                accepted,
                                remaining
                            );
                            break;
                        }
                    }
                }
            }
        }

        log::info!(
            "[1688] 本次采集完成，候选 {} 条（折叠重复 {} 条 / 卡片预筛跳过 {} 条），实际请求 {} 条，成功 {} 条",
            candidates.len(),
            deduped,
            prescreened,
            processed,
            results
                .iter()
                .filter(|r| matches!(r, SourceFindResult::Found(_)))
                .count()
        );
        crate::log_latency(
            "-",
            "1688-通道累计",
            ch_started,
            &format!(
                "处理={}条 丢弃={}条 有效={}条",
                processed,
                dropped,
                results
                    .iter()
                    .filter(|r| matches!(r, SourceFindResult::Found(_)))
                    .count()
            ),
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
        // O6 护栏 armed 心跳：即使本轮护栏从未命中（triggered 全 0），也用这行证明
        // 反爬护栏代码确实编入并在运行，避免「静默 = 未生效」的误判。每任务 ≥1。
        log::info!(
            "event=ali_guard state=armed streak={} mark={}",
            ALI_BLOCK_STREAK.load(Ordering::SeqCst),
            ALI_BLOCK_MARK
        );
        // 窗口已失效或已取消，快速返回，避免继续调用已崩溃的窗口或执行无意义操作
        if !self.try_recover().await {
            log::info!("[1688] 货源窗口已失效且无法恢复，跳过本次采集");
            return vec![SourceFindResult::PageError("货源窗口已失效".to_string())];
        }
        if cancel.load(Ordering::Relaxed) {
            log::info!("[1688] 入口收到取消信号，直接返回");
            return vec![];
        }
        // 上一个 SKU 命中反爬后必须真正降速等待，直接跳过只会让每个 SKU
        // 都再撞一次风控页；等待期间零业务请求，且可被用户取消打断。
        let cooldown = ali_block_remaining();
        if !cooldown.is_zero() {
            log::info!("[1688] 反爬冷却剩余 {:?}，等待后再进入图搜结果页", cooldown);
            if !ali_sleep(cooldown, cancel.as_ref()).await {
                log::info!("[1688] 反爬冷却等待中收到取消信号，直接返回");
                return vec![];
            }
        }

        let search_url = build_1688_image_search_url(main_image_url, None, None, None);
        log::info!("[1688] 进入图片搜索页: {}", truncate(&search_url, 120));

        let nav_started = std::time::Instant::now();
        if let Some(early) = self.open_image_search_page(&search_url, &cancel).await {
            crate::log_latency("-", "1688-图搜结果页导航", nav_started, "结果=提前返回");
            return early;
        }
        crate::log_latency("-", "1688-图搜结果页导航", nav_started, "结果=成功");

        // 等待 SPA 渲染：先判登录页，再判结果卡片
        let probe_started = std::time::Instant::now();
        let outcome = self.wait_result_probe(&cancel).await;
        let outcome_tag = match &outcome {
            ProbeOutcome::Ready(_) => "ready",
            ProbeOutcome::Verification => "verification",
            ProbeOutcome::Login => "login",
            ProbeOutcome::Cancelled => "cancelled",
            ProbeOutcome::Timeout => "timeout",
        };
        crate::log_latency(
            "-",
            "1688-图搜结果页探测",
            probe_started,
            &format!("结果={}", outcome_tag),
        );
        let mut probe = match outcome {
            ProbeOutcome::Cancelled => return vec![],
            ProbeOutcome::Verification => return vec![SourceFindResult::PageError("1688 搜索需要人工验证".into())],
            ProbeOutcome::Login => return vec![SourceFindResult::Ali1688NotLoggedIn],
            ProbeOutcome::Timeout => {
                log::warn!("[1688] 页面异常: 图搜结果页渲染超时，未解析到结果卡片");
                return vec![SourceFindResult::PageError(
                    "图搜结果页渲染超时，未解析到结果卡片".to_string(),
                )];
            }
            ProbeOutcome::Ready(p) => p,
        };

        for (anchor, query) in gate.into_iter().flat_map(|g| g.queries()) {
            if probe.guest {return vec![SourceFindResult::Ali1688NotLoggedIn];}
            let plan = gate.and_then(|g|g.recall.as_ref());
            if let Some(extra) = plan.and_then(|p|p.cached_query(&query)) {
                log::info!("[1688] 本轮复用关键词 {} 的 {} 张卡片",query,extra.count);
                crate::source_collector::merge_candidates(&mut probe,extra,&anchor);
                continue;
            }
            let encoded:String=url::form_urlencoded::byte_serialize(query.as_bytes()).collect();
            let url=format!("https://s.1688.com/selloffer/offer_search.htm?keywords={encoded}&charset=utf8");
            if cancel.load(Ordering::Relaxed) {return vec![];}
            if self.driver.source_navigate(&url).await.is_ok() {
                match self.wait_result_probe(&cancel).await {
                    ProbeOutcome::Verification => return vec![SourceFindResult::PageError("1688 词搜需要人工验证".into())],
                    ProbeOutcome::Ready(extra) if !extra.guest => {
                        if let Some(p) = plan { p.remember_query(&query,&extra); }
                        log::info!("[1688] 图搜 {} 张，关键词 {} 返回 {} 张",probe.count,query,extra.count);
                        crate::source_collector::merge_candidates(&mut probe,extra,&anchor);
                    }
                    ProbeOutcome::Ready(_)|ProbeOutcome::Login=>return vec![SourceFindResult::Ali1688NotLoggedIn],
                    ProbeOutcome::Cancelled=>return vec![],
                    ProbeOutcome::Timeout=>log::warn!("[1688] 词搜未就绪，保留已有图搜结果"),
                }
            }
        }
        if let Some(plan) = gate.and_then(|g|g.recall.as_ref()) {
            plan.rank(&mut probe);
        }
        if probe.count == 0 || probe.no_result || probe.first_few_hrefs.is_empty() {
            return vec![SourceFindResult::ImageSearchNoResult];
        }

        // 按相似度取前 limit 条结果（1688 返回的 first_few_hrefs 已是按相关度排序）
        let limit = if limit < 1 { 1 } else { limit };
        let actual_count = probe.first_few_hrefs.len().min(limit);

        // 结果数量不足时的日志
        if probe.first_few_hrefs.len() < limit {
            log::warn!(
                "[1688] 图搜结果仅 {} 条，不足配置的 {} 条，将采集全部可用结果",
                probe.first_few_hrefs.len(),
                limit
            );
        }

        log::info!(
            "[1688] 命中结果卡片 {} 个，按相似度取前 {} 条进入详情页抽取",
            probe.count,
            actual_count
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
        let ch_started = std::time::Instant::now();
        let r = self
            .run_image_search(
                main_image_url,
                candidate_limit,
                cancel,
                gate.as_ref(),
                target,
            )
            .await;
        crate::log_latency(
            "-",
            "1688-通道总耗时",
            ch_started,
            &format!(
                "结果条数={} 有效条数={}",
                r.len(),
                r.iter()
                    .filter(|x| matches!(x, SourceFindResult::Found(_)))
                    .count()
            ),
        );
        r
    }

    async fn extract_detail(&self) -> Result<SourceProduct> {
        let rpc_started = std::time::Instant::now();
        log::info!("[1688详情] 开始抽取详情页数据");
        let rpc_res = {
            let d: &dyn BrowserDriver = self.driver.as_ref();
            // 使用专用 RPC：Electron 端已用 JSON.stringify 序列化，避免 structured clone 限制
            // 与 source_evaluate 不同，source_extract_detail 会对脚本做 try/catch 包装，
            // 内部抛错会结构化返回而不是让 executeJavaScript 整体失败。
            d.source_extract_detail().await
        };
        crate::log_latency(
            "-",
            "1688-详情RPC",
            rpc_started,
            &format!("结果={}", if rpc_res.is_ok() { "ok" } else { "err" }),
        );
        let raw = rpc_res?;
        // log::info!("[1688详情] 探针返回原始数据: {}", raw);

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
            log::warn!("[1688详情] 未提取到商品主图，链接={}", sp.link);
        }
        // 严格模式：SKU 明细（具体价格/起批数）为空时告警，便于发现探针失效或页面结构变更
        if sp.skus.is_empty() {
            log::warn!(
                "[1688详情] 未提取到任何 SKU 明细（具体价格/起批数）。可能为单规格商品，或 1688 页面结构变更导致探针失效，需排查 extract_detail.js 的 SKU 选择器。链接={}",
                sp.link
            );
        } else {
            log::info!(
                "[1688详情] 解析到 {} 个 SKU 明细（最低价 ¥{:.2} / 最小起批 {} 件）",
                sp.skus.len(),
                sp.price,
                sp.moq
            );
        }
        log::info!(
            "[1688详情] 解析完成: 标题={}, 价格={}, 运费={}, 重量={}kg, 尺寸={}x{}x{}cm, MOQ={}, 主图={}",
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
        let d: &dyn BrowserDriver = self.driver.as_ref();
        let _ = d.source_close().await;
    }
}

#[cfg(test)]
#[path = "tests_electron_source_collector.rs"]
mod tests_electron_source_collector;

/// 按字符数截断字符串，过长时加省略号。
fn truncate(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        s.to_string()
    } else {
        format!("{}...", s.chars().take(n).collect::<String>())
    }
}
