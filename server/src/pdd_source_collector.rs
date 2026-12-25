//! Electron 模式拼多多（批发站 pifa.pinduoduo.com）货源采集实现。
//!
//! 复用已启动的 Electron 应用（通过 ElectronDriver RPC），在独立窗口（persist:ai-product-tool-pdd
//! session，不加载毛子 ERP 插件）中完成：以图搜款（模拟上传）→ 结果页解析 → 检测登录墙 →
//! 逐条进详情页 → 抽取价格/运费/尺寸/重量。
//!
//! 与 1688 的差异：
//! - 拼多多不支持把图片地址塞进 URL 直接搜同款，必须走页面「上传图片」入口
//!   （`pdd_source_image_search` RPC：主进程下载图片 → 注入 dataURL → 模拟 file input 上传）。
//! - 结果页需要登录：未登录会跳 `mms.pinduoduo.com/login/sso`，由 `is_login_wall` 识别。
//! - 详情页现行形态 `/goods/detail/?gid=<id>`；旧形态 `goods.html?goods_id=` 已废弃，
//!   `build_pdd_detail_url` 会按 id 重拼兼容。
use crate::browser_driver::BrowserDriver;
use crate::collector_port::SourceCollector;
use crate::source_collector::{
    classify_image_search, parse_image_search_probe, ImageSearchProbe, SourceFindResult,
    SourceProduct,
};
use anyhow::{anyhow, Result};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, Ordering};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// 拼多多图搜结果页解析探针（与 1688 探针同构：count/firstHref/firstFewHrefs/stage/noResult...）。
pub const PDD_PARSE_RESULT_JS: &str = include_str!("../shared/js/pdd_parse_result.js");

/// 拼多多窗口「页面现场」探针：图搜前先确认窗口确实停在批发站、相机入口已渲染。
pub const PDD_PAGE_STATE_JS: &str = include_str!("../shared/js/pdd_page_state.js");

/// 拼多多登录态判定探针：同步 IIFE，只读页面，供 Rust / Electron 共用。
pub const PDD_CHECK_LOGIN_JS: &str = include_str!("../shared/js/pdd_check_login.js");

/// 拼多多批发站入口（图搜从首页发起）。
pub const PDD_ENTRY_URL: &str = "https://pifa.pinduoduo.com/";
/// 图搜工作页：参考扩展 ozon-helper-extension 直接打开 `/search` 搜索页，
/// 在该页注入图片、由拼多多在当前搜索页展示图搜结果（而非从首页上传后等跳转）。
pub const PDD_SEARCH_URL: &str = "https://pifa.pinduoduo.com/search";

/// 拼多多详情页基础地址（现行形态）。
pub const PDD_DETAIL_BASE: &str = "https://pifa.pinduoduo.com/goods/detail/?gid=";

/// 命中频控后的基础冷却，按连续命中次数指数退避至 180s 封顶。
const PDD_COOLDOWN_BASE: Duration = Duration::from_secs(45);
const PDD_COOLDOWN_MAX: Duration = Duration::from_secs(180);
/// 详情页随机节流下界；上界 = 下界 + 4s。等间隔请求本身就是机器人特征。
const PDD_THROTTLE_MIN: Duration = Duration::from_secs(3);
const PDD_THROTTLE_SPAN_MS: u64 = 4_000;
/// 连续做多少个 SKU 后插一次长停顿。真人不会一口气连搜几十个同款。
const PDD_BURST_SIZE: u64 = 8;
const PDD_BURST_REST_MIN: Duration = Duration::from_secs(20);
const PDD_BURST_REST_SPAN_MS: u64 = 20_000;
/// 等待人工过滑块验证的上限与轮询间隔（2026-11-06 确认 180s），期间不发业务请求。
const PDD_CAPTCHA_WAIT: Duration = Duration::from_secs(180);
const PDD_CAPTCHA_POLL: Duration = Duration::from_secs(2);
/// 等待人工完成登录的上限与轮询间隔；与滑块验证同口径，期间零业务请求。
const PDD_LOGIN_WAIT: Duration = Duration::from_secs(180);
const PDD_LOGIN_POLL: Duration = Duration::from_secs(2);
/// 一次登录长等待结束后的冷却期：期内不再为每个 SKU 各挂 180s。
/// 必须显著长于 `PDD_LOGIN_WAIT(180s)`：旧值 3 分钟恰好等于一次等待，
/// 导致第 2 个 SKU 在第一个 SKU 等满 180s 后立刻解禁，每个 SKU 都重新挂满
/// 180s（2026-11-12 日志实测单 SKU 全链路 181s，冷却形同虚设）。
const PDD_LOGIN_GIVEUP_MS: u64 = 10 * 60 * 1_000;
/// 登录态探针正文长度下限：批发站 SPA 未水合完成时 `/search` 只有 200~400 字符，
/// 此时「登录/注册」入口已渲染、用户态标记未渲染，会把正常会话误判成游客。
const PDD_LOGIN_MIN_BODY_LEN: u64 = 600;

/// 进程级「上次进入人工登录长等待」的 Unix 毫秒。
///
/// 不能放在 `PddSourceCollector` 实例上：`worker_sessions` 的 60s 冷却会重建采集器，
/// 实例状态归零后每个 SKU 都会各等 180s。登录态属于 Electron
/// `persist:ai-product-tool-pdd` 分区（窗口级共享资源），与进程同生命周期。
/// 跨任务残留由 `recover_login` 的语义兜住：冷却**只抑制长等待、不抑制引导**，
/// 且已登录时入口直接返回 LoggedIn，根本不会读这个值。
static PDD_LOGIN_PROMPT_MS: AtomicU64 = AtomicU64::new(0);

// —— O3：PDD 通道级三态 + captcha 冷却（进程级，不得随窗口 / 采集器重建清零）——
// 任务 164 根因：captcha_giveup_until_ms 曾是实例字段，open() 重建即归零，
// 212 次滑块因此横跨全程。下列状态与进程同生命周期，rebind / mem::take 均不清零。

/// 通道三态取值：disabled=1 / smoke=2 / enabled=0。
const PDD_CH_DISABLED: u8 = 1;
const PDD_CH_SMOKE: u8 = 2;
const PDD_CH_ENABLED: u8 = 0;

/// 命中 captcha 后的放弃期（10 分钟）：期内入口直接短路，不发业务请求。
const PDD_CAPTCHA_GIVEUP_WINDOW_MS: u64 = 10 * 60 * 1_000;

/// 进程级「人工验证放弃截止」Unix 毫秒：替代实例字段作为唯一真相源。
static PDD_CAPTCHA_GIVEUP_MS: AtomicU64 = AtomicU64::new(0);
/// 通道是否已被 captcha 熔断：入口层据此短路，零业务请求。
static PDD_CHANNEL_DISABLED: AtomicBool = AtomicBool::new(false);
/// 通道三态机：disabled / smoke / enabled。
static PDD_CHANNEL_STATE: AtomicU8 = AtomicU8::new(PDD_CH_ENABLED);
/// 连续命中 captcha 次数（进程级，人工复位时归零）。
static PDD_CAPTCHA_STREAK: AtomicU64 = AtomicU64::new(0);
/// 短路日志去重：禁用周期内只打一行，避免刷屏但不吞首行。
static PDD_DISABLED_LOGGED: AtomicBool = AtomicBool::new(false);

/// 三态字面量（纯函数，便于单测与日志）。
pub fn channel_state_str(state: u8) -> &'static str {
    match state {
        PDD_CH_SMOKE => "smoke",
        PDD_CH_ENABLED => "enabled",
        _ => "disabled",
    }
}

/// 状态迁移事件（仅用于纯函数计算，不落库）。
#[derive(Clone, Copy)]
enum PddChannelEvent {
    Captcha,
    HumanReset,
    SmokePass,
    SmokeFail,
}

/// 状态机唯一计算核心（纯函数）：
/// Captcha / SmokeFail → disabled；HumanReset → smoke（绝不直接 enabled）；
/// SmokePass 仅在当前为 smoke 时才 → enabled（enabled 的唯一前置）。
fn channel_transition(state: u8, event: PddChannelEvent) -> u8 {
    match event {
        PddChannelEvent::Captcha | PddChannelEvent::SmokeFail => PDD_CH_DISABLED,
        PddChannelEvent::HumanReset => PDD_CH_SMOKE,
        PddChannelEvent::SmokePass => {
            if state == PDD_CH_SMOKE {
                PDD_CH_ENABLED
            } else {
                state
            }
        }
    }
}

/// 冒烟结果推进（纯函数，任务契约载体）：只有「当前 smoke 且 outcome=pass」
/// 才能迁到 enabled；smoke+fail 回 disabled；其余维持原态，
/// 杜绝任何路径绕过 smoke 直接 enabled。
pub fn advance_channel_state(state: u8, smoke_ok: Option<bool>) -> u8 {
    match smoke_ok {
        Some(true) => channel_transition(state, PddChannelEvent::SmokePass),
        Some(false) => channel_transition(state, PddChannelEvent::SmokeFail),
        None => state,
    }
}

/// 入口是否允许发起业务请求（纯函数，便于单测）：
/// 进程级 disabled 布尔与三态机任一为 disabled 即短路。
fn channel_allows_request(disabled: bool, state: u8) -> bool {
    !disabled && state != PDD_CH_DISABLED
}

/// 通道是否已被熔断（worker_sessions 的 need_pdd 判定复用）。
pub fn pdd_channel_is_disabled() -> bool {
    PDD_CHANNEL_DISABLED.load(Ordering::SeqCst)
}

/// 通道禁用时的入口短路 + 去重日志：返回 true 表示调用方直接返回空结果。
fn pdd_channel_short_circuit() -> bool {
    let disabled = PDD_CHANNEL_DISABLED.load(Ordering::SeqCst);
    let state = PDD_CHANNEL_STATE.load(Ordering::SeqCst);
    if channel_allows_request(disabled, state) {
        return false;
    }
    if !PDD_DISABLED_LOGGED.swap(true, Ordering::SeqCst) {
        log::info!("event=pdd_channel state=disabled phase=awaiting_human");
    }
    true
}

/// 命中 captcha：进程级熔断 + giveup 冷却 + streak 累加，统一输出一行主日志。
/// 复位后的首次冒烟撞验证码时，走 smoke outcome=fail 回到 disabled。
fn pdd_channel_on_captcha(chain: &str, page_kind: &str) {
    let prev_state = PDD_CHANNEL_STATE.load(Ordering::SeqCst);
    let streak = PDD_CAPTCHA_STREAK
        .fetch_add(1, Ordering::SeqCst)
        .saturating_add(1);
    let giveup_before = PDD_CAPTCHA_GIVEUP_MS.load(Ordering::SeqCst);
    let giveup_after = now_ms().saturating_add(PDD_CAPTCHA_GIVEUP_WINDOW_MS);
    PDD_CAPTCHA_GIVEUP_MS.store(giveup_after, Ordering::SeqCst);
    PDD_CHANNEL_DISABLED.store(true, Ordering::SeqCst);
    PDD_DISABLED_LOGGED.store(false, Ordering::SeqCst);
    let next = if prev_state == PDD_CH_SMOKE {
        log::info!("event=pdd_channel state=smoke outcome=fail");
        advance_channel_state(prev_state, Some(false))
    } else {
        channel_transition(prev_state, PddChannelEvent::Captcha)
    };
    PDD_CHANNEL_STATE.store(next, Ordering::SeqCst);
    log::info!(
        "event=pdd_channel state={} reason=captcha chain={} stage={}_wait streak={} until_ms={} phase=awaiting_human page_kind={} reset_reason=na giveup_before_ms={} giveup_after_ms={}",
        channel_state_str(next), chain, page_kind, streak, giveup_after,
        page_kind, giveup_before, giveup_after
    );
}

/// 采集成功一条 SKU（1 图搜 + 1 详情页、无 captcha）后推进冒烟：
/// 仅当当前为 smoke 时才输出 pass 并迁到 enabled。
fn pdd_channel_note_smoke_success() {
    let cur = PDD_CHANNEL_STATE.load(Ordering::SeqCst);
    if cur != PDD_CH_SMOKE {
        return;
    }
    let next = advance_channel_state(cur, Some(true));
    PDD_CHANNEL_STATE.store(next, Ordering::SeqCst);
    log::info!("event=pdd_channel state=smoke outcome=pass");
    log::info!("event=pdd_channel state={}", channel_state_str(next));
}

/// 人工显式复位（人工已在窗口完成滑块验证后调用）：三态归零并进入 smoke。
/// 不能由窗口重建 / 自愈触发；smoke 后须靠一次成功冒烟才能回 enabled。
pub fn pdd_channel_human_reset() {
    let prev = PDD_CHANNEL_STATE.load(Ordering::SeqCst);
    let next = channel_transition(prev, PddChannelEvent::HumanReset);
    PDD_CHANNEL_DISABLED.store(false, Ordering::SeqCst);
    PDD_CAPTCHA_GIVEUP_MS.store(0, Ordering::SeqCst);
    PDD_CAPTCHA_STREAK.store(0, Ordering::SeqCst);
    PDD_CHANNEL_STATE.store(next, Ordering::SeqCst);
    log::info!(
        "event=pdd_channel state={} reset_reason=human_verified",
        channel_state_str(next)
    );
}

/// 等待冷却时单次 sleep 的切片，保证取消信号不被长 sleep 卡住。
const COOLDOWN_TICK: Duration = Duration::from_millis(500);

/// 详情页间隔：种子取模产出 [3s, 7s) 抖动，不引入随机数依赖。
pub fn pdd_throttle_delay(seed_ms: u64) -> Duration {
    PDD_THROTTLE_MIN + Duration::from_millis(seed_ms % PDD_THROTTLE_SPAN_MS)
}

/// 连续命中风控的冷却时长：45 → 90 → 180s 封顶。
pub fn pdd_cooldown_for_streak(streak: u32) -> Duration {
    let shift = streak.min(2);
    let secs = PDD_COOLDOWN_BASE.as_secs() << shift;
    Duration::from_secs(secs.min(PDD_COOLDOWN_MAX.as_secs()))
}

/// 每连续采集 `PDD_BURST_SIZE` 个 SKU 后的休息时长（20~40s 抖动）。
///
/// 只用「连续第 N 个」是否整除来判定，不引入随机数依赖；抖动仍取亚秒纳秒。
pub fn pdd_burst_rest_for(index: u64, seed_ms: u64) -> Option<Duration> {
    if index == 0 || index % PDD_BURST_SIZE != 0 {
        return None;
    }
    Some(PDD_BURST_REST_MIN + Duration::from_millis(seed_ms % PDD_BURST_REST_SPAN_MS))
}

/// 抖动种子取亚秒纳秒部分，比 Unix 毫秒更难形成周期。
fn pdd_jitter_seed() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.subsec_nanos() as u64)
        .unwrap_or(0)
}

/// 图搜结果页刚出结果 → 首条详情页前的独立抖动节流。
/// 与 `extract_detail_pages` 里 `idx > 0` 的节流分开取种子，避免形成固定间隔；
/// 返回 false 表示等待期间收到取消信号，调用方应立即结束本轮采集。
async fn throttle_before_first_detail(cancel: &Arc<AtomicBool>) -> bool {
    let delay = pdd_throttle_delay(pdd_jitter_seed());
    log::info!("[拼多多] 结果页后首条节流开始，等待 {:?}", delay);
    tokio::time::sleep(delay).await;
    if cancel.load(Ordering::Relaxed) {
        log::info!("[拼多多] 首条节流等待中收到取消信号，提前返回");
        return false;
    }
    log::info!("[拼多多] 结果页后首条节流结束，进入第 1 条详情页");
    true
}

/// 登录态判定结论（见 `PddSourceCollector::check_login_state`）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PddLoginState {
    LoggedIn,
    /// 页面明确显示游客身份——图搜必须阻断。
    Guest,
    /// 探针失败或页面无用户标记，无法下结论；按放行处理，避免误杀整条通道。
    Unknown,
}

/// 登录态自愈结果：`Recovered` 表示本轮刚完成人工登录，窗口已离开搜索页。
#[derive(Debug, Clone, Copy, PartialEq)]
enum LoginRecovery {
    None,
    Recovered,
}

/// 人工登录轮询的分诊结论（纯函数，便于无窗口依赖地单测）。
///
/// 刻意不读任何进程级冷却状态：调用方读完快照后把 `limit_ms` 等标量传进来，
/// 避免单测之间因残留放弃期互相污染。
#[derive(Debug, Clone, Copy, PartialEq)]
enum LoginWaitDecision {
    Proceed,
    Wait,
    GiveUp,
}

/// 取消优先；已登录立即放行；超时放弃；其余继续等。
///
/// Unknown（探针拿不到标记）在这里**不能**当成已登录：引导刚发出去就放行，
/// 等于在游客态直接发图搜请求。
fn classify_login_wait(
    cancel: bool,
    recovered: bool,
    elapsed_ms: u64,
    limit_ms: u64,
) -> LoginWaitDecision {
    if cancel {
        return LoginWaitDecision::GiveUp;
    }
    if recovered {
        return LoginWaitDecision::Proceed;
    }
    if elapsed_ms >= limit_ms {
        return LoginWaitDecision::GiveUp;
    }
    LoginWaitDecision::Wait
}

/// 登录态探针原始对象 → 三态结论。抽成纯函数便于单测覆盖「空壳页误判游客」回归。
///
/// 正文极短的空壳 `/search`（SPA 未水合完成）不是登录页，但同样会出现
/// 「登录/注册」入口且还没有用户态标记，探针据此判 `guest=true`。旧逻辑会把
/// 正常会话误杀成游客态，180s 内一次图搜都不发（2026-11-09 同类故障的
/// 复发形态，2026-11-12 日志再次出现）。这类页面回落 Unknown 放行，由图搜
/// 结果页的 login-wall / captcha / rate-limited 分诊兜底。
fn classify_login_probe(v: &Value) -> PddLoginState {
    let flag = |k: &str| v.get(k).and_then(|x| x.as_bool()) == Some(true);
    let on_login_page = flag("onLoginPage");
    let body_len = v.get("bodyLen").and_then(|x| x.as_u64()).unwrap_or(0);
    if flag("loggedIn") {
        PddLoginState::LoggedIn
    } else if on_login_page {
        // 登录页 loggedIn 恒 false，必须显式判 Guest 走引导，不能落到 Unknown 放行。
        PddLoginState::Guest
    } else if flag("guest") && body_len < PDD_LOGIN_MIN_BODY_LEN {
        println!(
            "[拼多多] 页面尚未水合完成（bodyLen={} < {}），登录态按 Unknown 放行，不阻断图搜",
            body_len, PDD_LOGIN_MIN_BODY_LEN
        );
        PddLoginState::Unknown
    } else if flag("guest") {
        PddLoginState::Guest
    } else {
        PddLoginState::Unknown
    }
}

/// 人工登录是否已完成的复合判据。
///
/// 登录页 `loggedIn` 恒 false，且登录成功瞬间页面可能尚未跳走，因此不能只看
/// `loggedIn`：必须同时确认「已回到拼多多域」「不在登录页」「不是游客」，
/// 再要求 `loggedIn` 或用户标记至少命中一个。Unknown 一律不算完成。
///
/// 这里只认探针显式给出的 `onLoginPage`：不能再用 `is_login_wall` 兜底，
/// 它的 `title.contains("登录")` 会误伤标题带「登录」字样的正常批发站页面。
fn is_login_recovered(v: &Value) -> bool {
    let text = |k: &str| v.get(k).and_then(|x| x.as_str()).unwrap_or("");
    let flag = |k: &str| v.get(k).and_then(|x| x.as_bool()) == Some(true);
    let host = text("host").to_ascii_lowercase();
    let on_pdd = host.contains("pinduoduo.com") || host.contains("yangkeduo.com");
    on_pdd && !flag("onLoginPage") && !flag("guest") && (flag("loggedIn") || flag("userMarker"))
}

/// 人工登录引导的落点：只接受拼多多域内的 https 链接，其余回批发站首页。
/// 探针抓到的 `loginHref` 可能是 `javascript:void(0)` 伪链接，直接导航会失败。
fn pick_login_url(login_href: &str) -> String {
    let h = login_href.trim();
    let lower = h.to_ascii_lowercase();
    if lower.starts_with("https://") && lower.contains("pinduoduo.com") {
        h.to_string()
    } else {
        PDD_ENTRY_URL.to_string()
    }
}

/// 详情探针回报的页面状态。频控/售罄兜底页与验证浮层由探针早返回，不再产出商品字段。
#[derive(Debug, Clone, PartialEq)]
pub enum PddDetailState {
    Ok,
    RateLimited(String),
    SoldOut(String),
    /// 滑块拼图/安全验证浮层：必须停止请求，等人工过一次。
    Captcha(String),
}

/// 读详情探针的页面状态。字段缺失或未知值按正常页处理，避免探针新增状态就误伤采集。
pub fn parse_pdd_detail_state(v: &Value) -> PddDetailState {
    let hint = v
        .get("page_hint")
        .and_then(|x| x.as_str())
        .unwrap_or("")
        .to_string();
    // 这里是字符串协议而非 Rust 枚举，`_` 是必要的兼容兜底。
    match v.get("page_state").and_then(|x| x.as_str()).unwrap_or("ok") {
        "rate-limited" => PddDetailState::RateLimited(hint),
        "sold-out" => PddDetailState::SoldOut(hint),
        "captcha" => PddDetailState::Captcha(hint),
        _ => PddDetailState::Ok,
    }
}

/// 详情结果是否可作为货源入库。
///
/// 频控空壳页的典型形态是「站点标题 + price=0 + 空盒插图」。即便 toast 已消失、
/// 探针没识别出文案，也要在这里挡住 —— 否则采购价 0 会把利润率算虚高。
pub fn is_valid_pdd_source(sp: &SourceProduct) -> bool {
    if sp.price <= 0.0 {
        return false;
    }
    let spec = sp.spec.trim();
    if spec.is_empty() {
        return false;
    }
    !spec.contains("拼多多批发") && !spec.contains("官方采购批发平台")
}

/// 冷却剩余时长（Unix 毫秒 → Duration），纯函数便于无时钟依赖地单测。
pub fn pdd_cooldown_remaining(now_ms: u64, until_ms: u64) -> Duration {
    Duration::from_millis(until_ms.saturating_sub(now_ms))
}

/// 当前 Unix 毫秒；系统时钟异常时返回 0（不 unwrap）。
fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// 详情抽取失败的具体原因。风控触发冷却，验证需人工介入，其余只需跳过本条。
#[derive(Debug, Clone, PartialEq)]
enum PddDetailFailure {
    RateLimited(String),
    SoldOut(String),
    Captcha(String),
    Invalid(String),
    Failed(String),
}

impl PddDetailFailure {
    fn reason(&self) -> String {
        match self {
            PddDetailFailure::RateLimited(h) => format!("拼多多触发频控（{}）", h),
            PddDetailFailure::SoldOut(h) => format!("商品已售罄/下架（{}）", h),
            PddDetailFailure::Captcha(h) => format!("拼多多需要人工完成滑块验证（{}）", h),
            PddDetailFailure::Invalid(m) | PddDetailFailure::Failed(m) => m.clone(),
        }
    }

    fn is_rate_limited(&self) -> bool {
        matches!(self, PddDetailFailure::RateLimited(_))
    }

    /// 验证浮层只能人工过一次，程序重试没有意义。
    fn needs_human(&self) -> bool {
        matches!(self, PddDetailFailure::Captcha(_))
    }
}

/// 识别结果页是否为登录墙：未登录跳 `mms.pinduoduo.com/login/sso`。
pub fn is_login_wall(url: &str, title: &str) -> bool {
    let u = url.to_ascii_lowercase();
    u.contains("/login") || u.contains("login/sso") || title.contains("登录")
}

/// 归一化拼多多详情页 URL。
///
/// - `/goods/detail/?gid=<id>` 相对路径 → 补全域名；
/// - 旧形态 `goods.html?goods_id=<id>` → 按 id 重拼为现行 `?gid=` 形态；
/// - 已是完整详情链接 → 原样返回。
pub fn build_pdd_detail_url(link: &str) -> String {
    let l = link.trim();
    if l.is_empty() {
        return String::new();
    }
    // 旧形态：goods.html?goods_id=xxx（可能带协议或相对）
    if let Some(pos) = l.find("goods_id=") {
        let id: String = l[pos + "goods_id=".len()..]
            .chars()
            .take_while(|c| c.is_ascii_digit())
            .collect();
        if !id.is_empty() {
            return format!("{}{}", PDD_DETAIL_BASE, id);
        }
    }
    if let Some(pos) = l.find("gid=") {
        let id: String = l[pos + "gid=".len()..]
            .chars()
            .take_while(|c| c.is_ascii_digit())
            .collect();
        if !id.is_empty() {
            return format!("{}{}", PDD_DETAIL_BASE, id);
        }
    }
    if l.starts_with("//") {
        return format!("https:{}", l);
    }
    if l.starts_with('/') {
        return format!("https://pifa.pinduoduo.com{}", l);
    }
    l.to_string()
}

/// 取 URL 的 path 部分（去掉协议/host 与 `?query`、`#hash`），用于页面形态判定。
///
/// 不引入 URL 解析库：这里只需要区分「首页 / 搜索结果页 / 商品详情页」三种形态，
/// 字符串切片足够，且不会因为页面里形态不可控的 href 抛错。
fn pdd_path_of(url: &str) -> &str {
    let s = url.trim();
    let after_scheme = match s.find("://") {
        Some(i) => &s[i + 3..],
        None => s,
    };
    let from_host = match after_scheme.find('/') {
        Some(i) => &after_scheme[i..],
        None => "/",
    };
    let end = from_host
        .find(|c| c == '?' || c == '#')
        .unwrap_or(from_host.len());
    &from_host[..end]
}

/// 是否「以图搜款」结果页。
///
/// 上传成功后页面会 push 到 `/search?imgUrl=<上传返回的 imageUrl>`，
/// **只有确认停在这个页面，解析出的商品链接才是本次图搜的结果**。
///
/// 历史 bug（本次修复目标）：旧逻辑只看「页面上有没有商品链接」，于是在上传跳转
/// 尚未发生时就把批发站首页（`https://pifa.pinduoduo.com/`）当成结果页 ——
/// 首页推荐位的十几个商品被当成图搜结果，每个 SKU 都去访问同一批固定商品页，
/// 表现为「在几个商品页面之间反复跳转、既进不了下一个也回不去」。
/// 首页是无查询串的根路径，命中不了本判定。
pub fn is_pdd_image_search_result_page(url: &str) -> bool {
    let u = url.trim();
    if u.is_empty() {
        return false;
    }
    // 结果页必然带 imgUrl（大小写不敏感；值本身是 percent-encoded 的）
    if u.to_ascii_lowercase().contains("imgurl=") {
        return true;
    }
    let path = pdd_path_of(u).to_ascii_lowercase();
    path == "/search" || path.starts_with("/search/")
}

/// 是否仍停在批发站入口页（首页）；用于判定「图搜跳转还没发生」。
pub fn is_pdd_entry_page(url: &str) -> bool {
    let u = url.trim();
    if u.is_empty() || is_pdd_image_search_result_page(u) {
        return false;
    }
    let path = pdd_path_of(u).trim_end_matches('/');
    path.is_empty() || path == "/"
}

/// 是否商品详情页链接（过滤店铺/活动/导航等非商品链接，避免把它们当货源访问一遍）。
pub fn is_pdd_goods_url(url: &str) -> bool {
    let u = url.trim();
    if u.is_empty() {
        return false;
    }
    let lower = u.to_ascii_lowercase();
    if lower.contains("gid=") || lower.contains("goods_id=") || lower.contains("goodsid=") {
        return true;
    }
    pdd_path_of(u).to_ascii_lowercase().contains("/goods/")
}

/// 从拼多多商品链接提取 goodsId（用于去重与日志）；取不到返回空串。
///
/// `to_ascii_lowercase` 不改变字节长度，因此用小写串定位到的下标可直接切片原串。
pub fn pdd_goods_id(url: &str) -> String {
    let lower = url.to_ascii_lowercase();
    for key in ["goods_id=", "goodsid=", "gid="] {
        if let Some(pos) = lower.find(key) {
            let id: String = url[pos + key.len()..]
                .chars()
                .take_while(|c| c.is_ascii_digit())
                .collect();
            if !id.is_empty() {
                return id;
            }
        }
    }
    // 兜底：path 里最长的数字串（拼多多 goodsId 至少 6 位）
    let path = pdd_path_of(url);
    let mut best = String::new();
    let mut cur = String::new();
    for c in path.chars() {
        if c.is_ascii_digit() {
            cur.push(c);
        } else {
            if cur.len() > best.len() {
                best = cur.clone();
            }
            cur.clear();
        }
    }
    if cur.len() > best.len() {
        best = cur;
    }
    if best.len() >= 6 {
        best
    } else {
        String::new()
    }
}

/// 是否「窗口级」致命错误（窗口已销毁 / 未打开）。
///
/// 这类错误对后续每一条详情页都会以同样方式失败，继续循环只是在死窗口上空转
/// （历史日志里出现过首条超时后连续 9 条 `Object has been destroyed`）。
/// 命中即标记窗口失效并结束本次采集，把控制权交还给下一个商品/下一次任务。
fn is_fatal_window_error(msg: &str) -> bool {
    let m = msg.to_ascii_lowercase();
    m.contains("has been destroyed") || m.contains("未打开") || m.contains("not opened")
}

/// 拼多多窗口的页面现场（图搜前的自检结果）。
#[derive(Debug, Clone, Default)]
pub struct PddPageState {
    pub url: String,
    pub host: String,
    pub title: String,
    pub body_len: usize,
    pub body_head: String,
    pub inputs: u64,
    pub has_camera: bool,
    pub camera_selector: String,
    /// 页面是否命中拼多多频控文案（图搜前置自检用）
    pub risk_limited: bool,
    pub risk_text: String,
    /// 页面是否挂着滑块拼图/安全验证浮层（等待人工过验证的轮询依据）
    pub captcha_present: bool,
    pub captcha_text: String,
    /// 是否是「抱歉，没有找到相关商品」的无关键词空结果页（不可复用作图搜起手页）
    pub no_result: bool,
    pub no_result_text: String,
}

impl PddPageState {
    fn get_str(v: &serde_json::Value, k: &str) -> String {
        v.get(k).and_then(|x| x.as_str()).unwrap_or("").to_string()
    }

    /// 是否停在了拼多多域名上（否则说明上一次导航失败/被重定向走了）。
    pub fn on_pdd(&self) -> bool {
        self.host.to_ascii_lowercase().contains("pinduoduo.com")
    }

    /// 是否停在批发站搜索页（图搜入口所在页，也是可以原地重复图搜的页面）。
    pub fn is_search_page(&self) -> bool {
        let path = pdd_path_of(&self.url).to_ascii_lowercase();
        path == "/search" || path.starts_with("/search/")
    }

    /// 是否疑似登录墙。
    pub fn is_login_wall(&self) -> bool {
        is_login_wall(&self.url, &self.title)
    }

    /// 是否疑似白屏 / 风控拦截页（没有内容也没有输入控件）。
    pub fn is_blank(&self) -> bool {
        self.body_len == 0 || (self.inputs == 0 && self.body_len < 50)
    }

    /// 是否命中拼多多频控文案（「操作太过频繁，请稍后再试」）。
    pub fn is_rate_limited(&self) -> bool {
        self.risk_limited || !self.risk_text.is_empty()
    }

    /// 是否挂着滑块拼图/安全验证浮层（需人工过一次，程序重试无意义）。
    pub fn is_captcha(&self) -> bool {
        self.captcha_present || !self.captcha_text.is_empty()
    }

    /// 是否是无关键词的空搜索结果页：复用它做图搜会把空态当结果、把游客态误记无同款。
    pub fn is_empty_result(&self) -> bool {
        self.no_result || !self.no_result_text.is_empty()
    }

    /// 一行摘要，直接进日志。
    pub fn brief(&self) -> String {
        format!(
            "url={} title={} bodyLen={} inputs={} camera={}{}{}{}",
            truncate(&self.url, 100),
            truncate(&self.title, 40),
            self.body_len,
            self.inputs,
            if self.has_camera {
                self.camera_selector.clone()
            } else {
                "无".to_string()
            },
            if self.is_rate_limited() {
                format!(" 风控={}", truncate(&self.risk_text, 30))
            } else {
                String::new()
            },
            if self.is_captcha() {
                format!(" 验证={}", truncate(&self.captcha_text, 30))
            } else {
                String::new()
            },
            if self.is_empty_result() {
                format!(" 空结果={}", truncate(&self.no_result_text, 30))
            } else {
                String::new()
            }
        )
    }
}

/// 解析页面现场探针的返回值。
pub fn parse_pdd_page_state(v: &Value) -> PddPageState {
    PddPageState {
        url: PddPageState::get_str(v, "url"),
        host: PddPageState::get_str(v, "host"),
        title: PddPageState::get_str(v, "title"),
        body_len: v.get("bodyLen").and_then(|x| x.as_u64()).unwrap_or(0) as usize,
        body_head: PddPageState::get_str(v, "bodyHead"),
        inputs: v.get("inputs").and_then(|x| x.as_u64()).unwrap_or(0),
        has_camera: v
            .get("hasCamera")
            .and_then(|x| x.as_bool())
            .unwrap_or(false),
        camera_selector: PddPageState::get_str(v, "cameraSelector"),
        risk_limited: v
            .get("riskLimited")
            .and_then(|x| x.as_bool())
            .unwrap_or(false),
        risk_text: PddPageState::get_str(v, "riskText"),
        captcha_present: v
            .get("captchaPresent")
            .and_then(|x| x.as_bool())
            .unwrap_or(false),
        captcha_text: PddPageState::get_str(v, "captchaText"),
        no_result: v.get("noResult").and_then(|x| x.as_bool()).unwrap_or(false),
        no_result_text: PddPageState::get_str(v, "noResultText"),
    }
}

/// 页面现场是否可作为图搜起点复用（纯函数，便于单测）。
///
/// 2026-11-12 修复：无关键词的 `/search` 本来就显示「没有找到相关」的空态，
/// 这是图搜上传的正确起点（相机入口在即可）。旧逻辑把任何空结果态都判成
/// 「不复用、强制重新导航」，而 Electron 侧对同 URL 导航会跳过加载，强制导航
/// 退化成空操作，窗口永远停在同一个空壳页上。只有带 `imgUrl=` 的上一轮图搜
/// 空结果页才需要重新导航；结果页等待另有 URL 硬约束，不会采信空态。
fn can_reuse_search_page(state: &PddPageState) -> bool {
    if !state.on_pdd() || !state.is_search_page() {
        return false;
    }
    if state.is_login_wall() || state.is_captcha() || state.is_rate_limited() || state.is_blank() {
        return false;
    }
    let left_over_result = state.url.to_ascii_lowercase().contains("imgurl=");
    !(state.is_empty_result() && left_over_result)
}

/// 拼多多货源采集器：持有统一驱动引用，通过 RPC 控制拼多多窗口。
pub struct PddSourceCollector {
    driver: Arc<dyn BrowserDriver>,
    /// 标记窗口是否已失效（导航失败或窗口崩溃后置为 true，后续调用直接返回错误）
    window_dead: AtomicBool,
    /// 频控冷却截止的 Unix 毫秒；期间不再向拼多多发请求。
    cooldown_until_ms: AtomicU64,
    /// 连续命中风控次数，用于冷却指数退避；一轮成功采集后归零。
    cooldown_streak: AtomicU64,
    /// 人工验证等待已放弃的截止毫秒；期内不再为每个 SKU 各挂 180s。
    captcha_giveup_until_ms: AtomicU64,
    /// 本次会话已处理的 SKU 数，用于每 `PDD_BURST_SIZE` 个插一次长停顿。
    skus_done: AtomicU64,
}

impl PddSourceCollector {
    /// 在已启动的 Electron 会话中打开拼多多货源窗口（独立 session；cookie 可为空，
    /// 拼多多默认依赖 Electron 持久化 session 的登录态）。
    ///
    /// cookie 由调用方从 `config::source_pdd_cookie()` 取出（与 1688 同源，基于 Cookie
    /// 鉴权）。空 cookie 时窗口以游客态打开，图搜会被禁用——由 `ensure_logged_in`
    /// 在入口处给出明确提示，而不是卡在 30s 超时循环里。
    pub async fn open(driver: Arc<dyn BrowserDriver>, cookie: &str) -> Result<Self> {
        {
            let d: &dyn BrowserDriver = driver.as_ref();
            d.pdd_source_open(cookie).await?;
        }
        Ok(PddSourceCollector {
            driver,
            window_dead: AtomicBool::new(false),
            cooldown_until_ms: AtomicU64::new(0),
            cooldown_streak: AtomicU64::new(0),
            captcha_giveup_until_ms: AtomicU64::new(0),
            skus_done: AtomicU64::new(0),
        })
    }

    /// 只读跑一次登录态探针，返回原始对象（含 onLoginPage / userMarker / loginHref）。
    async fn login_probe(&self) -> Option<Value> {
        let d: &dyn BrowserDriver = self.driver.as_ref();
        match d.pdd_source_evaluate(PDD_CHECK_LOGIN_JS).await {
            Ok(v) if v.is_object() => Some(v),
            Ok(_) => None,
            Err(e) => {
                println!("[拼多多] 登录态探针执行失败: {}", e);
                None
            }
        }
    }

    /// 登录态判定结论。
    ///
    /// 三态而非布尔：探针拿不到结果时（页面异常 / RPC 失败）不能当成「未登录」，
    /// 否则一次探针抖动会把整条拼多多通道停掉。同时回传 `loginHref`，
    /// 供游客态自愈时把窗口切到登录页。
    async fn check_login_state(&self) -> (PddLoginState, String) {
        let v = match self.login_probe().await {
            Some(v) => v,
            None => return (PddLoginState::Unknown, String::new()),
        };
        let href = v
            .get("loginHref")
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .to_string();
        let state = classify_login_probe(&v);
        (state, href)
    }

    /// 游客态自愈：把窗口切到登录页，等人工完成登录，期间零业务请求。
    ///
    /// 进程级冷却**只抑制「每个 SKU 各挂 180s」，不抑制引导**：新任务里用户若
    /// 已登录，入口 `check_login_state` 直接返回 LoggedIn，根本不会进本函数；
    /// 若仍是游客，也必须让他看得到登录入口，而不是被上一个任务的放弃期静默
    /// 跳过（这正是 2026-11-09 故障的表现形态）。冷却期导航到同一个 URL，
    /// Electron 侧 `pdd_source_navigate` 会跳过重复加载，零额外整页请求。
    async fn recover_login(&self, login_href: &str, cancel: &Arc<AtomicBool>) -> bool {
        // 快速复查：上一个 SKU / 上一个任务等待期间用户可能已经登录完成。
        let mut already_on_login_page = false;
        if let Some(v) = self.login_probe().await {
            if is_login_recovered(&v) {
                PDD_LOGIN_PROMPT_MS.store(0, Ordering::SeqCst);
                return true;
            }
            already_on_login_page = v.get("onLoginPage").and_then(|x| x.as_bool()) == Some(true);
        }
        let now = now_ms();
        let last = PDD_LOGIN_PROMPT_MS.load(Ordering::SeqCst);
        let can_wait = last == 0 || now.saturating_sub(last) >= PDD_LOGIN_GIVEUP_MS;
        if !can_wait {
            // 冷却期内直接结束本轮：不做登录引导导航、不进 180s 轮询。
            // 旧实现仍会导航并跑一轮复查，单 SKU 依旧被 join 拖住数秒；
            // 更重要的是它每轮都刷新/解禁计时，冷却永远不生效。
            println!(
                "[拼多多] 登录等待冷却期内（{}s），本轮直接按未登录返回，不挂 {}s 长等待",
                PDD_LOGIN_GIVEUP_MS / 1_000,
                PDD_LOGIN_WAIT.as_secs()
            );
            return false;
        }
        // 只有真正进入长等待才记时间；冷却期内的 SKU 不会走到这里。
        PDD_LOGIN_PROMPT_MS.store(now, Ordering::SeqCst);

        let target = pick_login_url(login_href);
        if already_on_login_page {
            println!("[拼多多] 窗口已停在登录页，不重复导航，等待人工完成登录");
        } else {
            {
                let d: &dyn BrowserDriver = self.driver.as_ref();
                match d.pdd_source_navigate(&target).await {
                    Ok(v) if v.get("navigated").and_then(|x| x.as_bool()) == Some(true) => {}
                    Ok(v) => println!(
                        "[拼多多] 登录引导导航未成功: {}",
                        v.get("error")
                            .and_then(|x| x.as_str())
                            .unwrap_or("未知原因")
                    ),
                    Err(e) => println!("[拼多多] 登录引导导航 RPC 失败: {}", e),
                }
            }
            println!(
                "[拼多多] 检测到游客态：窗口已切到 {}，请在窗口完成登录（期间不发任何采集请求）",
                truncate(&target, 100)
            );
        }
        let wait_limit_ms = PDD_LOGIN_WAIT.as_millis() as u64;
        let started = now_ms();
        loop {
            if cancel.load(Ordering::Relaxed) {
                println!("[拼多多] 等待人工登录时收到取消信号，退出");
                return false;
            }
            tokio::time::sleep(PDD_LOGIN_POLL).await;
            let recovered = self
                .login_probe()
                .await
                .map(|v| is_login_recovered(&v))
                .unwrap_or(false);
            let elapsed = now_ms().saturating_sub(started);
            match classify_login_wait(
                cancel.load(Ordering::Relaxed),
                recovered,
                elapsed,
                wait_limit_ms,
            ) {
                LoginWaitDecision::Proceed => {
                    PDD_LOGIN_PROMPT_MS.store(0, Ordering::SeqCst);
                    println!("[拼多多] 人工登录已完成，恢复采集");
                    return true;
                }
                LoginWaitDecision::Wait => continue,
                LoginWaitDecision::GiveUp => {
                    if can_wait {
                        println!(
                            "[拼多多] 等待人工登录超时（{}s），本轮按未登录结束；登录后重跑任务或等待下一轮自动恢复",
                            PDD_LOGIN_WAIT.as_secs()
                        );
                    }
                    return false;
                }
            }
        }
    }

    /// 保证窗口处于已登录状态。
    ///
    /// 图搜是拼多多风控最敏感的动作，游客态下发图搜请求等于主动触发滑块；
    /// 但「直接返回未登录」会让整条通道一次图搜都不发（2026-11-09 故障）。
    /// 现在游客态先走一次人工登录引导 + 等待，成功即继续本轮采集，失败仍按
    /// `Ali1688NotLoggedIn` 记账（failed，补齐任务会重采）。
    async fn ensure_logged_in(&self, cancel: &Arc<AtomicBool>) -> Result<LoginRecovery, String> {
        match self.check_login_state().await {
            (PddLoginState::LoggedIn, _) => Ok(LoginRecovery::None),
            (PddLoginState::Unknown, _) => {
                println!(
                    "[拼多多] 未能确认登录态（探针拿不到用户标记），按已登录继续；若持续触发验证请在窗口里重新登录"
                );
                Ok(LoginRecovery::None)
            }
            (PddLoginState::Guest, href) => {
                if self.recover_login(&href, cancel).await {
                    Ok(LoginRecovery::Recovered)
                } else {
                    Err(
                        "拼多多当前是游客态：图搜必须以登录身份发起。请在拼多多货源窗口里登录一次\
                         （登录态会保存在独立 session 里，后续任务自动复用），或在设置里填入有效的拼多多批发站 Cookie"
                            .to_string(),
                    )
                }
            }
        }
    }

    fn mark_dead(&self) {
        self.window_dead.store(true, Ordering::SeqCst);
        log::warn!("[拼多多] 货源窗口已标记为失效，后续调用将跳过");
    }

    fn is_dead(&self) -> bool {
        self.window_dead.load(Ordering::SeqCst)
    }

    fn clear_dead(&self) {
        self.window_dead.store(false, Ordering::SeqCst);
    }

    /// 只在窗口确实不响应时置失效标记。上传 RPC 抖动不等于窗口死亡。
    async fn mark_dead_if_window_gone(&self) {
        if self.current_page_state().await.is_none() {
            self.mark_dead();
        }
    }

    /// 入口自愈：被标记失效的窗口先探活一次，能响应就清标记继续采集。
    /// 旧实现一旦置位，该任务后续所有 SKU 的拼多多通道都整批跳过。
    async fn try_recover(&self) -> bool {
        if !self.is_dead() {
            return true;
        }
        if self.current_page_state().await.is_none() {
            return false;
        }
        self.clear_dead();
        println!("[拼多多] 货源窗口已恢复，清除失效标记");
        true
    }

    /// 命中频控后开启冷却：后续 SKU 在 `run_image_search` 入口排队等待，
    /// 期间不对拼多多发任何请求。连续命中按 45/90/180s 退避。
    fn start_cooldown(&self) {
        let streak = self.cooldown_streak.fetch_add(1, Ordering::SeqCst);
        let dur = pdd_cooldown_for_streak(streak as u32);
        let until = now_ms().saturating_add(dur.as_millis() as u64);
        self.cooldown_until_ms.store(until, Ordering::SeqCst);
        log::warn!(
            "[拼多多] 命中频控（连续第{}次），窗口冷却 {}s，期间暂停请求",
            streak + 1,
            dur.as_secs()
        );
    }

    /// 一轮采集拿到有效货源，说明限流已解除，退避计数归零。
    fn reset_cooldown_streak(&self) {
        self.cooldown_streak.store(0, Ordering::SeqCst);
    }

    fn cooldown_remaining(&self) -> Duration {
        pdd_cooldown_remaining(now_ms(), self.cooldown_until_ms.load(Ordering::SeqCst))
    }

    /// 只读查询窗口里是否仍挂着验证浮层：不导航、不上传，不算业务请求。
    async fn page_has_captcha(&self) -> bool {
        self.current_page_state()
            .await
            .map(|s| s.is_captcha())
            .unwrap_or(false)
    }

    /// 窗口里仍挂着滑块验证时，等待人工过一次（最多 180s，期间零业务请求）。
    ///
    /// 验证通过后平台会在当前会话下发凭证，同一窗口短期内不再弹；程序自动重试
    /// 只会继续抬高会话风险分。返回 true 表示可以继续采集。
    async fn wait_human_verify_if_needed(&self, cancel: &Arc<AtomicBool>) -> bool {
        if !self.page_has_captcha().await {
            self.captcha_giveup_until_ms.store(0, Ordering::SeqCst);
            return true;
        }
        // 放弃期以进程级为准（窗口 / 采集器重建不清零），实例字段仅作兜底。
        if now_ms() < PDD_CAPTCHA_GIVEUP_MS.load(Ordering::SeqCst) {
            println!("[拼多多] 验证仍未通过且处于等待放弃期，本轮直接跳过");
            return false;
        }
        println!(
            "[拼多多] 检测到滑块验证：请在拼多多货源窗口完成验证，最多等待 {}s（期间不发请求，可随时取消）",
            PDD_CAPTCHA_WAIT.as_secs()
        );
        let deadline = now_ms().saturating_add(PDD_CAPTCHA_WAIT.as_millis() as u64);
        while now_ms() < deadline {
            if cancel.load(Ordering::Relaxed) {
                return false;
            }
            tokio::time::sleep(PDD_CAPTCHA_POLL).await;
            if !self.page_has_captcha().await {
                println!("[拼多多] 人工验证已完成，恢复采集");
                self.captcha_giveup_until_ms.store(0, Ordering::SeqCst);
                return true;
            }
        }
        // 超时后设置放弃期并熔断通道，避免后续每个 SKU 各挂 180s 把任务拖死。
        let giveup = now_ms().saturating_add(PDD_CAPTCHA_GIVEUP_WINDOW_MS);
        self.captcha_giveup_until_ms.store(giveup, Ordering::SeqCst);
        pdd_channel_on_captcha("b", "verify");
        println!(
            "[拼多多] 等待人工验证超时（{}s），后续 SKU 在放弃期内直接跳过",
            PDD_CAPTCHA_WAIT.as_secs()
        );
        false
    }

    /// 分段等待冷却结束，保证取消信号最多迟到 COOLDOWN_TICK。
    async fn wait_cooldown(&self, cancel: &Arc<AtomicBool>) {
        let rem = self.cooldown_remaining();
        if rem.is_zero() {
            return;
        }
        println!(
            "[拼多多] 频控冷却剩余 {}s，等待后再采集（可随时取消）",
            rem.as_secs() + 1
        );
        while !self.cooldown_remaining().is_zero() {
            if cancel.load(Ordering::Relaxed) {
                return;
            }
            tokio::time::sleep(self.cooldown_remaining().min(COOLDOWN_TICK)).await;
        }
    }

    /// 每连续采集 `PDD_BURST_SIZE` 个 SKU 插一次 20~40s 长停顿。
    ///
    /// 单个 SKU 的间隔抖动只解决「同一页面的请求节奏」，解决不了「一口气连搜几十个
    /// 同款」这种全局行为模式——后者才是拼多多风控的累计分来源。
    async fn rest_between_bursts(&self, cancel: &Arc<AtomicBool>) {
        let index = self.skus_done.fetch_add(1, Ordering::SeqCst) + 1;
        let rest = match pdd_burst_rest_for(index, pdd_jitter_seed()) {
            Some(d) => d,
            None => return,
        };
        println!(
            "[拼多多] 已连续采集 {} 个 SKU，停顿 {}s 后继续（模拟浏览间断，可随时取消）",
            index,
            rest.as_secs()
        );
        let deadline = std::time::Instant::now() + rest;
        while std::time::Instant::now() < deadline {
            if cancel.load(Ordering::Relaxed) {
                return;
            }
            tokio::time::sleep(COOLDOWN_TICK).await;
        }
    }

    /// 等待拼多多窗口页面到达 complete 状态（最多 10 秒）。
    async fn wait_page_ready(&self) -> Result<()> {
        for _i in 1..=20 {
            let ready = {
                let d: &dyn BrowserDriver = self.driver.as_ref();
                d.pdd_source_evaluate("document.readyState === 'complete'")
                    .await?
            };
            if ready.as_bool() == Some(true) {
                return Ok(());
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
        Err(anyhow!("拼多多货源窗口页面加载超时"))
    }

    /// 只读采集一次当前页面现场（不导航、不上传，不算业务请求）。
    async fn current_page_state(&self) -> Option<PddPageState> {
        let d: &dyn BrowserDriver = self.driver.as_ref();
        match d.pdd_source_evaluate(PDD_PAGE_STATE_JS).await {
            Ok(v) => Some(parse_pdd_page_state(&v)),
            Err(e) => {
                println!("[拼多多] 当前页面探针执行失败: {}", e);
                None
            }
        }
    }

    /// 若窗口已停在可用的批发站搜索页，直接复用；需要重新导航时返回 `None`。
    /// 判定抽到 [`can_reuse_search_page`]，避免「强制重新导航」被 Electron 侧
    /// 同 URL 跳过而退化成空操作（详见该函数的注释）。
    async fn reuse_search_page(&self) -> Option<PddPageState> {
        let state = self.current_page_state().await?;
        if !can_reuse_search_page(&state) {
            println!(
                "[拼多多] 当前搜索页不可复用，强制重新导航: {}",
                state.brief()
            );
            return None;
        }
        println!(
            "[拼多多] 已在批发站搜索页，跳过整页导航: {}",
            state.brief()
        );
        Some(state)
    }

    /// 窗口是否停在了拼多多批发站搜索页（图搜入口可用的前提）。
    ///
    /// 与参考扩展一致：图搜直接在 `/search` 搜索页进行，不再从首页上传后等跳转。
    ///
    /// 历史故障：预热导航的结果被 `let _ =` 吞掉，导航失败/被风控重定向时仍继续跑图搜，
    /// 最终只留下一句「stage=entry-not-found」，看不出是「没到批发站」还是「结构变了」。
    /// 这里把判定前移，导航失败直接报 `PageError`，不再产生误导性的图搜失败。
    /// `allow_reuse=false` 用于人工登录成功后：登录过程已把窗口带离搜索页（可能停在
    /// 登录页或首页空结果页），必须强制整页导航回 `/search` 并重新自检，不能复用残留页。
    async fn ensure_entry_page(&self, allow_reuse: bool) -> Result<PddPageState, String> {
        // 已经停在批发站搜索页就直接复用，不做整页导航。
        // 每个 SKU 都 `loadURL(/search)` 会形成固定节奏
        // （search → detail → detail → search…），这是最容易被识别的自动化模式；
        // 而图搜本身是 SPA 内动作，不需要重新加载文档。
        if allow_reuse {
            if let Some(state) = self.reuse_search_page().await {
                return Ok(state);
            }
        }

        let mut last: Option<PddPageState> = None;
        for attempt in 1..=2u32 {
            let nav = {
                let d: &dyn BrowserDriver = self.driver.as_ref();
                // 走到这里说明窗口不在可复用状态（占位页 / 旧结果页 / 页面异常），
                // 必须真正重载文档。普通 navigate 会在 URL 相同时跳过加载，导致
                // 本函数的「强制重新导航」变成空操作。
                d.pdd_source_navigate_force(PDD_SEARCH_URL).await
            };
            match nav {
                Ok(v) => {
                    if v.get("navigated").and_then(|x| x.as_bool()) != Some(true) {
                        let err = v
                            .get("error")
                            .and_then(|x| x.as_str())
                            .unwrap_or("未知原因")
                            .to_string();
                        println!(
                            "[拼多多] 第{}次导航批发站搜索页失败: {}",
                            attempt, err
                        );
                        last = None;
                        tokio::time::sleep(Duration::from_secs(1)).await;
                        continue;
                    }
                }
                Err(e) => {
                    println!(
                        "[拼多多] 第{}次导航批发站搜索页 RPC 失败: {}",
                        attempt, e
                    );
                    tokio::time::sleep(Duration::from_secs(1)).await;
                    continue;
                }
            }

            let _ = self.wait_page_ready().await;

            let state = {
                let d: &dyn BrowserDriver = self.driver.as_ref();
                match d.pdd_source_evaluate(PDD_PAGE_STATE_JS).await {
                    Ok(v) => parse_pdd_page_state(&v),
                    Err(e) => {
                        println!("[拼多多] 页面现场探针执行失败: {}", e);
                        PddPageState::default()
                    }
                }
            };
            println!(
                "[拼多多] 第{}次页面自检: {}",
                attempt,
                state.brief()
            );

            if !state.on_pdd() {
                last = Some(state);
                tokio::time::sleep(Duration::from_secs(1)).await;
                continue;
            }
            if state.is_login_wall() {
                return Err("login-wall".to_string());
            }
            // 验证浮层挂在页面上时，导航/点相机都只会被挡，且会继续抬高风险分。
            // 交由入口的「等待人工过验证」处理，不要硬等 12s 水合窗口。
            if state.is_captcha() {
                println!(
                    "[拼多多] 第{}次自检命中验证浮层: {}",
                    attempt,
                    state.brief()
                );
                return Err("captcha".to_string());
            }
            // 频控兜底页：页面结构没变、账号也是登录态，硬等水合窗口只会白等 12s。
            // 必须前移成明确错误并开启冷却，避免后续 SKU 继续打请求。
            if state.is_rate_limited() {
                println!(
                    "[拼多多] 第{}次自检命中频控页: {}",
                    attempt,
                    state.brief()
                );
                self.start_cooldown();
                return Err("rate-limited".to_string());
            }
            // 白屏/风控拦截页：等到 readyState complete 还是没内容，说明不是「还没画完」，
            // 重试一次导航；两轮都白屏再判失败。
            if state.is_blank() {
                println!(
                    "[拼多多] 第{}次自检为白屏（无内容且无输入控件），重试导航",
                    attempt
                );
                last = Some(state);
                tokio::time::sleep(Duration::from_secs(1)).await;
                continue;
            }
            return Ok(state);
        }

        match last {
            Some(s) => Err(format!("wrong-page: {}", s.brief())),
            None => Err("navigate-failed".to_string()),
        }
    }

    /// 等待图搜结果页并解析（结果卡片 / 无同款 / 登录墙 / 稳定态）。
    ///
    /// 关键约束：**必须确认页面已经跳到 `/search?imgUrl=...` 才采信解析结果**。
    /// 上传完成后页面跳转有延迟，此前若只按「页面上有商品链接」判定，
    /// 会把还没有跳转的首页（`https://pifa.pinduoduo.com/`）当成结果页，
    /// 于是首页推荐位那十几个商品成为每个 SKU 的「图搜结果」——
    /// 程序就在这一小批固定商品页之间反复访问，永远前进不了。
    /// 现在非结果页一律跳过（继续等），直到超时按失败分诊，不再产出假结果。
    async fn wait_results(&self, cancel: &Arc<AtomicBool>) -> PddWaitOutcome {
        let mut prev_count: Option<u64> = None;
        let mut prev_body_len: Option<usize> = None;
        let mut stable_ticks = 0usize;
        let mut last_url = String::new();
        let mut last_guest = false;
        let mut saw_result_page = false;
        const STABLE_THRESHOLD: usize = 50;
        const REQUIRED_STABLE_TICKS: usize = 2;
        /// 30s：上传后页面还要完成上传请求 + push 跳转，10s 不够。
        const MAX_TICKS: usize = 60;

        for i in 1..=MAX_TICKS {
            if cancel.load(Ordering::Relaxed) {
                println!("[拼多多] 第{}次探测前收到取消信号，提前返回", i);
                return PddWaitOutcome::Cancelled;
            }
            // 登录墙优先判定（未登录会跳 mms.pinduoduo.com/login/sso）
            let wall = {
                let d: &dyn BrowserDriver = self.driver.as_ref();
                d.pdd_source_evaluate(
                    "({u: location.href, t: document.title || '', r: /操作[^，。！\\s]{0,4}频繁|请稍后再试/.test((document.body && (document.body.innerText || document.body.textContent)) || ''), c: (function(){var b=(document.body&&(document.body.innerText||document.body.textContent))||''; if(/请向右滑块完成拼图|向右滑块|拖动滑块|滑动拼图|滑块验证|拼图验证|请完成安全验证|安全验证|安全校验/.test(b)) return true; var fs=document.querySelectorAll('iframe'); for(var i=0;i<fs.length;i++){ if(/verify|captcha|slider/i.test(fs[i].getAttribute('src')||'')) return true; } return false;})()})"
                )
                .await
            };
            if let Ok(v) = wall {
                let u = v.get("u").and_then(|x| x.as_str()).unwrap_or("");
                let t = v.get("t").and_then(|x| x.as_str()).unwrap_or("");
                if is_login_wall(u, t) {
                    println!(
                        "[拼多多] 检测到登录墙: {}（请先在拼多多窗口完成登录）",
                        u
                    );
                    return PddWaitOutcome::Failed("login-wall".to_string());
                }
                // 结果页弹出滑块验证：不能继续等结果，更不能当「无同款」草草结束。
                if v.get("c").and_then(|x| x.as_bool()) == Some(true) {
                    println!(
                        "[拼多多] 结果页出现滑块验证（url={}），停止等待",
                        u
                    );
                    // O6 通道埋点（链 A）：滑块在结果页等待阶段新产生，标注 chain=a，
                    // 与 wait_human_verify_if_needed() 放弃期的链 B 会话复用跳过区分。
                    // 上一批埋点行按契约保留（不删）；O3 在其后补通道停用与扩展字段。
                    log::info!("event=pdd_channel chain=a stage=result_wait reason=captcha");
                    pdd_channel_on_captcha("a", "result");
                    return PddWaitOutcome::Failed("captcha".to_string());
                }
                // 图搜结果页也可能被限流成空壳：不能当「无同款」草草结束。
                if v.get("r").and_then(|x| x.as_bool()) == Some(true) {
                    println!(
                        "[拼多多] 结果页命中频控文案（url={}），开启冷却",
                        u
                    );
                    self.start_cooldown();
                    return PddWaitOutcome::Failed("rate-limited".to_string());
                }
            }

            let parse_res = {
                let d: &dyn BrowserDriver = self.driver.as_ref();
                d.pdd_source_evaluate(PDD_PARSE_RESULT_JS).await
            };
            match parse_res {
                Ok(v) => {
                    let p = parse_image_search_probe(&v);
                    let on_result_page = accept_probe_as_result(&p);
                    let has_results = p.count > 0 && !p.no_result && !p.first_href.is_empty();
                    last_url = p.url.clone();
                    last_guest = p.guest;
                    println!(
                        "[拼多多] 第{}次探测：count={} firstHref={} stage={} noResult={} bodyTextLength={} title={} url={} 结果页={}",
                        i,
                        p.count,
                        truncate(&p.first_href, 100),
                        p.stage,
                        p.no_result,
                        p.body_text_length,
                        truncate(&p.title, 60),
                        truncate(&p.url, 100),
                        on_result_page
                    );

                    // 主路径：页面跳到了 /search?imgUrl= 结果页（已登录态常见形态）。
                    if on_result_page {
                        saw_result_page = true;
                        if has_results {
                            return PddWaitOutcome::Results(p);
                        }
                        if p.no_result {
                            return PddWaitOutcome::Results(p);
                        }
                        if page_body_stable(
                            prev_count,
                            prev_body_len,
                            p.count,
                            p.body_text_length,
                            STABLE_THRESHOLD,
                        ) {
                            stable_ticks += 1;
                            if stable_ticks >= REQUIRED_STABLE_TICKS {
                                return PddWaitOutcome::Results(p);
                            }
                        } else {
                            stable_ticks = 0;
                        }
                        prev_count = Some(p.count);
                        prev_body_len = Some(p.body_text_length);
                        tokio::time::sleep(Duration::from_millis(500)).await;
                        continue;
                    }

                    // 关键硬约束：只有页面**跳转到 `/search?imgUrl=` 结果页**才采信解析结果。
                    // 首页 / 其它页即使渲染了商品卡片（首页推荐位），也一律不可采信——
                    // 否则会把首页固定推荐位当成图搜结果，表现为「无论搜什么最终都跳到
                    // 同一个商品详情页」。游客态下 PDD 可能不跳转而把首页推荐位当结果，
                    // 因此这里**绝不**接受「未跳转 + 页面有商品卡片」这种假结果。
                    // 游客态的图搜需要登录，未跳转时应按「登录墙」分诊（见下方超时分支）。

                    // 既没跳转到结果页、容器内也没有结果：继续轮询（区别于已渲染结果页）。
                    if i == 1 || i % 10 == 0 {
                        println!(
                            "[拼多多] 第{}次探测：尚未跳转到图搜结果页（当前停留在 {}），继续等待上传跳转",
                            i,
                            truncate(&p.url, 90)
                        );
                    }
                    tokio::time::sleep(Duration::from_millis(500)).await;
                }
                Err(e) => {
                    println!("[拼多多] 第{}次探测：解析脚本执行异常: {}", i, e);
                }
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }

        // 走到这里说明一直没有拿到可信的结果页现场，按「未跳转 / 超时」分诊，
        // 不再返回首页解析出的假结果。
        // 若始终停在批发站首页且是游客态 → 图搜上传未真正触发搜索（多为未登录），
        // 按「登录墙」分诊，提示用户先登录，而不是把首页推荐位当货源。
        if !saw_result_page && last_guest {
            println!(
                "[拼多多] 图搜后始终未跳转到 imgUrl 结果页且为游客态（未登录）：图搜上传大概率被拼多多禁用，请先在拼多多货源窗口登录或配置 cookie"
            );
            return PddWaitOutcome::Failed("login-wall".to_string());
        }
        classify_wait_timeout(saw_result_page, &last_url)
    }

    /// 图搜前置：停在搜索页 → 确认登录（游客态自愈）→ 注入主图上传。
    ///
    /// 返回 `Some(results)` 表示应直接把它当作本次采集结果返回（登录墙 / 上传失败 / 窗口失效），
    /// `None` 表示已提交图搜，可进入结果页等待。
    async fn prepare_image_search(
        &self,
        main_image_url: &str,
        cancel: &Arc<AtomicBool>,
    ) -> Option<Vec<SourceFindResult>> {
        // 预热：回到批发站首页建立登录态上下文（导航结果不再被吞，失败直接分诊返回）。
        match self.ensure_entry_page(true).await {
            Ok(state) => {
                if !state.has_camera {
                    // 页面到了批发站但相机入口还没渲染：探针内部还会再等一段水合时间，
                    // 这里只做提示，不提前放弃。
                    println!(
                        "[拼多多] 搜索页已就绪但相机入口暂未渲染，交由探针等待: {}",
                        state.brief()
                    );
                }
            }
            Err(reason) => {
                if reason == "login-wall" {
                    println!(
                        "[拼多多] 检测到登录墙：请先在拼多多货源窗口完成登录后再采集"
                    );
                    return Some(vec![SourceFindResult::Ali1688NotLoggedIn]);
                }
                if reason == "captcha" {
                    return Some(vec![SourceFindResult::PageError(
                        "拼多多挂着滑块验证：请在拼多多货源窗口手动完成验证后重跑本任务"
                            .to_string(),
                    )]);
                }
                if reason == "rate-limited" {
                    return Some(vec![SourceFindResult::PageError(
                        "拼多多触发频控（操作太过频繁），本轮已跳过并进入冷却；请稍后重试，并调小「设置 → 拼多多采集条数」".to_string(),
                    )]);
                }
                return Some(vec![SourceFindResult::PageError(format!(
                    "拼多多批发站搜索页未就绪: {}",
                    reason
                ))]);
            }
        }

        // 登录态硬前置（游客态会先引导人工登录并等待）。
        // 成功登录会把窗口带离搜索页，必须强制重进一次并复核登录态：
        // 登录页探针的 loggedIn 恒 false，不复核会把「还在登录页」当成已登录。
        match self.ensure_logged_in(cancel).await {
            Ok(LoginRecovery::None) => {}
            Ok(LoginRecovery::Recovered) => {
                if let Err(reason) = self.ensure_entry_page(false).await {
                    return Some(vec![SourceFindResult::PageError(format!(
                        "拼多多登录后搜索页未就绪: {}",
                        reason
                    ))]);
                }
                // 强制重进后必须**明确**确认 LoggedIn 才发图搜：水合未完、
                // 或仍停在登录页时探针会回落 Unknown，放行即等于在未确认态发请求。
                let (state, _) = self.check_login_state().await;
                if state != PddLoginState::LoggedIn {
                    println!(
                        "[拼多多] 回到搜索页后未能确认登录态（{:?}），本轮按未登录结束",
                        state
                    );
                    return Some(vec![SourceFindResult::Ali1688NotLoggedIn]);
                }
            }
            Err(reason) => {
                println!("[拼多多] {}", reason);
                return Some(vec![SourceFindResult::Ali1688NotLoggedIn]);
            }
        }

        self.upload_main_image(main_image_url).await
    }

    /// 以图搜款：主进程下载主图 → 注入页面 → 模拟 file input 上传。
    ///
    /// 上传成功后页面自行跳转 `/search?imgUrl=...`（上传失败不抛错，按 reason/stage 分诊）。
    /// 注意：注入成功 ≠ 已跳转，`wait_results` 会等真正的 `/search?imgUrl=` 出现。
    async fn upload_main_image(&self, main_image_url: &str) -> Option<Vec<SourceFindResult>> {
        let d: &dyn BrowserDriver = self.driver.as_ref();
        match d.pdd_source_image_search(main_image_url).await {
            Ok(v) => {
                let ok = v.get("ok").and_then(|x| x.as_bool()).unwrap_or(false);
                if ok {
                    // observed=no-visible-reaction 表示 dropzone 没给出任何反馈，
                    // 通常随后不会跳转 —— 先记一句，便于区分「上传慢」与「没触发」。
                    let observed = v
                        .get("observed")
                        .and_then(|x| x.as_str())
                        .unwrap_or("")
                        .to_string();
                    println!(
                        "[拼多多] 图片已注入上传控件: stage={} observed={} size={}",
                        v.get("stage").and_then(|x| x.as_str()).unwrap_or(""),
                        if observed.is_empty() {
                            "无"
                        } else {
                            &observed
                        },
                        v.get("size").and_then(|x| x.as_u64()).unwrap_or(0)
                    );
                    if observed == "no-visible-reaction" {
                        println!(
                            "[拼多多] 页面对上传无可见反应，图搜跳转可能不会发生（若随后报「未跳转到结果页」即为此因）"
                        );
                    }
                    None
                } else {
                    let reason = v
                        .get("reason")
                        .and_then(|x| x.as_str())
                        .unwrap_or("未知原因")
                        .to_string();
                    let stage = v
                        .get("stage")
                        .and_then(|x| x.as_str())
                        .unwrap_or("")
                        .to_string();
                    println!("[拼多多] 图片上传失败: {}", reason);
                    // 登录墙归到「需人工登录」；验证浮层单独提示，别混成登录失效。
                    if stage == "login-wall" {
                        println!(
                            "[拼多多] 图搜入口不可用（stage={}）：请先在拼多多货源窗口登录",
                            stage
                        );
                        return Some(vec![SourceFindResult::Ali1688NotLoggedIn]);
                    }
                    if stage == "captcha" {
                        return Some(vec![SourceFindResult::PageError(format!(
                            "拼多多滑块验证未通过（{}）：请在拼多多货源窗口手动完成验证后重跑任务",
                            truncate(&reason, 120)
                        ))]);
                    }
                    // 频控：不是页面结构问题，重试没有意义，直接开启冷却。
                    if stage == "rate-limited" {
                        self.start_cooldown();
                        return Some(vec![SourceFindResult::PageError(format!(
                            "拼多多触发频控（{}），已停止本轮采集并进入冷却",
                            truncate(&reason, 120)
                        ))]);
                    }
                    Some(vec![SourceFindResult::PageError(format!(
                        "拼多多图片上传失败: {}",
                        reason
                    ))])
                }
            }
            Err(e) => {
                self.mark_dead_if_window_gone().await;
                Some(vec![SourceFindResult::PageError(format!(
                    "拼多多图片上传 RPC 失败: {}",
                    e
                ))])
            }
        }
    }

    /// 按相似度顺序逐条进入详情页抽取货源（只看前 `actual_count` 条）。
    /// `gate` 存在时：基础规则否决的货源当场丢弃，攒够 `target` 条合格即停。
    async fn extract_detail_pages(
        &self,
        probe: &ImageSearchProbe,
        targets: &[String],
        actual_count: usize,
        cancel: &Arc<AtomicBool>,
        gate: Option<&crate::application::sourcing_service::relevance::SourceGate>,
        target: usize,
    ) -> Vec<SourceFindResult> {
        let ch_started = std::time::Instant::now();
        let mut results: Vec<SourceFindResult> = Vec::with_capacity(actual_count);
        let mut nav_fail_streak = 0usize;
        let mut accepted = 0usize;
        // 以下两个计数仅用于耗时埋点汇总，不参与任何业务判定。
        let mut processed = 0usize;
        let mut dropped = 0usize;
        // O3：本轮是否命中过 captcha；命中则不得算作成功冒烟。
        let mut hit_captcha = false;
        // 结果页卡片图按归一化后的详情链接索引，与 targets 对齐；
        // 详情页图片抽取失败时兜底，避免货源记录 image 为空。
        let fallback_by_target: HashMap<String, String> = probe
            .image_by_href
            .iter()
            .filter_map(|(k, v)| {
                let t = build_pdd_detail_url(k);
                if t.is_empty() {
                    None
                } else {
                    Some((t, v.clone()))
                }
            })
            .collect();
        for (idx, href) in targets.iter().take(actual_count).enumerate() {
            if cancel.load(Ordering::Relaxed) {
                println!(
                    "[拼多多] 处理第{}条详情页前收到取消信号，已处理{}条，提前返回",
                    idx + 1,
                    results.len()
                );
                break;
            }
            processed += 1;
            // 结果页出结果后毫秒级跳首条详情极易触发风控：首条单独抖动节流，可被取消。
            if idx == 0 && !throttle_before_first_detail(cancel).await {
                break;
            }
            // 详情页之间随机节流：等间隔请求本身就是机器人特征，比单纯拉长间隔更关键。
            if idx > 0 {
                tokio::time::sleep(pdd_throttle_delay(pdd_jitter_seed())).await;
                if cancel.load(Ordering::Relaxed) {
                    println!("[拼多多] 节流等待中收到取消信号，提前返回");
                    break;
                }
            }
            let detail_url = build_pdd_detail_url(href);
            println!(
                "[拼多多] 进入第 {}/{} 条详情页: {}",
                idx + 1,
                actual_count,
                truncate(&detail_url, 120)
            );
            let nav_started = std::time::Instant::now();
            {
                let d: &dyn BrowserDriver = self.driver.as_ref();
                if let Err(e) = d.pdd_source_navigate(&detail_url).await {
                    crate::log_latency(
                        "-",
                        "拼多多-详情导航",
                        nav_started,
                        &format!("条序={}/{} 结果=失败", idx + 1, actual_count),
                    );
                    let msg = format!("{}", e);
                    println!(
                        "[拼多多] 进入第 {} 条详情页失败: {}",
                        idx + 1,
                        msg
                    );
                    results.push(SourceFindResult::PageError(format!(
                        "进入第 {} 条详情页失败: {}",
                        idx + 1,
                        msg
                    )));
                    // 窗口已销毁 / 未打开 = 后续每一条都会以同样方式失败，
                    // 继续循环只是在死窗口上空转（历史日志里出现过连失败 9 条）。
                    if is_fatal_window_error(&msg) {
                        println!(
                            "[拼多多] 货源窗口已失效，终止本次剩余 {} 条详情页采集",
                            actual_count - idx - 1
                        );
                        self.mark_dead();
                        break;
                    }
                    nav_fail_streak += 1;
                    if nav_fail_streak >= 3 {
                        println!(
                            "[拼多多] 连续 {} 条详情页导航失败，提前结束本次采集",
                            nav_fail_streak
                        );
                        break;
                    }
                    continue;
                }
            }
            crate::log_latency(
                "-",
                "拼多多-详情导航",
                nav_started,
                &format!("条序={}/{} 结果=成功", idx + 1, actual_count),
            );
            nav_fail_streak = 0;
            let ready_started = std::time::Instant::now();
            let _ = self.wait_page_ready().await;
            crate::log_latency(
                "-",
                "拼多多-详情等待就绪",
                ready_started,
                &format!("条序={}/{}", idx + 1, actual_count),
            );

            let extract_started = std::time::Instant::now();
            let checked = self.extract_detail_checked().await;
            crate::log_latency(
                "-",
                "拼多多-详情抽取",
                extract_started,
                &format!(
                    "条序={}/{} 结果={}",
                    idx + 1,
                    actual_count,
                    if checked.is_ok() { "ok" } else { "err" }
                ),
            );
            // 风控与验证都不同于普通「抽取失败」：必须停掉本轮剩余详情页，
            // 否则是在限流/验证未通过的窗口里继续打请求，越撞越深。
            let rate_limited = checked
                .as_ref()
                .err()
                .map(|e| e.is_rate_limited())
                .unwrap_or(false);
            let needs_human = checked
                .as_ref()
                .err()
                .map(|e| e.needs_human())
                .unwrap_or(false);
            let fallback_image = fallback_by_target
                .get(&detail_url)
                .cloned()
                .unwrap_or_default();
            let extract: Result<SourceProduct, String> = match checked {
                Ok(mut sp) => {
                    sp.platform = "pdd".to_string();
                    if sp.image.is_empty() && !fallback_image.is_empty() {
                        println!(
                            "[拼多多] 第 {} 条详情未取到主图，改用结果页卡片图",
                            idx + 1
                        );
                        sp.image = fallback_image;
                    }
                    Ok(sp)
                }
                Err(e) => Err(e.reason()),
            };
            let classify_started = std::time::Instant::now();
            let mut result =
                classify_image_search(false, probe.count, probe.no_result, &detail_url, extract);
            crate::log_latency(
                "-",
                "拼多多-结果分类",
                classify_started,
                &format!("条序={}/{}", idx + 1, actual_count),
            );
            if rate_limited {
                result = SourceFindResult::PageError(
                    "拼多多触发频控（操作太过频繁/该商品已售罄），已停止本轮剩余详情页采集并进入冷却".to_string(),
                );
            }
            if needs_human {
                hit_captcha = true;
                result = SourceFindResult::PageError(
                    "拼多多弹出滑块验证：已停止本轮剩余详情页采集，请在拼多多货源窗口手动完成验证"
                        .to_string(),
                );
            }
            match &result {
                SourceFindResult::Found(sp) => {
                    // 基础相关性闸门：不相关货源当场丢弃，不计入早停名额。
                    let gate_started = std::time::Instant::now();
                    let rejected = gate.and_then(|g| g.reject_reason(sp));
                    crate::log_latency(
                        "-",
                        "拼多多-相关性闸门",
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
                        println!(
                            "[拼多多] 第 {} 条货源不相关，丢弃 | 原因={} | 标题={}",
                            idx + 1,
                            reason,
                            truncate(&sp.spec, 60)
                        );
                        dropped += 1;
                        continue;
                    }
                    println!(
                        "[拼多多] 第 {} 条已找到货源: {} 价格={} 相似度排名={}",
                        idx + 1,
                        sp.spec,
                        sp.price,
                        idx + 1
                    );
                }
                SourceFindResult::DetailExtractFailed { reason } => {
                    println!(
                        "[拼多多] 第 {} 条详情抽取失败: {}",
                        idx + 1,
                        reason
                    );
                }
                SourceFindResult::PageError(msg) => {
                    println!("[拼多多] 第 {} 条页面异常: {}", idx + 1, msg);
                }
                // 本循环不会产生这三种终态；显式列出以便枚举新增时编译期暴露。
                SourceFindResult::NoMainImage
                | SourceFindResult::Ali1688NotLoggedIn
                | SourceFindResult::ImageSearchNoResult => {}
            }
            results.push(result);
            if needs_human {
                println!(
                    "[拼多多] 命中滑块验证，终止本次剩余 {} 条详情页采集；下一个 SKU 入口会等待人工过验证",
                    actual_count - idx - 1
                );
                break;
            }
            if rate_limited {
                self.start_cooldown();
                println!(
                    "[拼多多] 命中频控，终止本次剩余 {} 条详情页采集",
                    actual_count - idx - 1
                );
                break;
            }
            if gate.is_some() && target > 0 {
                if let Some(last) = results.last() {
                    if matches!(last, SourceFindResult::Found(_)) {
                        accepted += 1;
                        if accepted >= target {
                            println!(
                                "[拼多多] 已攒够 {} 条合格货源，停止抓取剩余 {} 条候选详情页",
                                accepted,
                                actual_count - idx - 1
                            );
                            break;
                        }
                    }
                }
            }
        }

        // 本轮拿到有效货源 = 限流已解除，退避计数归零，下次命中重新从 45s 起算。
        let has_found = results
            .iter()
            .any(|r| matches!(r, SourceFindResult::Found(_)));
        if has_found {
            self.reset_cooldown_streak();
            // O3：仅「成功一条 SKU 且本轮无 captcha」才推进冒烟，杜绝绕过 smoke。
            if !hit_captcha {
                pdd_channel_note_smoke_success();
            }
        }

        println!(
            "[拼多多] 本次采集完成，共处理 {} 条结果，成功 {} 条",
            results.len(),
            results
                .iter()
                .filter(|r| matches!(r, SourceFindResult::Found(_)))
                .count()
        );
        crate::log_latency(
            "-",
            "拼多多-通道累计",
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

    /// 详情页抽取的完整分诊：风控 / 售罄 / 空壳 / 正常，供内部循环与 trait 共用。
    ///
    /// 旧路径直接 `from_detail_json` → `Ok(sp)` → `Found(sp)`，频控空壳页因此入库。
    async fn extract_detail_checked(&self) -> Result<SourceProduct, PddDetailFailure> {
        let rpc_started = std::time::Instant::now();
        log::info!("[拼多多详情] 开始抽取详情页数据");
        let rpc_res = {
            let d: &dyn BrowserDriver = self.driver.as_ref();
            d.pdd_source_extract_detail()
                .await
                .map_err(|e| PddDetailFailure::Failed(format!("{}", e)))
        };
        crate::log_latency(
            "-",
            "拼多多-详情RPC",
            rpc_started,
            &format!("结果={}", if rpc_res.is_ok() { "ok" } else { "err" }),
        );
        let raw = rpc_res?;
        if raw.is_null() {
            return Err(PddDetailFailure::Failed(
                "拼多多详情探针返回空结果（页面结构变化或未登录）".to_string(),
            ));
        }
        match parse_pdd_detail_state(&raw) {
            PddDetailState::RateLimited(hint) => {
                return Err(PddDetailFailure::RateLimited(hint));
            }
            PddDetailState::SoldOut(hint) => {
                return Err(PddDetailFailure::SoldOut(hint));
            }
            PddDetailState::Captcha(hint) => {
                return Err(PddDetailFailure::Captcha(hint));
            }
            PddDetailState::Ok => {}
        }
        let sp = SourceProduct::from_detail_json(&raw);
        if !is_valid_pdd_source(&sp) {
            return Err(PddDetailFailure::Invalid(format!(
                "详情数据不完整（price={} spec={}），拒绝入库",
                sp.price,
                truncate(&sp.spec, 60)
            )));
        }
        log_detail_result(&sp, &raw);
        Ok(sp)
    }

    /// 图搜主流程：上传主图 → 等结果页 → 取前 `limit` 条候选逐条抓详情。
    /// `gate` 存在时逐条做基础相关性判定并按 `target` 早停（见 trait 的 gated 方法）。
    async fn run_image_search(
        &self,
        main_image_url: &str,
        limit: usize,
        cancel: Arc<AtomicBool>,
        gate: Option<&crate::application::sourcing_service::relevance::SourceGate>,
        target: usize,
    ) -> Vec<SourceFindResult> {
        // O3：通道已被 captcha 熔断时零业务请求直接短路（不 try_recover、不导航、不上传）。
        if pdd_channel_short_circuit() {
            return vec![];
        }
        if !self.try_recover().await {
            println!("[拼多多] 货源窗口已失效且无法恢复，跳过本次采集");
            return vec![SourceFindResult::PageError("货源窗口已失效".to_string())];
        }
        if cancel.load(Ordering::Relaxed) {
            println!("[拼多多] 入口收到取消信号，直接返回");
            return vec![];
        }
        if main_image_url.is_empty() {
            return vec![SourceFindResult::NoMainImage];
        }

        // 上一个 SKU 命中频控后进入冷却：在入口排队等待，期间不发任何请求。
        // 直接跳过会把后续每个 SKU 都变成一条「页面异常」，等待才能真正降速恢复。
        if !self.cooldown_remaining().is_zero() {
            self.wait_cooldown(&cancel).await;
            if cancel.load(Ordering::Relaxed) {
                println!("[拼多多] 频控冷却等待中收到取消信号，直接返回");
                return vec![];
            }
        }

        // 连续采集到一定数量后插一次长停顿，打断「连搜几十个同款」的固定模式。
        self.rest_between_bursts(&cancel).await;
        if cancel.load(Ordering::Relaxed) {
            println!("[拼多多] 批量停顿中收到取消信号，直接返回");
            return vec![];
        }

        // 窗口里可能还挂着上一个 SKU 留下的滑块验证：先等人工过一次，期间零业务请求。
        // 直接跳过或硬重试只会让后续每个 SKU 都撞同一道验证。
        if !self.wait_human_verify_if_needed(&cancel).await {
            return vec![SourceFindResult::PageError(
                "拼多多需要人工完成滑块验证：请在拼多多货源窗口拖过滑块后重跑任务（本轮已跳过）"
                    .to_string(),
            )];
        }

        let prep_started = std::time::Instant::now();
        if let Some(early) = self.prepare_image_search(main_image_url, &cancel).await {
            crate::log_latency("-", "拼多多-图搜提交与导航", prep_started, "结果=提前返回");
            return early;
        }
        crate::log_latency("-", "拼多多-图搜提交与导航", prep_started, "结果=成功");

        // 等待结果页渲染 / 登录墙 / 图搜跳转
        let wait_started = std::time::Instant::now();
        let wait_outcome = self.wait_results(&cancel).await;
        let wait_tag = match &wait_outcome {
            PddWaitOutcome::Results(_) => "results",
            PddWaitOutcome::Failed(_) => "failed",
            PddWaitOutcome::Cancelled => "cancelled",
        };
        crate::log_latency(
            "-",
            "拼多多-结果页等待探测",
            wait_started,
            &format!("结果={}", wait_tag),
        );
        let probe = match wait_outcome {
            PddWaitOutcome::Results(p) => p,
            PddWaitOutcome::Cancelled => {
                println!("[拼多多] 等待结果页时收到取消信号，直接返回");
                return vec![];
            }
            PddWaitOutcome::Failed(reason) => {
                if reason == "login-wall" {
                    println!(
                        "[拼多多] 检测到登录墙：请先在拼多多货源窗口完成登录后再采集"
                    );
                    return vec![SourceFindResult::Ali1688NotLoggedIn];
                }
                if reason == "rate-limited" {
                    println!("[拼多多] 图搜结果页命中频控，本轮跳过并进入冷却");
                    return vec![SourceFindResult::PageError(
                        "拼多多图搜结果页触发频控（操作太过频繁），已停止本轮采集并进入冷却"
                            .to_string(),
                    )];
                }
                if reason == "captcha" {
                    return vec![SourceFindResult::PageError(
                        "拼多多图搜结果页弹出滑块验证，已停止本轮；请在窗口完成验证后重跑任务"
                            .to_string(),
                    )];
                }
                println!("[拼多多] 图搜结果页未就绪: {}", reason);
                return vec![SourceFindResult::PageError(format!(
                    "拼多多图搜结果页未就绪: {}",
                    reason
                ))];
            }
        };

        if probe.count == 0 || probe.no_result || probe.first_few_hrefs.is_empty() {
            // 游客态的空结果页不是「图搜无同款」：落 no_result 会让补齐任务
            // 认为该平台已采过而永不重采，必须记成 failed 才能重新补采。
            if probe.guest {
                println!("[拼多多] 结果页为游客态空结果，按未登录处理（不记为无同款）");
                return vec![SourceFindResult::Ali1688NotLoggedIn];
            }
            return vec![SourceFindResult::ImageSearchNoResult];
        }

        // 归一化 + 去重：同一 goodsId 只保留一条，且过滤掉非商品链接。
        // 这是「每个商品页面只访问一次」的硬保证：即便结果页里出现重复卡片
        // （推荐位与结果卡片混排时常发生），也不会对同一个 gid 反复导航。
        let targets = normalize_detail_targets(&probe.first_few_hrefs);

        if targets.is_empty() {
            println!("[拼多多] 结果页未解析出可访问的商品详情页，按无同款结束");
            return vec![SourceFindResult::ImageSearchNoResult];
        }

        // 与 1688 同口径：按 top_x × candidate_multiplier 遍历候选，攒够 target
        // 条合格货源才早停。旧版硬编码最多 2 条，而运行时 pdd_top_x=10 期望 10 条
        // 入库，20 条搜索结果里其余 18 条根本不进详情页（2026-11-12 实测）。
        // 风控已由详情间 [3s,7s) 抖动节流 + 频控/验证冷却兜住，不再额外砍候选数。
        let limit = if limit < 1 { 1 } else { limit };
        let actual_count = targets.len().min(limit);
        println!(
            "[拼多多] 命中结果卡片 {} 个，去重后 {} 条，取前 {} 条进入详情页抽取",
            probe.count,
            targets.len(),
            actual_count
        );

        self.extract_detail_pages(&probe, &targets, actual_count, &cancel, gate, target)
            .await
    }
}

/// 详情抽取成功的字段摘要与缺失告警（从 trait 实现中抽出，保持主流程可读）。
fn log_detail_result(sp: &SourceProduct, raw: &Value) {
    if sp.image.is_empty() {
        log::warn!("[拼多多详情] 未提取到商品主图，链接={}", sp.link);
    }
    if sp.skus.is_empty() {
        log::warn!(
            "[拼多多详情] 未提取到 SKU 明细（分规格价格/起批数），链接={}，debug.sku_strategy={:?}",
            sp.link,
            raw.get("debug")
                .and_then(|d| d.get("sku_strategy"))
                .and_then(|s| s.as_str())
        );
    }
    log::info!(
        "[拼多多详情] 解析完成: 标题={}, 价格={}, 运费={}, 重量={}kg, 尺寸={}x{}x{}cm, MOQ={}, 主图={}",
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
}

/// 从结果页链接中筛出可访问的商品详情页：归一化形态 → 过滤入口/图搜/非商品页 → 去重。
///
/// 去重是「每个商品页只访问一次」的硬保证：结果页里推荐位与结果卡片混排时，
/// 同一 goodsId 常以多种 URL 形态出现，先经 `build_pdd_detail_url` 收敛形态再比较。
fn normalize_detail_targets(hrefs: &[String]) -> Vec<String> {
    let mut visited: HashSet<String> = HashSet::new();
    let mut targets: Vec<String> = Vec::new();
    for href in hrefs {
        let detail_url = build_pdd_detail_url(href);
        if detail_url.is_empty() {
            continue;
        }
        if !is_pdd_goods_url(&detail_url)
            || is_pdd_entry_page(&detail_url)
            || is_pdd_image_search_result_page(&detail_url)
        {
            println!(
                "[拼多多] 跳过非商品详情页链接: {}",
                truncate(&detail_url, 100)
            );
            continue;
        }
        if visited.insert(detail_url.clone()) {
            targets.push(detail_url);
        } else {
            println!(
                "[拼多多] 跳过重复商品页: gid={}",
                pdd_goods_id(&detail_url)
            );
        }
    }
    targets
}

/// `wait_results` 的终态：与「取消 / 登录墙 / 未跳转」区分开，
/// 避免把所有异常都抹平成「无结果」或「未登录」。
pub enum PddWaitOutcome {
    /// 已确认停在结果页并完成解析（`count` 可能为 0、`no_result` 可能为 true，由调用方分诊）。
    Results(ImageSearchProbe),
    /// 未拿到可信结果：登录墙 / 始终未跳转 / 结果渲染超时。携带原因便于日志分诊。
    Failed(String),
    /// 收到取消信号，调用方应直接返回空结果。
    Cancelled,
}

#[async_trait::async_trait]
impl SourceCollector for PddSourceCollector {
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
            "拼多多-通道总耗时",
            ch_started,
            &format!(
                "结果条数={} 有效条数={}",
                r.len(),
                r.iter()
                    .filter(|x| matches!(x, SourceFindResult::Found(_)))
                    .count()
            ),
        );
        // 本轮通道结束：1688 通道可能还要跑几分钟，别把 pddWindow 留在商品详情页。
        // 复位到有内容的空闲占位页（本地 data: 页、零业务请求）；不能用 about:blank，
        // 用户侧会看到纯白窗口误判成崩溃。失败只告警，不影响本轮已取得的结果。
        let d: &dyn BrowserDriver = self.driver.as_ref();
        if let Err(e) = d.pdd_source_reset().await {
            log::warn!(
                "[拼多多] 窗口复位到空闲占位页失败（不影响本轮结果）: {}",
                e
            );
        }
        r
    }

    /// trait 入口：复用内部分诊，错误统一转成 anyhow，外部调用方无需知道风控细节。
    async fn extract_detail(&self) -> Result<SourceProduct> {
        self.extract_detail_checked()
            .await
            .map_err(|e| anyhow!(e.reason()))
    }

    async fn close(&mut self) {
        let d: &dyn BrowserDriver = self.driver.as_ref();
        let _ = d.pdd_source_close().await;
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

/// 图搜结果页内容是否已稳定：本轮商品数与上轮相同，且正文长度变化不超过阈值。
/// 上轮快照缺失（首次探测）时一律视为「未稳定」。
fn page_body_stable(
    prev_count: Option<u64>,
    prev_body_len: Option<usize>,
    count: u64,
    body_len: usize,
    body_threshold: usize,
) -> bool {
    match (prev_count, prev_body_len) {
        (Some(pc), Some(pl)) => count == pc && body_len.abs_diff(pl) <= body_threshold,
        _ => false,
    }
}

/// 判定某次探测结果是否可采信为「图搜结果页」。
///
/// **硬约束（历史 bug 修复核心）**：只有 URL 带 `imgUrl=`（图搜真正生效的硬证据）才采信。
/// 首页 / 裸 `/search` 初始页即使渲染了商品卡片（推荐位），也一律不可采信——
/// 否则会把推荐位当成图搜结果，表现为「无论搜什么最终都跳到同一个商品详情页」。
///
/// 相比 `is_pdd_image_search_result_page`（裸 `/search` 也算结果页，供详情页过滤用），
/// 这里收紧为只认 `imgUrl=`：图搜改到 `/search` 页上传后，初始 `/search` 页也带推荐位，
/// 若仍认裸 `/search` 会把初始推荐位误判为图搜结果。
fn accept_probe_as_result(p: &ImageSearchProbe) -> bool {
    is_pdd_image_search_completed(&p.url)
}

/// 图搜是否已真正生效（硬证据）：URL 带 `imgUrl=`。
///
/// 拼多多上传图片成功后会拿到 imageUrl 并把搜索页 URL 更新为 `/search?imgUrl=<imageUrl>`，
/// 该参数即「图搜已触发」的可靠信号；裸 `/search` 可能只是带推荐位的初始搜索页，不能作数。
fn is_pdd_image_search_completed(url: &str) -> bool {
    url.trim().to_ascii_lowercase().contains("imgurl=")
}

/// 等待循环耗尽仍无可信结果时的分诊结论（未跳转 / 未取到 URL / 渲染超时）。
fn classify_wait_timeout(saw_result_page: bool, last_url: &str) -> PddWaitOutcome {
    if saw_result_page {
        PddWaitOutcome::Failed("图搜结果页已到达但结果渲染超时".to_string())
    } else if last_url.is_empty() {
        PddWaitOutcome::Failed("图搜结果页探测失败（未取到页面 URL）".to_string())
    } else {
        PddWaitOutcome::Failed(format!(
            "图搜未跳转到结果页（30s 内一直停留在 {}）",
            truncate(last_url, 120)
        ))
    }
}

#[cfg(test)]
#[path = "tests_pdd_source_collector.rs"]
mod tests_pdd_source_collector;
