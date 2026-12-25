//! job 收尾与 API 采集包装：落库完成态、API 拉详情/评论并写入中间态。
//!
//! 承载 `complete_api_only` / `finish_job` / `fetch_api_detail` / `fetch_api_reviews` /
//! 商业字段落库与跟卖到位后的核价重算。

use crate::application::pricing_service::PricingService;
use crate::persistence::repositories::enrichment_repository::{
    EnrichmentRepository, EnrichmentReviewInput,
};

use super::{EnrichmentOrchestrator, JobDetail};

impl EnrichmentOrchestrator {
    /// 阶段 ④：API 已拿到完整详情与评论，直接落库并置完成态（不启动浏览器）。
    pub(crate) async fn complete_api_only(
        job_id: i64,
        product_id: i64,
        detail: &JobDetail,
        reviews: &[EnrichmentReviewInput],
        retry_count: i64,
    ) {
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
        let _ = EnrichmentRepository::save_reviews(job_id, product_id, reviews).await;
        // 商业字段（跟卖/价格体系）：本路径不开浏览器，只能靠 composer 响应的
        // widgetStates —— 不在这里落库，跟卖人数/最低价就永远停在首采的 0。
        if let Some(c) = detail.commercial.as_ref() {
            let currency = if c.price_currency.trim().is_empty() {
                "RUB".to_string()
            } else {
                c.price_currency.trim().to_uppercase()
            };
            let conv = |v: Option<f64>| -> Option<f64> {
                v.map(|x| crate::electron_collector::price_to_rub(x, &currency))
            };
            Self::save_commercial_and_recompute(
                job_id,
                product_id,
                c.follow_count,
                conv(c.follow_min_price),
                conv(c.black_price),
                conv(c.green_price),
                None,
                &currency,
                "",
                "",
                0,
            )
            .await;
        }
        EnrichmentRepository::set_state(job_id, "completed", "done", 100.0, retry_count, "").await;
        log::info!(
            "[Enrichment] job_id {} completed via API only (detail+reviews)",
            job_id
        );
    }

    /// 商业字段落库 + 跟卖到位后重算定价（API 直通与 DOM 回退两条路径共用）。
    ///
    /// 为什么重算：核价天花板 = 采集价与跟卖最低价的平均（`profit::market_ceiling_rub`）。
    /// 首采在列表页拿不到跟卖，天花板退化为采集价单极，`my_price` 系统性偏高；
    /// 跟卖到位后必须按新天花板重算，否则「按平均价核价」的口径永远缺一半输入。
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn save_commercial_and_recompute(
        job_id: i64,
        product_id: i64,
        follow_count: i64,
        follow_min_price: Option<f64>,
        black_price: Option<f64>,
        green_price: Option<f64>,
        wallet_price: Option<f64>,
        price_currency: &str,
        seller_name: &str,
        seller_link: &str,
        seller_id: i64,
    ) {
        EnrichmentRepository::save_product_commercial(
            product_id,
            follow_count,
            follow_min_price,
            black_price,
            green_price,
            wallet_price,
            price_currency,
            seller_name,
            seller_link,
            seller_id,
        )
        .await;
        if follow_min_price.map(|v| v > 0.0).unwrap_or(false) {
            Self::recompute_pricing_with_selected_source(job_id, product_id).await;
        }
    }

    /// 用当前选中货源重算主表定价（my_price/利润率/竞品利润）。
    /// 实现下沉在 `PricingService::recompute_with_selected_source`（深度采集复用同一入口）。
    async fn recompute_pricing_with_selected_source(job_id: i64, product_id: i64) {
        match PricingService::recompute_with_selected_source(product_id).await {
            Ok(()) => log::info!(
                "[Enrichment] job_id {} 跟卖到位后已按平均天花板重算定价, product_id={}",
                job_id,
                product_id
            ),
            Err(e) => log::warn!(
                "[Enrichment] job_id {} 跟卖后重算定价失败（已忽略）: {}",
                job_id,
                e
            ),
        }
    }

    /// 阶段 ⑧：落完成态并记日志。
    /// 采集来源只写日志，`last_error` 保持为空（完成态不携带错误文本）。
    pub(crate) async fn finish_job(
        job_id: i64,
        detail: &JobDetail,
        reviews_source: &str,
        retry_count: i64,
    ) {
        EnrichmentRepository::set_state(job_id, "completed", "done", 100.0, retry_count, "").await;
        log::info!(
            "[Enrichment] job_id {} completed (detail_source={}, reviews_source={})",
            job_id,
            detail.source,
            reviews_source
        );
    }

    /// 阶段 ②：API 拉商品详情写入 `detail`。失败仅记日志，由 DOM 回退兜底。
    pub(crate) async fn fetch_api_detail(
        job_id: i64,
        url: &str,
        cookie: &str,
        detail: &mut JobDetail,
    ) {
        match Self::try_api_detail(url, cookie).await {
            Some((images, description, api_characteristics, commercial)) => {
                if !commercial.is_empty() {
                    detail.commercial = Some(commercial);
                }
                let (has_desc, has_chars) =
                    detail.apply_api(images, description, api_characteristics);
                if detail.is_complete_via_api() {
                    log::info!(
                        "[Enrichment] job_id {} detail acquired via API ({} images, desc_len={}, chars={})",
                        job_id,
                        detail.images.len(),
                        detail.description.len(),
                        detail.character_count()
                    );
                } else {
                    log::warn!(
                        "[Enrichment] job_id {} API returned {} images but desc={}, chars={}, will fallback to DOM for missing fields",
                        job_id,
                        detail.images.len(),
                        has_desc,
                        has_chars
                    );
                }
                EnrichmentRepository::append_log(
                    job_id,
                    format!(
                        "[detail] source={}, images={}, has_desc={}, chars={}",
                        detail.source,
                        detail.images.len(),
                        has_desc,
                        detail.character_count()
                    ),
                )
                .await;
            }
            None => {
                log::warn!(
                    "[Enrichment] job_id {} detail API failed after retries, will fallback to DOM",
                    job_id
                );
                EnrichmentRepository::append_log(
                    job_id,
                    "[detail] source=api_failed, fallback=dom".to_string(),
                )
                .await;
            }
        }
    }

    /// 阶段 ③：API 拉评论。返回 `(reviews, source)`，失败时 source 为 `dom` 表示待回退。
    pub(crate) async fn fetch_api_reviews(
        job_id: i64,
        url: &str,
        cookie: &str,
    ) -> (Vec<EnrichmentReviewInput>, String) {
        match Self::try_api_reviews(url, cookie).await {
            Some(reviews) => {
                log::info!(
                    "[Enrichment] job_id {} reviews acquired via API ({} reviews)",
                    job_id,
                    reviews.len()
                );
                EnrichmentRepository::append_log(
                    job_id,
                    format!("[reviews] source=api, count={}", reviews.len()),
                )
                .await;
                (reviews, "api".to_string())
            }
            None => {
                log::warn!(
                    "[Enrichment] job_id {} reviews API failed after retries, will fallback to DOM",
                    job_id
                );
                EnrichmentRepository::append_log(
                    job_id,
                    "[reviews] source=api_failed, fallback=dom".to_string(),
                )
                .await;
                (Vec::new(), "dom".to_string())
            }
        }
    }
}
