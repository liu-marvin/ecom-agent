//! `impl CollectionWorker`：构造与配置解析、进度换算、会话初始化、主循环入口。
//!
//! 跨模块调用的方法（`new`/`progress`/`push_progress`/`run`）提升为 `pub(crate)`。

use std::sync::atomic::Ordering;

use crate::adapter_port::factory as adapter_factory;
use crate::application::sourcing_service::relevance_ai::AiRuntime;
use crate::application::sourcing_service::SourcingService;
use crate::application::{f, json_or_string, now_str, s};
use crate::collector_port::factory;
use crate::config;
use crate::rule_engine;
use serde_json::Value;

use super::{CollectionCheckpoint, CollectionOrchestrator, CollectionWorker, SourceFindStats};

/// 连续 N 页无任何新增唯一 SKU 即判定 Ozon 分页到头，结束无限翻页。
const MAX_EMPTY_PAGES_STREAK: usize = 3;

/// 提取种子 URL 的列表接口初始路径（去掉 `page` 参数，分页由 `nextPage` 游标驱动）。
pub(crate) fn seed_api_path(url: &str) -> String {
    let Ok(parsed) = url::Url::parse(url.trim()) else {
        return url.to_string();
    };
    let mut ser = url::form_urlencoded::Serializer::new(String::new());
    for (k, v) in parsed.query_pairs() {
        if k != "page" {
            ser.append_pair(&k, &v);
        }
    }
    let query = ser.finish();
    if query.is_empty() {
        parsed.path().to_string()
    } else {
        format!("{}?{}", parsed.path(), query)
    }
}

/// 拼多多通道是否启用：EgoLite 模式复用浏览器登录态自动启用（与 1688 一致），
/// Electron 模式以显式配置开关为准。提取为纯函数便于单测覆盖四种组合。
pub(crate) fn resolve_pdd_enabled(is_egolite: bool, pdd_config_enabled: bool) -> bool {
    is_egolite || pdd_config_enabled
}

/// 按任务级货源偏好收敛通道可用性（`1688` / `pdd` / `both`）。
pub(crate) fn resolve_source_channels(
    preference: &str,
    has_1688: bool,
    pdd_enabled: bool,
) -> (bool, bool) {
    match preference {
        "1688" => (has_1688, false),
        "pdd" => (false, pdd_enabled),
        _ => (has_1688, pdd_enabled),
    }
}

impl CollectionWorker {
    /// 解析运行期配置（自定义规则、汇率、各货源通道开关），不做任何进程/网络副作用。
    pub(crate) async fn new(plan: super::RunPlan) -> Self {
        let super::RunPlan {
            id,
            task,
            enable_ai,
            urls,
            target_count,
            source_1688_config,
            provider,
            method,
            domestic,
            agent,
            other,
            min_pm,
            ozon_session_cookie,
            plugin_path,
            cancel_flag,
            checkpoint,
            resumed_inserted,
            ..
        } = plan;

        let total_urls = urls.len() as f64;
        let total_expected = (target_count as i64)
            .saturating_mul(urls.len() as i64)
            .max(1);

        let mut logs: Vec<String> = Vec::new();

        let rules_value: Value = json_or_string(&task, "custom_rules");
        let parsed_rules = rule_engine::CustomRules::from_value(&rules_value);
        let selection_type = s(&task, "selection_type");

        let rate = adapter_factory::build_exchange().ensure_rate().await;
        logs.push(format!(
            "[{}] 当前卢布-人民币汇率：1₽ ≈ ¥{:.4} (源：{})",
            now_str(),
            rate,
            adapter_factory::build_exchange().rate_info()["source"]
                .as_str()
                .unwrap_or("-")
        ));
        if !SourcingService::rate_valid(rate) {
            log::warn!(
                "[汇率] 汇率无效（<=0，实际 {}），后续利润判定将按 0 处理，可能误判全部合格",
                rate
            );
            logs.push(format!(
                "[{}] [汇率] 汇率无效：{}，后续利润将按 0 处理（避免误判全部合格）",
                now_str(),
                rate
            ));
        }

        // 1688 货源配置（单商品即时链路用）。
        // 任务级 cookie 优先（设计 §3.6），任务级缺失时回退全局 config.ozon.a1688_cookie，
        // 避免「全局已配但任务级未配」导致整条即时链路静默全丢弃（与 collect_1688 行为一致）。
        let task_a1688_cookie = source_1688_config
            .get("cookie")
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .to_string();
        let global_a1688_cookie = config::load()
            .get("ozon")
            .and_then(|v| v.get("a1688_cookie"))
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let a1688_cookie = if !task_a1688_cookie.is_empty() {
            task_a1688_cookie
        } else {
            global_a1688_cookie
        };
        // EgoLite 模式复用用户浏览器已登录态（含 1688），无需配置 cookie 即可启用货源通道；
        // Electron 模式仍以 cookie 是否配置为准（程序注入登录态是前置门槛）。
        let is_egolite = config::browser_driver_config().kind
            == crate::browser_driver::BrowserDriverKind::EgoLite;
        let has_1688_base = is_egolite || !a1688_cookie.is_empty();
        if is_egolite && a1688_cookie.is_empty() {
            log::info!("[1688][EgoLite] 复用浏览器登录态，无需配置 cookie，启用 1688 货源通道");
        }
        let source_preference = source_1688_config
            .get("preference")
            .and_then(|v| v.as_str())
            .unwrap_or("both");
        // 1688 图片搜同款结果页 URL 由 source_collector 内部统一构造，
        // 系统仅使用包含 imageAddress 的标准格式，不再接受外部 image_search_url 配置。
        if source_1688_config.get("image_search_url").is_some() {
            log::warn!(
                "[1688] 任务级 image_search_url 配置已废弃，系统将忽略该字段并使用标准结果页 URL"
            );
        }

        // 广告费率：读 tasks.ad_fee_rate（设计 §7.8，不硬编码 0）
        let adr = f(&task, "ad_fee_rate");

        // 可选页面状态浮层（默认关；config.ui.show_page_overlay 控制，T6/P1-2）
        let show_overlay = config::load()
            .get("ui")
            .and_then(|v| v.get("show_page_overlay"))
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        // 1688 图搜相似度采集条数（Top X）：从系统设置读取，默认 1
        let source_top_x = config::source_top_x();
        log::info!("[1688] 系统配置：按相似度采集前 {} 条货源", source_top_x);

        // 拼多多货源通道（独立 session，与 1688 并行互不影响）。
        // 与 1688 一致：EgoLite 模式复用用户浏览器登录态，自动启用，无需手动开配置开关；
        // Electron 模式仍以显式开关 pdd_enabled 为准（程序注入登录态是前置门槛）。
        let pdd_config_enabled = config::source_pdd_enabled();
        let pdd_base_enabled = resolve_pdd_enabled(is_egolite, pdd_config_enabled);
        let (has_1688, pdd_enabled) =
            resolve_source_channels(source_preference, has_1688_base, pdd_base_enabled);
        if !has_1688 && !pdd_enabled {
            logs.push(format!(
                "[{}] [货源偏好] 所选通道 {} 当前不可用（请检查 1688 登录态或拼多多配置）",
                now_str(),
                source_preference
            ));
        }
        let pdd_cookie = config::source_pdd_cookie();
        let pdd_top_x = config::source_pdd_top_x();
        if is_egolite && !pdd_config_enabled && source_preference != "1688" {
            log::info!(
                "[拼多多][EgoLite] 复用浏览器登录态，自动启用拼多多货源通道（无需配置开关/cookie）"
            );
        }
        if pdd_enabled {
            log::info!(
                "[拼多多] 系统配置：启用拼多多货源采集，按相似度采集前 {} 条",
                pdd_top_x
            );
        }

        // AI 运行期依赖只在启用时装配；装配失败降级为 None，采集照常进行。
        let ai_runtime = if enable_ai {
            AiRuntime::load().await.map(std::sync::Arc::new)
        } else {
            None
        };
        if enable_ai && ai_runtime.is_none() {
            logs.push(format!(
                "[{}] [相关性] AI 能力未就绪，本次仅执行基础硬规则",
                now_str()
            ));
        } else if enable_ai && !crate::ai::is_llm_enabled_live().await {
            logs.push(format!(
                "[{}] [相关性] LLM 请求总开关当前已关闭，本次采集将跳过相关性 AI 校验与 AI 选价（在系统设置开启后实时生效）",
                now_str()
            ));
        }

        // Bugfix 3：AI采集模式下必须抓逐卖家跟卖报价，供跨境 P25 降级链与竞争分析消费。
        let price_basis = task
            .get("price_basis")
            .and_then(|v| v.as_str())
            .unwrap_or("collection_price");
        let need_follow_offers = enable_ai || price_basis != "collection_price";
        let selection_policy = crate::adapters::ozon_russia::resolve_task_policy(&task);
        let gate_engine = selection_core::GateEngine::with_builtins();
        if enable_ai {
            logs.push(format!(
                "[{}] [选品引擎] 已启用 AI采集 双阶段策略门禁：{} ({})",
                now_str(),
                selection_policy.name,
                selection_policy.policy_id
            ));
        }

        // 续采恢复：从已保存的漏斗快照恢复 seen / zero_sales 基数，避免续采后统计被重置。
        let resumed_funnel = if checkpoint.is_some() {
            crate::application::rejection_service::parse_funnel_snapshot(
                task.get("funnel_stats_json").unwrap_or(&Value::Null),
            )
        } else {
            selection_store::FunnelSnapshot::default()
        };

        Self {
            id,
            task,
            urls,
            target_count,
            total_expected,
            total_urls,
            provider,
            method,
            domestic,
            agent,
            other,
            min_pm,
            adr,
            rate,
            ozon_session_cookie,
            plugin_path,
            a1688_cookie,
            has_1688,
            pdd_enabled,
            pdd_cookie,
            pdd_top_x,
            source_top_x,
            enable_ai,
            ai_runtime,
            selection_policy,
            gate_engine,
            show_overlay,
            parsed_rules,
            selection_type,
            need_follow_offers,
            cancel_flag,
            all_seen_skus: checkpoint
                .as_ref()
                .map(|c| c.seen_skus.iter().copied().collect())
                .unwrap_or_default(),
            checkpoint,
            inserted: resumed_inserted,
            saw_candidates: false,
            seen_count: resumed_funnel.seen.max(0) as usize,
            missing_sales_candidates: 0,
            discarded_zero_sales: resumed_funnel.zero_sales.max(0) as usize,
            zero_sales_logged_to_task: 0,
            pre_gate_rejected: 0,
            pre_gate_by_code: std::collections::HashMap::new(),
            entered_sourcing: 0,
            post_gate_rejected: 0,
            post_gate_by_code: std::collections::HashMap::new(),
            product_page_urls: 0,
            api_page_error: None,
            logs,
            stats: SourceFindStats::default(),
            pdd_stats: SourceFindStats::default(),
            col_slot: None,
            driver_arc: None,
            source_collector: None,
            pdd_collector: None,
            last_channel_retry: None,
            hard_stop: false,
            active_url_index: None,
            overlay: factory::build_overlay_notifier(),
        }
    }

    /// 按已入库商品数换算进度百分比。
    pub(crate) fn progress(&self) -> f64 {
        if self.total_expected <= 0 {
            return 0.0;
        }
        ((self.inserted as f64) / (self.total_expected as f64) * 100.0).min(100.0)
    }

    /// 把当前进度与日志刷到 tasks 表。
    pub(crate) async fn push_progress(&self) {
        let _ = CollectionOrchestrator::update_task_progress(
            self.id,
            self.progress(),
            self.inserted,
            self.total_expected,
            &self.logs,
        )
        .await;
    }

    /// 执行单个分页并保存检查点；返回 `false` 表示任务应整体结束。
    async fn run_page(
        &mut self,
        ordinal: usize,
        url: &str,
        empty_pages_streak: &mut usize,
    ) -> bool {
        if !self.prepare_url(ordinal, url).await || !self.navigate_to(ordinal, url).await {
            return true;
        }
        let seen_before = self.all_seen_skus.len();
        self.scroll_collect(ordinal).await;
        let new_unique = self.all_seen_skus.len().saturating_sub(seen_before);
        let mut seen_skus: Vec<i64> = self.all_seen_skus.iter().copied().collect();
        seen_skus.sort_unstable();
        CollectionOrchestrator::save_checkpoint(
            self.id,
            &CollectionCheckpoint {
                url_index: ordinal + 1,
                seen_skus,
            },
            &mut self.logs,
        )
        .await;
        if self.inserted >= self.target_count as i64 {
            self.logs.push(format!(
                "[{}] 已达到目标入库数 {}，结束采集",
                now_str(),
                self.target_count
            ));
            return false;
        }
        *empty_pages_streak = if new_unique == 0 {
            *empty_pages_streak + 1
        } else {
            0
        };
        if *empty_pages_streak >= MAX_EMPTY_PAGES_STREAK {
            self.logs.push(format!(
                "[{}] 连续 {} 页无新增唯一 SKU，判定当前 URL 分页到头",
                now_str(),
                MAX_EMPTY_PAGES_STREAK
            ));
        }
        true
    }

    /// 游标模式：处理单个种子 URL（同源上下文一次，游标循环由 `api_collect` 负责）。
    /// 返回 `false` 表示任务已达到目标入库数，主循环应立即结束。
    async fn run_api_seed(&mut self, ordinal: usize, url: &str) -> bool {
        if !self.prepare_url(ordinal, url).await || !self.navigate_to(ordinal, url).await {
            return true;
        }
        let path = seed_api_path(url);
        self.api_collect(ordinal, &path).await;
        if self.inserted >= self.target_count as i64 {
            self.logs.push(format!(
                "[{}] 已达到目标入库数 {}，结束采集",
                now_str(),
                self.target_count
            ));
            return false;
        }
        true
    }

    /// 后台主流程：开一次会话 → 游标采集（或 wheel 兜底）→ 关闭资源 → 写回最终状态。
    pub(crate) async fn run(mut self) {
        let api_mode = config::source_use_api_cursor();
        if api_mode {
            self.logs.push(format!(
                "[{}] 采集模式：游标接口 + PDP 全量面板补全（兜底可设 source.use_api_cursor=false）",
                now_str()
            ));
        }
        let mut queue = self.urls.clone();
        let mut ordinal = self.checkpoint.as_ref().map(|c| c.url_index).unwrap_or(0);
        let mut empty_pages_streak = 0usize;
        let mut seed_idx = 0usize;
        self.open_sessions().await;
        loop {
            if self.cancel_flag.load(Ordering::Relaxed) || self.hard_stop {
                self.logs
                    .push(format!("[{}] 用户请求停止任务，结束当前采集", now_str()));
                break;
            }
            let Some(url) = queue.get(seed_idx).cloned() else {
                break;
            };
            if api_mode {
                if !self.run_api_seed(ordinal, &url).await {
                    break;
                }
                seed_idx += 1;
                ordinal = 0;
                continue;
            }
            if !self.run_page(ordinal, &url, &mut empty_pages_streak).await {
                break;
            }
            if empty_pages_streak >= MAX_EMPTY_PAGES_STREAK {
                seed_idx += 1;
                ordinal = 0;
                empty_pages_streak = 0;
                continue;
            }
            if self.cancel_flag.load(Ordering::Relaxed) || self.hard_stop {
                break;
            }
            let Some(next_url) = super::orchestrator_run::next_page_url(&url) else {
                break;
            };
            queue[seed_idx] = next_url;
            ordinal += 1;
        }
        self.close_sessions().await;
        self.finalize().await;
    }
}
