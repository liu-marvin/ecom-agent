//! 采集编排服务：真实采集主流程（按任务 URL 列表抓取 Ozon 商品 + 1688 货源，写入采集箱）。
//! 持有运行中任务的取消标志表 `TASK_CANCEL_FLAGS`，供 `TaskService::stop` 触发停止。
//!
//! 拆分说明（行为不变）：
//! - `orchestrator_run.rs` / `orchestrator_core.rs`：`impl CollectionOrchestrator` 各类方法
//! - `worker_setup.rs` / `worker_navigate.rs` / `worker_collect.rs` / `worker_source.rs` / `worker_finalize.rs`：`impl CollectionWorker` 各阶段方法
//! - `CollectionOrchestrator` 类型与 `TASK_CANCEL_FLAGS` 注册表留在本文件，保证 `crate::application::collection_orchestrator::*` 路径稳定。
use crate::application::sourcing_service::relevance_ai::AiRuntime;
use crate::collector_port::{OzonCollector, OverlayNotifier, SourceCollector};
use crate::collectors;
use crate::rule_engine;
use crate::source_collector::SourceFindResult;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, LazyLock};
use tokio::sync::Mutex;

/// 运行中任务的取消标志表。
/// key = task_id，value = 该任务对应的取消信号（true 表示用户请求停止）。
/// run_task 启动时写入，stop_task 置位，任务结束后移除。
static TASK_CANCEL_FLAGS: LazyLock<Mutex<HashMap<i64, Arc<AtomicBool>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub(crate) struct CollectionCheckpoint {
    url_index: usize,
    seen_skus: Vec<i64>,
}

pub struct CollectionOrchestrator;

/// `run` 启动后台采集所需的前置结果。
pub(crate) struct RunPlan {
    id: i64,
    task: Value,
    /// 本次采集是否启用 AI 相关性判定（点「AI采集」按钮时为 true）。
    enable_ai: bool,
    urls: Vec<String>,
    target_count: usize,
    total_expected: i64,
    source_1688_config: Value,
    provider: String,
    method: String,
    domestic: f64,
    agent: f64,
    other: f64,
    min_pm: f64,
    ozon_session_cookie: String,
    plugin_path: String,
    cancel_flag: Arc<AtomicBool>,
    checkpoint: Option<CollectionCheckpoint>,
    resumed_inserted: i64,
}

/// 采集任务的后台执行体。
///
/// 原先 1000+ 行的 `run` 把「配置解析 → 会话初始化 → 逐 URL 滚动采集 →
/// 单商品货源/利润/入库 → 收尾落库」全部内联在一个 `tokio::spawn` 闭包里，
/// 30 多个变量互相写读，任何一处改动都要通读全函数。改为结构体后每个阶段是
/// 独立方法，可变状态显式声明为字段，控制流（跳过/中断/继续）由返回值表达。
struct CollectionWorker {
    // ---- 静态输入（来自 RunPlan）----
    id: i64,
    task: Value,
    urls: Vec<String>,
    target_count: usize,
    /// 本任务期望入库总数（= target_count × URL 数，至少 1），用于换算进度。
    total_expected: i64,
    /// 参与采集的 URL 数（上限 20），仅用于日志展示。
    total_urls: f64,
    provider: String,
    method: String,
    domestic: f64,
    agent: f64,
    other: f64,
    min_pm: f64,
    adr: f64,
    rate: f64,
    ozon_session_cookie: String,
    plugin_path: String,
    a1688_cookie: String,
    has_1688: bool,
    pdd_enabled: bool,
    pdd_cookie: String,
    pdd_top_x: usize,
    source_top_x: usize,
    /// AI 相关性判定开关与运行期依赖（按任务装配一次，全任务复用）。
    enable_ai: bool,
    ai_runtime: Option<Arc<AiRuntime>>,
    show_overlay: bool,
    parsed_rules: rule_engine::CustomRules,
    selection_type: String,
    cancel_flag: Arc<AtomicBool>,
    checkpoint: Option<CollectionCheckpoint>,

    // ---- 运行期状态 ----
    inserted: i64,
    saw_candidates: bool,
    missing_sales_candidates: usize,
    /// 因「月销量=0」被丢弃的候选数（区别于「面板缺失 unknown」与「无货源/规则过滤」）。
    discarded_zero_sales: usize,
    /// 目标链接中疑似单品详情页（/product/...）的数量，用于失败时给出更精准的提示。
    product_page_urls: usize,
    logs: Vec<String>,
    stats: SourceFindStats,
    pdd_stats: SourceFindStats,
    col_slot: Option<Box<dyn OzonCollector>>,
    driver_arc: Option<Arc<crate::electron_driver::ElectronDriver>>,
    source_collector: Option<Box<dyn SourceCollector>>,
    pdd_collector: Option<Box<dyn SourceCollector>>,
    /// 上次尝试重建货源通道的时间：按 SKU 重建需 60s 冷却，避免开窗风暴。
    last_channel_retry: Option<std::time::Instant>,
    active_url_index: Option<usize>,
    overlay: Arc<dyn OverlayNotifier>,
}

/// 滚动采集的跨轮次状态。
/// 抽出为独立结构，避免 `scroll_collect` 里散落 5 个互相牵连的可变计数。
struct ScrollState {
    seen: HashSet<i64>,
    restart_count: usize,
    no_new_streak: usize,
    err_streak: usize,
    /// 滚动后商品数量未增加的连续次数。
    content_unchanged_streak: usize,
}

impl ScrollState {
    /// 从检查点恢复本 URL 已处理的 SKU 集合。
    fn from_checkpoint(checkpoint: Option<&CollectionCheckpoint>, idx: usize) -> Self {
        Self {
            seen: checkpoint
                .filter(|c| c.url_index == idx)
                .map(|c| c.seen_skus.iter().copied().collect())
                .unwrap_or_default(),
            restart_count: 0,
            no_new_streak: 0,
            err_streak: 0,
            content_unchanged_streak: 0,
        }
    }
}

/// 单轮滚动采集的走向。
enum RoundFlow {
    /// 正常走完一轮，附带本轮的滚动结果（供停止条件判定）。
    Proceed(collectors::ScrollResult),
    /// 会话已重启，跳过本轮剩余步骤（需 `continue` 外层循环）。
    Skip,
    /// 提取失败额度用尽或重启失败，终止本 URL 的滚动（需 `break`）。
    Stop,
}

/// 单任务内 1688 找货源结果分类计数（共享知识：前缀统一 `[1688]`）。
/// 差异日志 + 指标计数，消除「全部抹平为 None」盲区（P0-2）。
#[derive(Default)]
struct SourceFindStats {
    no_main: u64,
    not_logged_in: u64,
    no_result: u64,
    detail_fail: u64,
    found: u64,
    page_err: u64,
}

impl SourceFindStats {
    /// 按变体 +1。
    fn record(&mut self, r: &SourceFindResult) {
        match r {
            SourceFindResult::NoMainImage => self.no_main += 1,
            SourceFindResult::Ali1688NotLoggedIn => self.not_logged_in += 1,
            SourceFindResult::ImageSearchNoResult => self.no_result += 1,
            SourceFindResult::DetailExtractFailed { .. } => self.detail_fail += 1,
            SourceFindResult::Found(_) => self.found += 1,
            SourceFindResult::PageError(_) => self.page_err += 1,
        }
    }

    /// 任务结束打印一行汇总。
    fn summary(&self, channel: &str) -> String {
        format!(
            "[{}] 货源统计: 命中{} 无主图{} 未登录{} 图搜无同款{} 抽取失败{} 页面异常{}",
            channel,
            self.found,
            self.no_main,
            self.not_logged_in,
            self.no_result,
            self.detail_fail,
            self.page_err
        )
    }
}

pub mod orchestrator_core;
pub mod orchestrator_run;
pub mod worker_collect;
pub mod worker_finalize;
pub mod worker_navigate;
pub mod worker_setup;
pub mod worker_sessions;
pub mod worker_source;

#[cfg(test)]
#[path = "tests_collection_orchestrator.rs"]
mod tests_collection_orchestrator;
