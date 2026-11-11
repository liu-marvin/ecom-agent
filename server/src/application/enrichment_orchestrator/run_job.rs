//! 主运行循环（run_job）与进度/取消辅助：API 优先 → 同一 API 重试 → DOM 回退；失败按策略重试。
//!
//! 承载 `run_job` / `set_progress` / `cancelled_now`。均为行为不变的搬移。

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use crate::application::s;
use crate::persistence::repositories::enrichment_repository::EnrichmentRepository;

use super::{EnrichmentOrchestrator, JobDetail, StageFlow};

impl EnrichmentOrchestrator {
    /// 主运行循环：API 优先 → 同一 API 重试 → DOM 回退；失败按策略重试。
    pub async fn run_job(job_id: i64) {
        let cancel = Self::register_cancel(job_id).await;
        let mut retry_count: i64 = 0;

        loop {
            // 1) 标记运行中
            Self::set_progress(job_id, "init", 0.0, retry_count).await;
            log::info!(
                "[Enrichment] ----> run_job for job_id {} with retry_count {}",
                job_id,
                retry_count
            );

            // 读取 job 的 ozon_url / product_id
            let job = match EnrichmentRepository::get_one(job_id).await {
                Some(j) => j,
                None => break,
            };
            let url = s(&job, "ozon_url");
            let product_id = job.get("product_id").and_then(|x| x.as_i64()).unwrap_or(0);
            if url.trim().is_empty() {
                EnrichmentRepository::set_state(
                    job_id,
                    "failed",
                    "init",
                    0.0,
                    retry_count,
                    "ozon_url empty",
                )
                .await;
                break;
            }
            if Self::cancelled_now(job_id, &cancel, "init", 0.0, retry_count).await {
                break;
            }
            log::info!(
                "[Enrichment] ----> run_job for job_id {} with retry_count {} and ozon_url {}",
                job_id,
                retry_count,
                url
            );

            // 读取 Ozon session cookie（仅 composer API 重放需要）。
            // DOM 回退匿名打开商品页即可：Ozon PDP 的 data-state/JSON-LD 是公开数据，
            // 注入过期 cookie 反而会被 Ozon 判为「携带失效登录态的可疑客户端」触发 antibot 验证墙。
            let cookie = config_cookie();

            // 2) API 优先：商品详情（图片 + 描述 + 特性）
            Self::set_progress(job_id, "fetch_detail", 5.0, retry_count).await;
            let mut detail = JobDetail::new();
            Self::fetch_api_detail(job_id, &url, &cookie, &mut detail).await;

            // 2b) 跟卖报价分布（最低/P25/P50/均值 × 跨境/本地 的数据源）。
            // API 直通路径不开浏览器，这一步是该路径唯一的报价来源；失败时由 6d 的
            // 详情页弹层探针兜底（页面内 fetch，带浏览器登录态）。
            let offers_count =
                Self::fetch_api_seller_offers(job_id, product_id, &url, &cookie).await;

            if Self::cancelled_now(job_id, &cancel, "init", 0.0, retry_count).await {
                break;
            }

            // 3) API 优先：评论
            Self::set_progress(job_id, "fetch_reviews", 30.0, retry_count).await;
            let (mut reviews_data, mut reviews_source) =
                Self::fetch_api_reviews(job_id, &url, &cookie).await;

            if Self::cancelled_now(job_id, &cancel, "fetch_reviews", 50.0, retry_count).await {
                break;
            }

            // 4) 若 API 已拿到全部数据（图片 + 描述 + 特性）且评论也齐全，直接落库完成，无需启动浏览器
            // 注：composer API 当前未返回商品主视频，detail.videos 为空；DOM 回退可采集 <video-player>。
            if detail.is_complete_via_api() && reviews_source == "api" {
                Self::complete_api_only(
                    job_id,
                    product_id,
                    &detail,
                    &reviews_data,
                    retry_count,
                )
                .await;
                break;
            }

            // 5) 至少有一部分需要 DOM 回退：启动浏览器采集器。
            // DOM 回退匿名打开（不注入 session_cookie），读公开 data-state。
            let mut collector =
                match Self::open_collector(job_id, &url, &cancel, &mut retry_count).await {
                    StageFlow::Done(c) => c,
                    StageFlow::Retry => continue,
                    StageFlow::Stop => break,
                };

            if Self::cancelled_now(job_id, &cancel, "init", 0.0, retry_count).await {
                let _ = collector.close().await;
                break;
            }
            log::info!(
                "[Enrichment] job_id {} opened collector for DOM fallback (detail={}, reviews={})",
                job_id,
                detail.source,
                reviews_source
            );

            // 6) DOM 回退：商品详情
            if !detail.is_complete_via_api() {
                match Self::fetch_dom_detail(
                    &mut *collector,
                    job_id,
                    &mut detail,
                    &cancel,
                    &mut retry_count,
                )
                .await
                {
                    StageFlow::Done(()) => {}
                    StageFlow::Retry => {
                        let _ = collector.close().await;
                        continue;
                    }
                    StageFlow::Stop => {
                        let _ = collector.close().await;
                        break;
                    }
                }
            }
            // 6b) PDP 结构化补全：品牌 / 图集 / 完整特性 / 描述 / 条码 / 重量尺寸 / 变体。
            // 复用同一个已打开的页面，读 Ozon widget 状态；失败只告警，不阻断主流程。
            Self::fetch_pdp_struct(&mut *collector, job_id, &mut detail).await;

            // 6c) PDP 商业字段：跟卖 / 价格体系 / 卖家。同样复用当前详情页，零额外导航。
            // 列表页卡片没有跟卖信息，首采只能写 0；这一步才让采集箱的
            // 「跟卖人数 / 跟卖最低价」变成真实值（见 fetch_pdp_commercial 注释）。
            Self::fetch_pdp_commercial(&mut *collector, job_id, product_id).await;

            // 6d) 跟卖报价分布兜底：服务端 composer 被 antibot 拦下时，
            // 在已打开的详情页内 fetch 弹层（列表页毛子 ERP 拿不到就走这里）。
            if offers_count == 0 {
                Self::fetch_dom_seller_offers(&mut *collector, job_id, product_id).await;
            }

            let mapped_characteristics = Self::map_characteristics(&detail.characteristics);
            EnrichmentRepository::save_detail(
                job_id,
                &detail.images,
                &detail.videos,
                &detail.description,
                &mapped_characteristics,
            )
            .await;
            EnrichmentRepository::save_product_characteristics(product_id, &mapped_characteristics)
                .await;
            EnrichmentRepository::save_product_description(product_id, &detail.description).await;
            // 结构化字段（品牌/条码/尺寸/重量/图集/变体/标签）回写 collected_products，
            // 编辑器「品牌 / 包装尺寸 / 条码 / 采集图片」等面板直接读这些列。
            if let Some(p) = detail.pdp.as_ref() {
                super::pdp_struct::persist_product_pdp(product_id, p).await;
            }
            log::info!(
                "[Enrichment] job_id {} detail saved (source={}, images={}, videos={}, mapped_chars={})",
                job_id,
                detail.source,
                detail.images.len(),
                detail.videos.len(),
                mapped_characteristics.as_object().map(|m| m.len()).unwrap_or(0)
            );

            if Self::cancelled_now(job_id, &cancel, "fetch_detail", 50.0, retry_count).await {
                let _ = collector.close().await;
                break;
            }

            // 7) DOM 回退：评论（首选在商品页内 fetch 评论页 widget，全程不跳页）
            if reviews_source != "api" {
                match Self::fetch_dom_reviews(
                    &mut *collector,
                    job_id,
                    &url,
                    &cancel,
                    &mut retry_count,
                )
                .await
                {
                    StageFlow::Done((data, source)) => {
                        reviews_data = data;
                        reviews_source = source;
                    }
                    StageFlow::Retry => {
                        let _ = collector.close().await;
                        continue;
                    }
                    StageFlow::Stop => {
                        let _ = collector.close().await;
                        break;
                    }
                }
            }
            let _ = EnrichmentRepository::save_reviews(job_id, product_id, &reviews_data).await;
            log::info!(
                "[Enrichment] job_id {} reviews saved (source={}, count={})",
                job_id,
                reviews_source,
                reviews_data.len()
            );

            if Self::cancelled_now(job_id, &cancel, "fetch_reviews", 90.0, retry_count).await {
                let _ = collector.close().await;
                break;
            }

            // 8) 完成
            Self::finish_job(job_id, &detail, &reviews_source, retry_count).await;
            let _ = collector.close().await;
            break;
        }

        Self::clear_cancel(job_id).await;
    }

    /// 标记运行中进度（前端轮询用）。
    pub(crate) async fn set_progress(job_id: i64, stage: &str, progress: f64, retry_count: i64) {
        EnrichmentRepository::set_state(job_id, "running", stage, progress, retry_count, "").await;
    }

    /// 取消检查：已取消则落 `stopped` 终态并返回 true，调用方负责 `break`。
    pub(crate) async fn cancelled_now(
        job_id: i64,
        cancel: &Arc<AtomicBool>,
        stage: &str,
        progress: f64,
        retry_count: i64,
    ) -> bool {
        if !cancel.load(Ordering::Relaxed) {
            return false;
        }
        EnrichmentRepository::set_state(
            job_id,
            "stopped",
            stage,
            progress,
            retry_count,
            "cancelled",
        )
        .await;
        true
    }
}

/// 读取 Ozon session cookie（API 和 DOM 都需要）。
fn config_cookie() -> String {
    crate::config::load()
        .get("ozon")
        .and_then(|o| o.get("session_cookie"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string()
}
