//! 素材增强编排服务（Enrichment Orchestrator）。
//!
//! 利润核价通过后由 `pricing_service::update` 触发 `ensure_job(product_id)`：
//! 自动打开 Ozon 商品页，依次抓取「商品图/描述」与「评论（含视频）」，
//! 自包含写入 `enrichment_jobs` / `enrichment_reviews`，不回写 `collected_products`。
//!
//! 失败可重试（timeout/network/intercept/empty），退避 5/15/45s，最多 MAX_RETRIES 次；
//! structure（DOM 选择器全不匹配）不可重试，直接 failed。
//!
//! 取消：前端「停止」置位 `ENRICH_CANCEL_FLAGS` 对应 `AtomicBool`，各阶段轮询检查。
//!
//! 设计对齐 `category_mapping_service.rs`：复用 `AiPort::optimize_text` 作为 LLM 调用入口。
//!
//! 本文件仅承载服务入口、取消信号表与类型定义；具体职责按「composer HTTP / composer 解析 /
//! 特性映射 / DOM 回退 / job 收尾 / 主循环」拆分为同级子模块（见各 `pub mod`）。
//! 所有拆分均为行为不变的搬移。

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock};
use tokio::sync::{Mutex, Semaphore};

use serde_json::{json, Value};

use crate::persistence::repositories::enrichment_repository::EnrichmentRepository;

// ── 子模块 ──
pub mod characteristic_map;
pub mod composer_api;
pub mod composer_attempt;
pub mod composer_parse;
pub mod dom_collector;
pub mod dom_parse;
pub mod job_helpers;
pub mod parse;
pub mod pdp_backfill;
pub mod pdp_struct;
pub mod reviews_dump;
pub mod run_job;
pub mod seller_offers;

#[cfg(test)]
mod tests_pdp_struct;

// ── 跨子模块复用的类型/符号：`pub(crate) use` 重导出，供子模块 `use super::*` 取用 ──
pub(crate) use parse::JobDetail;

/// 运行中素材增强任务的取消标志表（与 `TASK_CANCEL_FLAGS` 同构）。
static ENRICH_CANCEL_FLAGS: LazyLock<Mutex<HashMap<i64, Arc<AtomicBool>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// 退避常量（重试间隔，单位秒）。
const MAX_RETRIES: i64 = 3;
const RETRY_BACKOFF_SECS: [u64; 3] = [5, 15, 45];

/// 素材增强并发上限。EgoLite 下每个增强 job 会打开一个 Ozon 详情页 tab，
/// 而 SDK 每个 space 的 page budget = 8；采集任务本身占用 ozon/1688/pdd 三个 tab，
/// 故增强并发限制为 3（3+3=6，留余量），避免 tab 超限导致页面崩溃（error code 5）。
const ENRICH_CONCURRENCY: usize = 3;
static ENRICH_SEMAPHORE: LazyLock<Semaphore> = LazyLock::new(|| Semaphore::new(ENRICH_CONCURRENCY));

/// API 采集优先级常量：
/// 1) 优先请求 Ozon composer-api 商品详情端点；
/// 2) 同一端点失败时立即重试一次（按用户要求「同一 API 重试两次」）；
/// 3) 两次均失败才回退到 DOM 浏览器采集。
const COMPOSER_API_TIMEOUT_SECS: u64 = 15;
const MAX_API_ATTEMPTS: usize = 2;

/// 阶段执行结果：调用方据此决定 close collector 后的循环动作。
pub(crate) enum StageFlow<T> {
    /// 成功，携带该阶段的产出。
    Done(T),
    /// 已调度重试：close 后 `continue`。
    Retry,
    /// 已置终态：close 后 `break`。
    Stop,
}

pub struct EnrichmentOrchestrator;

impl EnrichmentOrchestrator {
    /// 受并发限制地启动一个增强 job。acquire 的 permit 随任务持有到 run_job 结束，
    /// 保证同一时刻最多 ENRICH_CONCURRENCY 个增强任务打开 Ozon 详情页 tab，
    /// 不触碰 SDK 的 page budget=8（超限会导致页面崩溃 error code 5）。
    pub(crate) fn spawn_job(job_id: i64) {
        tokio::spawn(async move {
            let _permit = match ENRICH_SEMAPHORE.acquire().await {
                Ok(p) => p,
                Err(e) => {
                    log::warn!("[Enrichment] job {} 获取并发许可失败: {}", job_id, e);
                    return;
                }
            };
            EnrichmentOrchestrator::run_job(job_id).await;
        });
    }

    /// 注册取消标志，返回该任务的取消信号句柄。
    async fn register_cancel(id: i64) -> Arc<AtomicBool> {
        let flag = Arc::new(AtomicBool::new(false));
        let mut flags = ENRICH_CANCEL_FLAGS.lock().await;
        flags.insert(id, flag.clone());
        flag
    }

    /// 置位取消标志（由 `stop` 调用），返回是否存在运行中的任务。
    async fn signal_cancel(id: i64) -> bool {
        let flags = ENRICH_CANCEL_FLAGS.lock().await;
        if let Some(f) = flags.get(&id) {
            f.store(true, Ordering::Relaxed);
            true
        } else {
            false
        }
    }

    /// 清理取消标志（任务结束后调用）。
    async fn clear_cancel(id: i64) {
        let mut flags = ENRICH_CANCEL_FLAGS.lock().await;
        flags.remove(&id);
    }

    /// 确保某商品存在进行中的采集任务；否则新建并后台启动。
    ///
    /// - 最新 job 的 status ∈ {pending,running,completed} → 跳过，返回已存在 job；
    /// - 否则（failed/stopped/无）→ 新建 job 并 `tokio::spawn(run_job)`。
    pub async fn ensure_job(product_id: i64) -> Value {
        log::info!(
            "[Enrichment] ----> ensure_job for product_id {}......",
            product_id
        );
        if let Some(job) = EnrichmentRepository::get_latest_by_product(product_id).await {
            let status = job.get("status").and_then(|v| v.as_str()).unwrap_or("");
            if matches!(status, "pending" | "running" | "completed") {
                return json!({
                    "ok": true,
                    "skipped": true,
                    "status": status,
                    "job": job,
                });
            }
        }

        // 解析 ozon_url（来自 collected_products）
        let ozon_url = match Self::resolve_ozon_url(product_id).await {
            Some(u) if !u.trim().is_empty() => u,
            _ => {
                // 取不到 URL：新建一条 failed job 便于前端展示原因
                let id = EnrichmentRepository::insert_job(product_id, "").await;
                EnrichmentRepository::set_state(id, "failed", "init", 0.0, 0, "ozon_url not found")
                    .await;
                return json!({
                    "ok": false,
                    "error": "ozon_url not found",
                    "job_id": id,
                });
            }
        };
        log::info!(
            "[Enrichment] ----> ensure_job for product_id {} with ozon_url {}",
            product_id,
            ozon_url
        );

        let id = EnrichmentRepository::insert_job(product_id, &ozon_url).await;
        Self::spawn_job(id);
        log::info!(
            "[Enrichment] ----> ensure_job for product_id {} with ozon_url {} started",
            product_id,
            ozon_url
        );
        json!({ "ok": true, "job_id": id, "ozon_url": ozon_url })
    }

    /// 重新采集：当 status ∈ {completed,failed,stopped} 时重置并重启。
    /// 已完成任务也可重新采集，便于用户手动刷新 Ozon 详情/评论数据。
    pub async fn retry(id: i64) -> Value {
        let job = match EnrichmentRepository::get_one(id).await {
            Some(j) => j,
            None => return json!({ "ok": false, "error": "job not found" }),
        };
        let status = job.get("status").and_then(|v| v.as_str()).unwrap_or("");
        if matches!(status, "completed" | "failed" | "stopped") {
            EnrichmentRepository::reset_for_retry(id).await;
            Self::spawn_job(id);
            json!({ "ok": true, "job_id": id })
        } else {
            json!({
                "ok": false,
                "error": format!("cannot retry job with status {}", status),
            })
        }
    }

    /// 停止：置位取消标志。返回 ok（无论任务是否处于运行态，便于前端即时反馈）。
    pub async fn stop(id: i64) -> Value {
        Self::signal_cancel(id).await;
        json!({ "ok": true, "job_id": id })
    }

    /// 从 collected_products 解析商品 Ozon 链接。
    async fn resolve_ozon_url(product_id: i64) -> Option<String> {
        let row = crate::persistence::blocking::get_one_vals(
            "SELECT ozon_url FROM collected_products WHERE id=?".to_string(),
            vec![json!(product_id)],
        )
        .await
        .ok()
        .flatten();
        row.and_then(|v| {
            v.get("ozon_url")
                .and_then(|x| x.as_str())
                .map(|st| st.to_string())
        })
    }
}

// ── 测试通道：子模块测试经 `use super::*` 取用的符号 ──
#[cfg(test)]
#[allow(unused_imports)]
pub(crate) use characteristic_map::CHARACTERISTIC_RULES;
#[cfg(test)]
#[allow(unused_imports)]
pub(crate) use dom_parse::{classify_error, parse_reviews};

#[cfg(test)]
#[path = "tests_enrichment_orchestrator.rs"]
mod tests_enrichment_orchestrator;
