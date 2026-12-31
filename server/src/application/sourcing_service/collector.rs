//! 货源补全编排：启动 Electron 驱动、取目标商品、逐条图搜并回写。

use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::Duration;

use crate::application::json_or_string;
use crate::application::task_service::TaskService;
use crate::browser_driver::{BrowserDriver, BrowserDriverFactory};
use crate::collector_port::{factory, SourceCollector};
use crate::config;
use crate::persistence::repositories::{
    ProductRepository, RusqliteProductRepository, RusqliteSourceAttemptRepository,
};
use crate::source_collector::SourceFindResult;

use serde_json::{json, Value};

use super::SourcingService;

impl SourcingService {
    /// 货源补全编排：`platform` 支持 `1688` / `pdd` / `both`。
    ///
    /// 目标商品：显式 `product_ids` 时全量重跑；否则按「该平台从未尝试过或上次通道失败」筛，
    /// 不看 `source_status`（complete 只表示主表定价字段齐全）。每个商品在选定的平台上
    /// 各自图搜、回写 `product_sources` 并记一条平台终态，采不到货源不阻断其它平台。
    /// 一个商品只有单一平台货源是合法结果。
    ///
    /// 返回 `{ ok, collected, updated, skipped, note }`。
    pub async fn run_collection(
        task_id: i64,
        product_ids: Option<Vec<i64>>,
        platform: &str,
    ) -> Value {
        let task = match TaskService::get(task_id).await {
            Some(t) => t,
            None => {
                return json!({ "ok": false, "error": "task not found", "collected": 0, "updated": 0, "skipped": 0 });
            }
        };
        let cfg = json_or_string(&task, "source_1688_config");
        // 1688 必须有 cookie；拼多多依赖 Electron 持久化 session，cookie 可为空。
        // 任务级 cookie 优先，为空时回退全局 config.ozon.a1688_cookie（与即时链路
        // worker_setup 一致）。只看任务级会让「全局已配、任务未配」的补齐任务
        // 静默丢掉整个 1688 通道，表现为同一商品只有拼多多货源。
        let global_ozon = config::load().get("ozon").cloned().unwrap_or(Value::Null);
        let cookie = Self::resolve_source_cookie(&cfg, &global_ozon);
        // both 表示两个通道都跑；单平台显式指定时尊重用户选择。
        // EgoLite 模式复用浏览器已登录态，1688 无需 cookie 即视为可用。
        // 只过滤不可用的通道，不把「某平台没采到」当成错误——单一平台货源是合法结果。
        let has_1688 = !cookie.is_empty()
            || config::browser_driver_config().kind
                == crate::browser_driver::BrowserDriverKind::EgoLite;
        let platforms =
            match Self::resolve_platforms(platform, has_1688, config::source_pdd_enabled()) {
                Ok(v) => v,
                Err(e) => {
                    return json!({
                        "ok": false, "error": e,
                        "collected": 0, "updated": 0, "skipped": 0
                    })
                }
            };
        let pdd_cookie = config::source_pdd_cookie();

        // 1688 货源会话使用独立无扩展浏览器，不加载毛子 ERP 插件，也不依赖插件路径。
        // 1688 图片搜同款结果页 URL 由 source_collector 内部统一构造为包含 imageAddress 的标准格式。
        if cfg.get("image_search_url").is_some() {
            log::warn!(
                "[1688] 任务级 image_search_url 配置已废弃，系统将忽略该字段并使用标准结果页 URL"
            );
        }

        // 货源补全沿用统一的浏览器驱动配置，支持 Electron / EgoLite 双引擎。
        let driver_cfg = config::browser_driver_config();
        let driver_type = driver_cfg.kind.as_str().to_string();
        let electron_driver: Option<Arc<dyn BrowserDriver>> =
            match Self::launch_driver(&driver_cfg).await {
                Ok(d) => Some(d),
                Err(e) => return e,
            };

        // 取目标商品：显式 product_ids 时全量重跑；否则按「该平台是否采过 / 上次是否失败」筛，
        // 不再用 source_status 过滤（complete 只表示主表字段齐全，不代表两个平台都采过）。
        let products: Vec<Value> =
            match Self::load_target_products(task_id, product_ids, &platforms).await {
                Ok(ps) => ps,
                Err(e) => return e,
            };

        let quota_limit = cfg
            .get("source_quota_limit")
            .and_then(|v| v.as_u64())
            .map(|v| v as usize);
        let (products, quota_skipped) = Self::apply_source_quota(products, quota_limit);
        if quota_skipped > 0 {
            log::info!(
                "[货源][配额漏斗] 任务 {} 已按蓝海分优先保留前 {} 个商品，截断跳过 {} 个低分商品",
                task_id,
                products.len(),
                quota_skipped
            );
        }

        let total = products.len() + quota_skipped;
        let mut collected = 0i64;
        let mut updated = 0i64;
        let mut skipped = quota_skipped as i64;
        let platforms_note = platforms.join(" + ");

        for p in &products {
            let pid = match p["id"].as_i64() {
                Some(x) => x,
                None => {
                    skipped += 1;
                    continue;
                }
            };
            for plat in &platforms {
                let (c, u, s) = Self::collect_one_platform(
                    pid,
                    p,
                    &task,
                    *plat,
                    &cookie,
                    &pdd_cookie,
                    electron_driver.clone(),
                    &driver_type,
                )
                .await;
                collected += c;
                updated += u;
                skipped += s;
            }
        }

        // Electron 模式下关闭本任务启动的 Electron 进程
        if let Some(driver) = electron_driver {
            log::info!("[货源] 任务结束，关闭 Electron 进程");
            let _ = driver.kill().await;
        }

        let quota_suffix = if quota_skipped > 0 {
            format!("（配额漏斗截断 {} 个低分商品）", quota_skipped)
        } else {
            String::new()
        };
        let note = format!(
            "平台 {}：共 {} 个商品，成功补全 {} 个，跳过/失败 {} 个{}",
            platforms_note, total, collected, skipped, quota_suffix
        );
        json!({
            "ok": true,
            "collected": collected,
            "updated": updated,
            "skipped": skipped,
            "note": note
        })
    }

    /// 货源配额漏斗：设置正整数配额且小于总量时，按蓝海分降序截断仅抓取高潜 Top K。
    pub(crate) fn apply_source_quota(
        mut products: Vec<Value>,
        quota_limit: Option<usize>,
    ) -> (Vec<Value>, usize) {
        let Some(limit) = quota_limit.filter(|&n| n > 0 && n < products.len()) else {
            return (products, 0);
        };
        let score_of = |item: &Value| -> f64 {
            match item.get("blue_ocean_score") {
                Some(Value::Number(n)) => n.as_f64().unwrap_or(f64::NEG_INFINITY),
                Some(Value::String(s)) => s.trim().parse::<f64>().unwrap_or(f64::NEG_INFINITY),
                _ => f64::NEG_INFINITY,
            }
        };
        products.sort_by(|a, b| {
            score_of(b)
                .partial_cmp(&score_of(a))
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        let dropped = products.len() - limit;
        products.truncate(limit);
        (products, dropped)
    }

    /// 1688 cookie 取值：任务级 `source_1688_config.cookie` 优先，空则回退全局
    /// `config.ozon.a1688_cookie`。与即时链路 `worker_setup` 的口径保持一致。
    /// 纯函数，便于单测「任务级未配但全局已配」时 both 仍能保留 1688 通道。
    pub(crate) fn resolve_source_cookie(task_cfg: &Value, global_ozon: &Value) -> String {
        let task_cookie = task_cfg
            .get("cookie")
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .trim()
            .to_string();
        if !task_cookie.is_empty() {
            return task_cookie;
        }
        global_ozon
            .get("a1688_cookie")
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .trim()
            .to_string()
    }

    /// 解析浏览器驱动类型与 Electron 应用路径（来自 browser 配置，回退默认值）。
    #[cfg(test)]
    pub(crate) fn resolve_driver_config(browser_config: &Value) -> (String, String) {
        let driver_type = browser_config
            .get("driver")
            .and_then(|v| v.as_str())
            .unwrap_or("electron")
            .to_string();
        let electron_app_path = std::env::var("ELECTRON_APP_PATH")
            .ok()
            .filter(|s| !s.is_empty())
            .or_else(|| {
                browser_config
                    .get("electron_app_path")
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string())
            })
            .unwrap_or_else(|| "./electron-app".to_string());
        (driver_type, electron_app_path)
    }

    /// 按统一配置启动浏览器驱动并做健康检查；失败返回含错误信息的 JSON 以便调用方早返回。
    async fn launch_driver(
        cfg: &crate::browser_driver::BrowserDriverConfig,
    ) -> Result<Arc<dyn BrowserDriver>, Value> {
        log::info!("[货源] 使用 {} 驱动", cfg.kind.as_str());
        match BrowserDriverFactory::launch(cfg.kind, cfg).await {
            Ok(driver) => {
                match tokio::time::timeout(Duration::from_secs(5), driver.ping()).await {
                    Ok(Ok(_)) => log::info!("[货源][{}] 健康检查通过", cfg.kind.as_str()),
                    Ok(Err(e)) => log::warn!("[货源][{}] 健康检查失败: {}", cfg.kind.as_str(), e),
                    Err(_) => log::warn!("[货源][{}] 健康检查超时（5s）", cfg.kind.as_str()),
                }
                Ok(driver)
            }
            Err(e) => Err(json!({
                "ok": false,
                "error": format!("启动 {} 驱动失败: {}", cfg.kind.as_str(), e),
                "collected": 0, "updated": 0, "skipped": 0
            })),
        }
    }

    /// 取任务下目标商品：显式 `product_ids` 时全量重跑；否则按「各目标平台是否采过」筛。
    ///
    /// `source_status` 不参与筛选：complete 只代表主表定价字段齐全，不代表两个平台都采过。
    /// 一个商品只有 1688、只有 pdd 或两者都有都是合法结果，这里只挑出仍需要跑的平台
    /// 所对应的商品（从未尝试过，或上次通道失败）。
    async fn load_target_products(
        task_id: i64,
        product_ids: Option<Vec<i64>>,
        platforms: &[&str],
    ) -> Result<Vec<Value>, Value> {
        let ids = match product_ids {
            Some(ids) if !ids.is_empty() => ids,
            _ => {
                let mut merged = Vec::new();
                for &plat in platforms {
                    match RusqliteSourceAttemptRepository::product_ids_needing_platform(
                        task_id, plat,
                    )
                    .await
                    {
                        Ok(mut v) => merged.append(&mut v),
                        Err(e) => {
                            log::error!("[货源] 查询 {} 待补商品失败: {}", plat, e);
                            return Err(json!({
                                "ok": false,
                                "error": format!("查询待补商品失败: {}", e),
                                "collected": 0, "updated": 0, "skipped": 0
                            }));
                        }
                    }
                }
                merged.sort_unstable();
                merged.dedup();
                if merged.is_empty() {
                    return Ok(Vec::new());
                }
                merged
            }
        };
        let ps = RusqliteProductRepository::list_for_task(task_id, Some(ids)).await;
        match ps {
            Ok(ps) => Ok(ps.into_iter().map(|p| p.to_value()).collect()),
            Err(e) => {
                log::error!("[货源] 查询商品失败: {}", e);
                Err(json!({
                    "ok": false,
                    "error": format!("查询商品失败: {}", e),
                    "collected": 0, "updated": 0, "skipped": 0
                }))
            }
        }
    }

    /// 为单个商品打开货源采集器（1688 图搜 / 拼多多上传式图搜）；打开失败返回 None（调用方跳过）。
    async fn open_source_collector(
        platform: &str,
        cookie: &str,
        pdd_cookie: &str,
        electron_driver: Option<Arc<dyn BrowserDriver>>,
        pid: i64,
    ) -> Option<Box<dyn SourceCollector>> {
        if platform == "pdd" {
            match factory::build_pdd_source_collector(pdd_cookie, electron_driver).await {
                Ok(c) => Some(c),
                Err(e) => {
                    log::warn!("[货源] 商品 {} 打开拼多多失败: {}", pid, e);
                    println!("[拼多多] 商品 {} 打开拼多多会话失败: {}", pid, e);
                    None
                }
            }
        } else {
            match factory::build_source_collector(cookie, electron_driver).await {
                Ok(c) => Some(c),
                Err(e) => {
                    log::warn!("[货源] 商品 {} 打开 1688 失败: {}", pid, e);
                    println!("[1688] 商品 {} 打开 1688 会话失败: {}", pid, e);
                    None
                }
            }
        }
    }

    /// 解析平台参数并过滤不可用通道（纯函数，便于单测）。
    ///
    /// `both` 只跑当前可用的通道；缺 1688 cookie 或拼多多开关关闭都不算错误，
    /// 因为「只有单一平台货源」是合法结果。两个都不可用才拒绝执行。
    pub(crate) fn resolve_platforms(
        platform: &str,
        has_1688_cookie: bool,
        pdd_enabled: bool,
    ) -> Result<Vec<&'static str>, String> {
        match platform {
            "1688" => {
                if !has_1688_cookie {
                    return Err(
                        "未配置 1688 登录态 cookie（tasks.source_1688_config.cookie 为空）"
                            .to_string(),
                    );
                }
                Ok(vec!["1688"])
            }
            "pdd" => Ok(vec!["pdd"]),
            "both" => {
                let mut v = Vec::new();
                if has_1688_cookie {
                    v.push("1688");
                }
                if pdd_enabled {
                    v.push("pdd");
                }
                if v.is_empty() {
                    return Err(
                        "两个货源通道均不可用：1688 未配置 cookie，且拼多多采集开关未开启"
                            .to_string(),
                    );
                }
                Ok(v)
            }
            other => Err(format!(
                "暂不支持的货源平台: {}（支持 1688 / pdd / both）",
                other
            )),
        }
    }

    /// 单个商品在单个平台上的图搜 + 回写。返回 `(collected, updated, skipped)`。
    /// 参数按值传递的是编排上下文，仅本函数一个调用点，不为此引入状态结构体。
    #[allow(clippy::too_many_arguments)]
    async fn collect_one_platform(
        pid: i64,
        p: &Value,
        task: &Value,
        platform: &str,
        cookie: &str,
        pdd_cookie: &str,
        electron_driver: Option<Arc<dyn BrowserDriver>>,
        driver_type: &str,
    ) -> (i64, i64, i64) {
        let mut collected = 0i64;
        let mut updated = 0i64;
        let mut skipped = 0i64;
        let tag = if platform == "pdd" {
            "拼多多"
        } else {
            "1688"
        };
        let image_url = p["image"].as_str().unwrap_or("").to_string();
        if image_url.is_empty() {
            log::warn!("[{}] 商品 {} 无主图，跳过图片搜同款", tag, pid);
            return (0, 0, 1);
        }
        println!("[{}] 商品 {} 开始图片搜同款，主图: {}", tag, pid, image_url);
        let mut collector =
            match Self::open_source_collector(platform, cookie, pdd_cookie, electron_driver, pid)
                .await
            {
                Some(c) => c,
                None => return (0, 0, 1),
            };
        if platform == "pdd" {
            println!(
                "[拼多多] 商品 {} 拼多多会话已打开（驱动: {}）",
                pid, driver_type
            );
        } else {
            println!(
                "[1688] 商品 {} 1688 会话已打开（cookie 长度 {}，驱动: {}）",
                pid,
                cookie.len(),
                driver_type
            );
        }

        let top_x = if platform == "pdd" {
            config::source_pdd_top_x()
        } else {
            config::source_top_x()
        };
        // 补齐链路当前无任务级取消标志，使用永远为 false 的占位标志。
        let noop_cancel = Arc::new(AtomicBool::new(false));
        let candidate_limit = top_x.saturating_mul(config::source_candidate_multiplier());
        let rel_cfg = config::relevance_config();
        // 起批、库存、规格属于跟卖硬条件，不依赖可选的相关性开关。
        let gate = Some(super::relevance::SourceGate::new(
            super::relevance::stored_context(
                p,
                crate::exchange::current_rate(),
            ),
            rel_cfg,
        ));

        // 多规格按各自图片找源；有无跟卖价仅决定能否核算利润。
        if platform == "1688" {
            let variants = crate::application::listing_draft_service::collected_variants(p);
            if variants.iter().any(|v|v.get("follow_status").is_some()) {
                let result = super::variant_quote::search(pid,p,&variants,collector.as_ref(),top_x).await;
                collector.close().await;
                return result;
            }
        }
        let results = collector
            .search_and_extract_gated(&image_url, candidate_limit, top_x.max(1), noop_cancel, gate)
            .await;
        let found_count = results
            .iter()
            .filter(|r| matches!(r, SourceFindResult::Found(_)))
            .count();
        // 闸门前的原始结果用于判通道终态：登录墙 / 滑块 / 页面异常必须留痕，
        // 否则补齐任务无从知道这个平台为什么没有货源。
        let mut outcome = super::attempts::summarize(platform, &results);
        log::info!(
            "[{}] 商品 {} 图搜完成，共 {} 条结果，成功 {} 条",
            tag,
            pid,
            results.len(),
            found_count
        );
        println!(
            "[{}] 商品 {} 图搜完成，共 {} 条结果，成功 {} 条，开始逐条写入数据库",
            tag,
            pid,
            results.len(),
            found_count
        );

        let before = collected;
        Self::process_product_sources(
            pid,
            p,
            task,
            results,
            tag,
            top_x,
            &mut collected,
            &mut updated,
            &mut skipped,
        )
        .await;
        collector.close().await;
        super::attempts::mark_written(&mut outcome, collected - before);

        let task_id = task.get("id").and_then(|v| v.as_i64()).unwrap_or(0);
        super::attempts::record(pid, task_id, &[outcome]).await;
        (collected, updated, skipped)
    }
}
