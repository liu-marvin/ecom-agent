//! DOM 浏览器回退采集与重试调度：启动采集器、DOM 抓详情/评论、错误归类与退避重试。
//!
//! 承载 `open_collector` / `fetch_dom_detail` / `fetch_dom_reviews` / `retry_or_stop` /
//! `schedule_retry` 及自由函数 `classify_error` / `classify_collector_error` / `parse_reviews`。
//! 均为行为不变的搬移。

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use crate::collector_port::factory;
use crate::collector_port::OzonCollector;
use crate::config;
use crate::enrichment_probes;
use crate::persistence::repositories::enrichment_repository::{
    EnrichmentRepository, EnrichmentReviewInput,
};

use super::dom_parse::{classify_collector_error, classify_error, parse_reviews};
use super::{EnrichmentOrchestrator, JobDetail, StageFlow};
// 注：`MAX_RETRIES` / `RETRY_BACKOFF_SECS` 在 mod.rs 定义，经 `super` 取用。
use super::{MAX_RETRIES, RETRY_BACKOFF_SECS};

/// PDP 富内容的轮询参数：`richAnnotationJson` 晚于页面骨架到达，首轮常常只有图没有富块。
const PDP_STRUCT_RICH_ATTEMPTS: usize = 4;
const PDP_STRUCT_RICH_INTERVAL_MS: u64 = 700;
/// 拿到原生富块（分数 ≥ 该值）即可收工，不再空耗。
const PDP_STRUCT_RICH_READY: usize = 1000;

impl EnrichmentOrchestrator {
    /// 阶段 ⑤：启动浏览器采集器。
    ///
    /// Electron 模式下插件路径缺失视为不可恢复（`Stop`）；EgoLite 不加载毛子插件，
    /// 跳过该解析。建采集器失败按错误归类决定重试或终止。
    pub(crate) async fn open_collector(
        job_id: i64,
        url: &str,
        cancel: &Arc<AtomicBool>,
        retry_count: &mut i64,
    ) -> StageFlow<Box<dyn OzonCollector>> {
        let plugin = if config::browser_driver_config().kind
            == crate::browser_driver::BrowserDriverKind::EgoLite
        {
            String::new()
        } else {
            match config::maozi_plugin_path() {
                Ok(p) => p,
                Err(e) => {
                    EnrichmentRepository::set_state(
                        job_id,
                        "failed",
                        "init",
                        0.0,
                        *retry_count,
                        &format!("plugin path error: {}", e),
                    )
                    .await;
                    return StageFlow::Stop;
                }
            }
        };

        // DOM 回退匿名打开商品页：Ozon PDP 的 data-state/JSON-LD 是公开数据，匿名即可拿到。
        // 刻意不注入 session_cookie —— 注入过期 cookie 会被 Ozon 判为「携带失效登录态」触发 antibot 验证墙。
        match factory::build_product_collector(url, "", "", &plugin, true).await {
            Ok((c, _driver, _overlay)) => StageFlow::Done(c),
            Err(e) => {
                let reason = classify_collector_error(&e);
                EnrichmentRepository::append_log(job_id, format!("[open] {}: {}", reason, e)).await;
                Self::retry_or_stop(job_id, &reason, cancel, retry_count).await
            }
        }
    }

    /// 阶段 ⑥：DOM 回退采集商品详情，结果合并进 `detail`。
    pub(crate) async fn fetch_dom_detail(
        collector: &mut dyn OzonCollector,
        job_id: i64,
        detail: &mut JobDetail,
        cancel: &Arc<AtomicBool>,
        retry_count: &mut i64,
    ) -> StageFlow<()> {
        Self::set_progress(job_id, "fetch_detail", 10.0, *retry_count).await;
        log::info!("[Enrichment] job_id {} fetch_detail via DOM", job_id);
        let probe = match collector
            .run_probe(enrichment_probes::EXTRACT_OZON_DETAIL_JS)
            .await
        {
            Ok(v) => v,
            Err(e) => {
                EnrichmentRepository::append_log(job_id, format!("[detail] probe error: {}", e))
                    .await;
                log::error!(
                    "[Enrichment] job_id {} fetch_detail DOM error: {}",
                    job_id,
                    e
                );
                return Self::retry_or_stop(job_id, "network", cancel, retry_count).await;
            }
        };
        let detail_ok = probe.get("ok").and_then(|v| v.as_bool()).unwrap_or(false);
        log::info!(
            "[Enrichment] job_id {} fetch_detail DOM ok: {}",
            job_id,
            detail_ok
        );
        if !detail_ok {
            let reason = probe
                .get("reason")
                .and_then(|v| v.as_str())
                .unwrap_or("empty")
                .to_string();
            EnrichmentRepository::append_log(job_id, format!("[detail] not ok: {}", reason)).await;
            return Self::retry_or_stop(job_id, &reason, cancel, retry_count).await;
        }
        detail.merge_dom(&probe);
        EnrichmentRepository::append_log(
            job_id,
            format!(
                "[detail] source={}, images={}, videos={}, chars={}",
                detail.source,
                detail.images.len(),
                detail.videos.len(),
                detail.character_count()
            ),
        )
        .await;
        StageFlow::Done(())
    }

    /// 阶段 ⑥-b：PDP 结构化补全（品牌 / 图集 / 完整特性 / 描述 / 条码 / 重量尺寸 / 变体）。
    ///
    /// 与 `fetch_dom_detail` 的区别：这一步读的是 Ozon 自己的 widget 状态，
    /// 不做 CSS 选择器匹配，因此不参与「structure 错误」的重试判定。
    /// 失败仅告警 —— 补全是增益，不能因它把已采到的素材判为失败。
    pub(crate) async fn fetch_pdp_struct(
        collector: &mut dyn OzonCollector,
        job_id: i64,
        detail: &mut JobDetail,
    ) {
        log::info!(
            "[Enrichment] job_id {} fetch_pdp_struct via widget state",
            job_id
        );
        // `webDescription` 的 `richAnnotationJson` 比页面骨架晚到（懒渲染/异步注入）。
        // 只探一次会稳定地拿到「有图、无富块」的半成品 —— 实测 sku 4176908568：
        // 首轮 richJson 为空、descriptionImages 有 8 张，于是富内容退化成纯图兜底，
        // 15 条正文段落全丢。这里按「富内容丰富度」取最好的一轮，拿到原生富块就提前收工。
        let mut probe = match collector
            .run_probe(crate::enrichment_probes::OZON_PDP_STRUCT_JS)
            .await
        {
            Ok(v) => v,
            Err(e) => {
                log::warn!(
                    "[Enrichment] job_id {} pdp_struct probe error（已忽略）: {}",
                    job_id,
                    e
                );
                return;
            }
        };
        let mut best = super::pdp_struct::parse_pdp_struct(&probe);
        for attempt in 1..PDP_STRUCT_RICH_ATTEMPTS {
            if super::pdp_struct::rich_score(&best) >= PDP_STRUCT_RICH_READY {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(
                PDP_STRUCT_RICH_INTERVAL_MS,
            ))
            .await;
            match collector
                .run_probe(crate::enrichment_probes::OZON_PDP_STRUCT_JS)
                .await
            {
                Ok(v) => {
                    if v.get("ok").and_then(|x| x.as_bool()) != Some(true) {
                        continue;
                    }
                    let cand = super::pdp_struct::parse_pdp_struct(&v);
                    if super::pdp_struct::rich_score(&cand) > super::pdp_struct::rich_score(&best) {
                        best = cand;
                        probe = v;
                    }
                    log::debug!(
                        "[Enrichment] job_id {} pdp_struct 富内容重试 {}/{}: score={}",
                        job_id,
                        attempt,
                        PDP_STRUCT_RICH_ATTEMPTS,
                        super::pdp_struct::rich_score(&best)
                    );
                }
                Err(e) => log::debug!(
                    "[Enrichment] job_id {} pdp_struct 重试失败（继续）: {}",
                    job_id,
                    e
                ),
            }
        }
        if probe.get("ok").and_then(|v| v.as_bool()) != Some(true) {
            let reason = probe
                .get("reason")
                .and_then(|v| v.as_str())
                .unwrap_or("unknown");
            log::warn!(
                "[Enrichment] job_id {} pdp_struct 未取到数据（已忽略）: {}",
                job_id,
                reason
            );
            return;
        }

        let p = best;
        // widget 清单进日志：Ozon 改版后能一眼看出是「没这个 widget」还是「解析路径错了」。
        let widgets = probe
            .get("diag")
            .and_then(|d| d.get("widgets"))
            .and_then(|w| w.as_array())
            .map(|a| {
                a.iter()
                    .filter_map(|x| x.as_str())
                    .take(12)
                    .collect::<Vec<_>>()
                    .join(",")
            })
            .unwrap_or_default();
        log::info!(
            "[Enrichment] job_id {} pdp_struct source={}, brand={}, images={}, chars={}, desc={}, rich_json={}, rich_imgs={}, specs(w/l/h/g)={:?}/{:?}/{:?}/{:?}, variants={}, widgets=[{}]",
            job_id,
            if p.source.is_empty() { "-" } else { &p.source },
            if p.brand_name.is_empty() { "-" } else { &p.brand_name },
            p.images.len(),
            p.characteristics.len(),
            p.description.chars().count(),
            // desc 只统计「纯文字正文」字数，纯图型富描述恒为 0。
            // 不补这两项，日志会被误读成「富内容没采集到」（sku 5668052528 事故）。
            p.rich_json.len(),
            p.description_images.len(),
            p.length_mm,
            p.width_mm,
            p.height_mm,
            p.weight_g,
            p.variants.len(),
            widgets
        );
        if p.is_empty() {
            EnrichmentRepository::append_log(
                job_id,
                "[pdp_struct] 未取到可用字段（品牌/图集/特性/描述/规格全空）".to_string(),
            )
            .await;
            return;
        }
        detail.merge_pdp(p);
    }

    /// 阶段 ⑥d：PDP 商业字段（跟卖 / 价格体系 / 卖家）回写。
    ///
    /// 为什么放在素材增强里：列表页卡片**没有**跟卖信息，首采写库时
    /// `follow_seller_count` / `follow_lowest_price` 只能是默认 0，采集箱于是显示
    /// 「跟卖 0 人 / ₽0.00」。而本阶段本来就把采集窗口停在该商品的详情页上
    /// （取图片/描述/评论），复用同一页面跑一次 `EXTRACT_OZON_PDP_FIELDS_JS`
    /// 即可拿到真实跟卖，零额外导航、零额外限流风险。
    ///
    /// 实测口径（2026-11-08，SKU 3740778074）：探针 `follow.count=278`
    /// `follow.minPrice=534`，与毛子 ERP 面板「跟卖列表：…等278个卖家 / 跟卖最低价 ₽534.00」
    /// 完全一致；同时 `price.green/black` 与该会话页面上的两个价格一一对应。
    ///
    /// 失败只告警，不影响素材增强主流程。
    pub(crate) async fn fetch_pdp_commercial(
        collector: &mut dyn OzonCollector,
        job_id: i64,
        product_id: i64,
    ) {
        let probe = match collector
            .run_probe(enrichment_probes::EXTRACT_OZON_PDP_FIELDS_JS)
            .await
        {
            Ok(v) => v,
            Err(e) => {
                log::warn!(
                    "[Enrichment] job_id {} pdp_commercial probe error（已忽略）: {}",
                    job_id,
                    e
                );
                return;
            }
        };
        if probe.get("ok").and_then(|v| v.as_bool()) != Some(true) {
            log::warn!(
                "[Enrichment] job_id {} pdp_commercial 未取到数据（已忽略）: {}",
                job_id,
                probe
                    .get("reason")
                    .and_then(|v| v.as_str())
                    .unwrap_or("unknown")
            );
            return;
        }
        let f = crate::collectors::parse_pdp_fields(&probe);
        // 价格币种：探针给 blackCurrency；空则按站点兜底（ozon.ru → RUB）。
        let currency = if f.black_currency.trim().is_empty() {
            "RUB".to_string()
        } else {
            f.black_currency.trim().to_uppercase()
        };
        // 探针价格的币种若不是卢布，按汇率折算成卢布再入库（与主采集同口径）。
        let conv = |v: Option<f64>| -> Option<f64> {
            v.map(|x| crate::electron_collector::price_to_rub(x, &currency))
        };
        Self::save_commercial_and_recompute(
            job_id,
            product_id,
            f.follow_count,
            conv(f.follow_min_price),
            conv(f.black_price),
            conv(f.green_price),
            conv(f.wallet_price),
            &currency,
            &f.seller_name,
            &f.seller_link,
            f.seller_id,
        )
        .await;
        log::info!(
            "[Enrichment] job_id {} pdp_commercial: follow={} min={:?} black={:?} green={:?} seller={}",
            job_id,
            f.follow_count,
            f.follow_min_price,
            f.black_price,
            f.green_price,
            if f.seller_name.is_empty() { "-" } else { &f.seller_name }
        );
    }

    /// 阶段 ⑥d：DOM 回退路径的跟卖报价分布补采。
    ///
    /// 仅在 API 直通通道没拿到报价时调用：页面已停在商品详情页，探针在页面内 fetch
    /// 「其他卖家的优惠」弹层，零导航、带浏览器登录态，是列表页/服务端都失败时的兜底。
    pub(crate) async fn fetch_dom_seller_offers(
        collector: &mut dyn OzonCollector,
        job_id: i64,
        product_id: i64,
    ) {
        let sku = Self::product_sku(product_id).await;
        let script = if sku > 0 {
            format!(
                "try{{window.__OZON_SELLER_SKU__='{}';}}catch(e){{}}\n{}",
                sku,
                enrichment_probes::OZON_SELLER_OFFERS_JS
            )
        } else {
            enrichment_probes::OZON_SELLER_OFFERS_JS.to_string()
        };
        match collector.run_probe(&script).await {
            Ok(probe) => {
                let n = super::seller_offers::save_offers_from_probe(product_id, &probe).await;
                log::info!(
                    "[Enrichment] job_id {} DOM 详情页跟卖报价分布: {} 条",
                    job_id,
                    n
                );
            }
            Err(e) => log::warn!(
                "[Enrichment] job_id {} 跟卖报价探针失败（已忽略）: {}",
                job_id,
                e
            ),
        }
    }

    /// 阶段 ⑦：DOM 回退采集评论，返回 `(reviews, source)`。
    ///
    /// 首选「不跳页」通道：评论页的内容同样由 composer 下发，可以在商品页内 fetch 到
    /// （`OZON_REVIEWS_API_JS`）——这样采集窗口全程停在商品页，不会跳到 /reviews/。
    /// 只有该通道失败（接口变更 / 结构解析不出）才回退到点击 tab 的旧探针。
    pub(crate) async fn fetch_dom_reviews(
        collector: &mut dyn OzonCollector,
        job_id: i64,
        url: &str,
        cancel: &Arc<AtomicBool>,
        retry_count: &mut i64,
    ) -> StageFlow<(Vec<EnrichmentReviewInput>, String)> {
        Self::set_progress(job_id, "fetch_reviews", 70.0, *retry_count).await;
        if let Some((reviews, total)) = Self::reviews_via_page_api(collector, job_id).await {
            EnrichmentRepository::append_log(
                job_id,
                format!(
                    "[reviews] source=api-page, count={}（未跳页，total={}）",
                    reviews.len(),
                    total
                ),
            )
            .await;
            return StageFlow::Done((reviews, "api-page".to_string()));
        }
        log::info!(
            "[Enrichment] job_id {} fetch_reviews fallback to DOM click (api-page unavailable)",
            job_id
        );
        Self::reviews_via_dom_click(collector, job_id, url, cancel, retry_count).await
    }

    /// 评论页 widget 通道：成功返回 `(reviews, total)`，失败返回 None（调用方回退 DOM）。
    async fn reviews_via_page_api(
        collector: &mut dyn OzonCollector,
        job_id: i64,
    ) -> Option<(Vec<EnrichmentReviewInput>, i64)> {
        let probe = match collector
            .run_probe(enrichment_probes::OZON_REVIEWS_API_JS)
            .await
        {
            Ok(v) => v,
            Err(e) => {
                log::warn!(
                    "[Enrichment] job_id {} reviews api-page error: {}",
                    job_id,
                    e
                );
                return None;
            }
        };
        if probe.get("ok").and_then(|v| v.as_bool()) != Some(true) {
            let reason = probe
                .get("reason")
                .and_then(|v| v.as_str())
                .unwrap_or("unknown");
            log::warn!(
                "[Enrichment] job_id {} reviews api-page not ok: {}",
                job_id,
                reason
            );
            return None;
        }
        let total = probe.get("total").and_then(|v| v.as_i64()).unwrap_or(0);
        Some((parse_reviews(&probe), total))
    }

    /// 旧通道：点击「Отзывы」tab（现网会整页导航到 /reviews/），采完再把窗口导航回商品页。
    async fn reviews_via_dom_click(
        collector: &mut dyn OzonCollector,
        job_id: i64,
        url: &str,
        cancel: &Arc<AtomicBool>,
        retry_count: &mut i64,
    ) -> StageFlow<(Vec<EnrichmentReviewInput>, String)> {
        log::info!("[Enrichment] job_id {} fetch_reviews via DOM click", job_id);
        let probe = match collector
            .run_probe(enrichment_probes::EXTRACT_OZON_REVIEWS_JS)
            .await
        {
            Ok(v) => v,
            Err(e) => {
                EnrichmentRepository::append_log(job_id, format!("[reviews] probe error: {}", e))
                    .await;
                log::error!(
                    "[Enrichment] job_id {} fetch_reviews DOM error: {}",
                    job_id,
                    e
                );
                return Self::retry_or_stop(job_id, "network", cancel, retry_count).await;
            }
        };
        let reviews_ok = probe.get("ok").and_then(|v| v.as_bool()).unwrap_or(false);
        log::info!(
            "[Enrichment] job_id {} fetch_reviews DOM ok: {}",
            job_id,
            reviews_ok
        );
        if !reviews_ok {
            let reason = probe
                .get("reason")
                .and_then(|v| v.as_str())
                .unwrap_or("empty")
                .to_string();
            EnrichmentRepository::append_log(job_id, format!("[reviews] not ok: {}", reason)).await;
            return Self::retry_or_stop(job_id, &reason, cancel, retry_count).await;
        }
        let reviews = parse_reviews(&probe);
        EnrichmentRepository::append_log(
            job_id,
            format!("[reviews] source=dom, count={}", reviews.len()),
        )
        .await;
        // 点击式采集把窗口带到了 /reviews/ 子页，这里导航回商品页：
        // 否则后续重试/人工观察看到的都是评论页（用户会以为采错了页面）。
        if let Err(e) = collector.navigate(url, "").await {
            log::warn!(
                "[Enrichment] job_id {} 评论采集后返回商品页失败: {}",
                job_id,
                e
            );
        }
        StageFlow::Done((reviews, "dom".to_string()))
    }

    /// 调度重试并换算成阶段控制流：已调度 → Retry，已置终态 → Stop。
    pub(crate) async fn retry_or_stop<T>(
        job_id: i64,
        reason: &str,
        cancel: &Arc<AtomicBool>,
        retry_count: &mut i64,
    ) -> StageFlow<T> {
        if Self::schedule_retry(job_id, reason, cancel, retry_count).await {
            StageFlow::Retry
        } else {
            StageFlow::Stop
        }
    }

    /// 根据错误原因决定是否重试。
    /// 返回 true → 已 sleep 且可继续循环；返回 false → 已置终态（failed/stopped/取消），调用方应 break。
    pub(crate) async fn schedule_retry(
        job_id: i64,
        reason: &str,
        cancel: &Arc<AtomicBool>,
        retry_count: &mut i64,
    ) -> bool {
        if cancel.load(Ordering::Relaxed) {
            EnrichmentRepository::set_state(
                job_id,
                "stopped",
                "init",
                0.0,
                *retry_count,
                "cancelled",
            )
            .await;
            return false;
        }
        if !classify_error(reason) {
            EnrichmentRepository::set_state(job_id, "failed", "init", 0.0, *retry_count, reason)
                .await;
            return false;
        }
        if *retry_count >= MAX_RETRIES {
            EnrichmentRepository::set_state(
                job_id,
                "failed",
                "init",
                0.0,
                *retry_count,
                &format!("retries exhausted: {}", reason),
            )
            .await;
            return false;
        }
        *retry_count += 1;
        let idx = ((*retry_count - 1) as usize).min(RETRY_BACKOFF_SECS.len() - 1);
        EnrichmentRepository::append_log(
            job_id,
            format!(
                "[retry] 第 {} 次重试，{}s 后继续，原因: {}",
                *retry_count, RETRY_BACKOFF_SECS[idx], reason
            ),
        )
        .await;
        tokio::time::sleep(Duration::from_secs(RETRY_BACKOFF_SECS[idx])).await;
        true
    }
}
