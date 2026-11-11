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

        let total_urls = urls.len().min(20) as f64;
        let total_expected = (target_count as i64)
            .saturating_mul(urls.len().min(20) as i64)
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
        let has_1688 = !a1688_cookie.is_empty();
        // 1688 图片搜同款结果页 URL 由 source_collector 内部统一构造，
        // 系统仅使用包含 imageAddress 的标准格式，不再接受外部 image_search_url 配置。
        if source_1688_config.get("image_search_url").is_some() {
            log::warn!("[1688] 任务级 image_search_url 配置已废弃，系统将忽略该字段并使用标准结果页 URL");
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

        // 拼多多货源通道（可选开关，独立 session，与 1688 并行互不影响）。
        let pdd_enabled = config::source_pdd_enabled();
        let pdd_cookie = config::source_pdd_cookie();
        let pdd_top_x = config::source_pdd_top_x();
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
        }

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
            show_overlay,
            parsed_rules,
            selection_type,
            cancel_flag,
            checkpoint,
            inserted: resumed_inserted,
            saw_candidates: false,
            missing_sales_candidates: 0,
            discarded_zero_sales: 0,
            product_page_urls: 0,
            logs,
            stats: SourceFindStats::default(),
            pdd_stats: SourceFindStats::default(),
            col_slot: None,
            driver_arc: None,
            source_collector: None,
            pdd_collector: None,
            last_channel_retry: None,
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

    /// 后台主流程：开一次会话 → 逐 URL 采集 → 关闭资源 → 写回最终状态。
    pub(crate) async fn run(mut self) {
        let urls = self.urls.clone();
        self.open_sessions().await;
        for (idx, url) in urls.iter().take(20).enumerate() {
            if self.cancel_flag.load(Ordering::Relaxed) {
                self.logs
                    .push(format!("[{}] 用户请求停止任务，结束当前采集", now_str()));
                break;
            }
            if !self.prepare_url(idx, url).await {
                continue;
            }
            if !self.navigate_to(idx, url).await {
                continue;
            }
            self.scroll_collect(idx).await;
            CollectionOrchestrator::save_checkpoint(
                self.id,
                &CollectionCheckpoint {
                    url_index: idx + 1,
                    seen_skus: Vec::new(),
                },
                &mut self.logs,
            )
            .await;
        }
        self.close_sessions().await;
        self.finalize().await;
    }
}
