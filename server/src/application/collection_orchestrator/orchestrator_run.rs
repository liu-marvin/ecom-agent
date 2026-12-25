//! `impl CollectionOrchestrator`：前置校验组装 `RunPlan`、启动后台采集、服务重启恢复中断任务。
//!
//! `prepare_run` 为 `pub(crate)`（被同模块 `run` 调用，亦被外部经由 `CollectionOrchestrator::run` 间接使用）。

use crate::application::now_str;
use crate::application::task_service::TaskService;
use crate::application::{f, json_or_string, s};
use crate::config;
use crate::persistence::repositories::ProductRepository;
use crate::persistence::repositories::RusqliteProductRepository;
use crate::persistence::repositories::RusqliteTaskRepository;
use crate::persistence::repositories::TaskRepository;
use serde_json::{json, Value};

use super::{
    CollectionCheckpoint, CollectionOrchestrator, CollectionWorker, RunPlan, TASK_CANCEL_FLAGS,
};

/// 从目标 URL 解析起始页码（未指定 `page` 或非法时为 1）。
pub(crate) fn start_page_of(url: &str) -> u32 {
    url::Url::parse(url.trim())
        .ok()
        .and_then(|parsed| {
            parsed
                .query_pairs()
                .find(|(k, _)| k == "page")
                .and_then(|(_, v)| v.parse::<u32>().ok())
        })
        .unwrap_or(1)
        .max(1)
}

/// 把目标 URL 的 `page` 参数设为指定页，保留其余 query；解析失败时原样返回。
pub(crate) fn page_url_at(url: &str, page: u32) -> String {
    let Ok(mut parsed) = url::Url::parse(url.trim()) else {
        return url.to_string();
    };
    let pairs: Vec<(String, String)> = parsed
        .query_pairs()
        .filter(|(k, _)| k != "page")
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .collect();
    if pairs.is_empty() {
        parsed.set_query(None);
    } else {
        parsed.query_pairs_mut().clear().extend_pairs(pairs);
    }
    parsed
        .query_pairs_mut()
        .append_pair("page", &page.to_string());
    parsed.to_string()
}

/// 生成下一页 URL；URL 解析失败或页码溢出时返回 `None`（停止翻页）。
pub(crate) fn next_page_url(url: &str) -> Option<String> {
    if url::Url::parse(url.trim()).is_err() {
        return None;
    }
    let next = start_page_of(url).checked_add(1)?;
    Some(page_url_at(url.trim(), next))
}

impl CollectionOrchestrator {
    /// 解析生效的物流商与运输方式（任务级优先，为空时回退系统全局默认；两者均未配置返回提示错误）。
    pub(crate) fn resolve_effective_logistics(
        task_provider: &str,
        task_method: &str,
        default_provider: &str,
        default_method: &str,
    ) -> Result<(String, String), String> {
        let p = if task_provider.trim().is_empty() {
            default_provider.trim()
        } else {
            task_provider.trim()
        };
        let m = if task_method.trim().is_empty() {
            default_method.trim()
        } else {
            task_method.trim()
        };
        if p.is_empty() || m.is_empty() {
            return Err("未配置默认物流商或运输方式，无法计算国际运费。请先前往「系统设置 → 利润计算参数 → 物流默认」选择默认物流商与运输方式后再启动任务。".to_string());
        }
        Ok((p.to_string(), m.to_string()))
    }

    /// 前置校验并组装后台采集所需的全部输入。
    ///
    /// 任一步失败都已写好任务状态，返回可直接回给前端的响应。
    pub(crate) async fn prepare_run(id: i64, enable_ai: Option<bool>) -> Result<RunPlan, Value> {
        let task = match TaskService::get(id).await {
            Some(t) => t,
            None => return Err(json!({ "ok": false, "error": "task not found" })),
        };
        // 显式启动时把标志写回任务行；续采（None）只读取，保证服务重启后 AI 模式不丢。
        let enable_ai = match enable_ai {
            Some(v) => {
                if let Err(e) = RusqliteTaskRepository::set_ai_enabled(id, v).await {
                    log::warn!("[启动] enable_ai 写回任务失败（本次仍按请求值执行）: {}", e);
                }
                v
            }
            None => task
                .get("enable_ai")
                .map(|v| {
                    v.as_i64()
                        .map(|n| n != 0)
                        .or_else(|| v.as_bool())
                        .unwrap_or(false)
                })
                .unwrap_or(false),
        };
        if enable_ai {
            log::info!("[启动] 任务 {} 启用 AI 相关性判定", id);
        }
        let urls: Vec<String> = match task.get("target_urls") {
            Some(Value::Array(arr)) => arr
                .iter()
                .filter_map(|v| v.as_str().map(|s| s.trim().to_string()))
                .filter(|s| !s.is_empty())
                .collect(),
            Some(Value::String(s)) => serde_json::from_str::<Vec<String>>(s).unwrap_or_default(),
            _ => Vec::new(),
        };
        let target_count = task
            .get("target_count")
            .and_then(|v| v.as_i64())
            .unwrap_or(50) as usize;
        let url_count = urls.len().min(20).max(1) as i64;
        let total_expected = target_count as i64 * url_count;

        let source_1688_config = json_or_string(&task, "source_1688_config");
        let task_provider = s(&task, "logistics_provider");
        let task_method = s(&task, "shipping_method");
        // 任务级固定成本（用于利润空间初筛）
        let domestic = f(&task, "domestic_logistics");
        let agent = f(&task, "agent_fee");
        let other = f(&task, "other_fee");
        let min_pm = f(&task, "min_profit_margin");
        // Ozon 商城会话 Cookie：用于 composer API 采集时绕过反爬（匿名必被 403）
        let ozon_session_cookie = config::load()
            .get("ozon")
            .and_then(|v| v.get("session_cookie"))
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();

        // 插件路径（毛子 ERP）：仅 Electron 驱动需要（Electron 模式保留历史解析校验）；
        // EgoLite 驱动复用已登录 Profile，不加载毛子插件，不得因插件目录缺失阻断采集。
        let driver_kind = config::browser_driver_config().kind;
        let plugin_path = if driver_kind == crate::browser_driver::BrowserDriverKind::EgoLite {
            String::new()
        } else {
            match config::maozi_plugin_path() {
                Ok(p) => p,
                Err(e) => {
                    let msg = format!("[启动] 毛子 ERP 插件路径解析失败: {}", e);
                    log::error!("{}", msg);
                    let _ = RusqliteTaskRepository::update_status(
                        id,
                        "error",
                        0.0,
                        0,
                        total_expected,
                        &msg,
                        &msg,
                        None,
                        Some(&now_str()),
                    )
                    .await;
                    return Err(json!({ "ok": false, "error": msg }));
                }
            }
        };

        // 目标 URL 空检必须在访问 urls[0] 前执行。
        if urls.is_empty() {
            let msg =
                "任务没有配置任何目标 URL，无法执行采集。请在任务中至少填写一个 Ozon 目标链接。"
                    .to_string();
            log::error!("[启动] {}", msg);
            let _ = RusqliteTaskRepository::update_status(
                id,
                "failed",
                0.0,
                0,
                total_expected,
                &msg,
                &msg,
                None,
                Some(&now_str()),
            )
            .await;
            return Err(json!({ "ok": false, "error": msg }));
        }

        // 严格物流校验：任务级为空时回退系统全局默认，两者都未配置则启动前直接拦截，绝不按 0 运费运行。
        let (provider, method) = match Self::resolve_effective_logistics(
            &task_provider,
            &task_method,
            &config::default_logistics_provider(),
            &config::default_shipping_method(),
        ) {
            Ok(pair) => pair,
            Err(msg) => {
                log::error!("[启动] {}", msg);
                let _ = RusqliteTaskRepository::update_status(
                    id,
                    "failed",
                    0.0,
                    0,
                    total_expected,
                    &msg,
                    &msg,
                    None,
                    Some(&now_str()),
                )
                .await;
                return Err(json!({ "ok": false, "error": msg }));
            }
        };

        // C) Electron 可用性预检（体验增强）：仅 Electron 驱动需要应用路径，EgoLite 不依赖 Electron 应用。
        if driver_kind == crate::browser_driver::BrowserDriverKind::Electron
            && config::electron_app_path().is_none()
        {
            let msg = "Electron 采集器不可用：未配置 Electron 应用路径（config.browser.electron_app_path）。请在设置页填写 Electron 应用目录或打包后的 .app 路径。".to_string();
            log::error!("[启动] {}", msg);
            let _ = RusqliteTaskRepository::update_status(
                id,
                "failed",
                0.0,
                0,
                total_expected,
                &msg,
                &msg,
                None,
                Some(&now_str()),
            )
            .await;
            return Err(json!({ "ok": false, "error": msg }));
        }

        let cancel_flag = match Self::register_cancel(id).await {
            Some(flag) => flag,
            None => return Err(json!({ "ok": false, "error": "任务已在运行，请勿重复启动" })),
        };
        let previous_status = s(&task, "status");
        let checkpoint = if previous_status == "done" {
            let _ = RusqliteTaskRepository::clear_checkpoint(id).await;
            None
        } else {
            RusqliteTaskRepository::load_checkpoint(id)
                .await
                .ok()
                .flatten()
                .and_then(|state| serde_json::from_str::<CollectionCheckpoint>(&state).ok())
        };
        let resumed_inserted = if checkpoint.is_some() {
            RusqliteProductRepository::count_for_task(id)
                .await
                .unwrap_or(0)
        } else {
            0
        };
        if let Err(e) = RusqliteTaskRepository::update_status(
            id,
            "running",
            (resumed_inserted as f64 / total_expected.max(1) as f64 * 100.0).min(100.0),
            resumed_inserted,
            total_expected,
            "",
            "",
            Some(&now_str()),
            None,
        )
        .await
        {
            TASK_CANCEL_FLAGS.lock().await.remove(&id);
            let msg = format!("任务状态初始化失败: {}", e);
            return Err(json!({ "ok": false, "error": msg }));
        }

        // 无限动态翻页：主循环在当前页自然结束后按 `?page=N+1` 继续，不设页数上限。
        // 存在续采检查点时，按已完成页数顺延起始页，兼容旧检查点的 `url_index` 语义。
        let urls: Vec<String> = if let Some(cp) = checkpoint.as_ref() {
            let done = u32::try_from(cp.url_index).unwrap_or(u32::MAX);
            urls.iter()
                .map(|u| page_url_at(u, start_page_of(u).saturating_add(done)))
                .collect()
        } else {
            urls
        };

        Ok(RunPlan {
            id,
            task,
            enable_ai,
            urls,
            target_count,
            total_expected,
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
        })
    }

    /// 真实采集：按任务 url 列表抓取 Ozon 商品 + 对应 1688 货源，写入采集箱。
    /// 立即返回 running 状态；实际工作在 tokio 后台任务中执行，并通过 tasks 表记录进度/日志。
    pub async fn run(id: i64, enable_ai: Option<bool>) -> Value {
        let plan = match Self::prepare_run(id, enable_ai).await {
            Ok(p) => p,
            Err(resp) => return resp,
        };
        let total_expected = plan.total_expected;

        // 采集主流程整体下沉到 CollectionWorker；外层只保留「启动 + panic 兜底 + 立即返回」。
        let worker = tokio::spawn(async move {
            CollectionWorker::new(plan).await.run().await;
        });

        tokio::spawn(async move {
            if let Err(e) = worker.await {
                TASK_CANCEL_FLAGS.lock().await.remove(&id);
                let reason = if e.is_panic() {
                    "后台采集任务 panic"
                } else {
                    "后台采集任务被取消或异常结束"
                };
                let msg = format!("{}: {}。已保留检查点，可在服务重启后自动续采。", reason, e);
                log::error!("[告警][守护] {}", msg);
                if let Err(db_err) = RusqliteTaskRepository::update_status(
                    id,
                    "failed",
                    0.0,
                    0,
                    total_expected,
                    &msg,
                    &msg,
                    None,
                    Some(&now_str()),
                )
                .await
                {
                    log::error!("[告警] panic 后的任务状态兜底写库失败: {}", db_err);
                }
            }
        });

        json!({ "ok": true, "status": "running", "total": total_expected })
    }

    /// 服务重启后恢复中断任务；检查点存在时从原 URL 和已见 SKU 续采。
    pub async fn recover_interrupted() -> usize {
        let running_ids: Vec<i64> = TaskService::list()
            .await
            .into_iter()
            .filter(|task| task.get("status").and_then(|v| v.as_str()) == Some("running"))
            .filter_map(|task| task.get("id").and_then(|v| v.as_i64()))
            .collect();
        for id in &running_ids {
            log::warn!("[守护] 检测到服务重启前仍在运行的任务 {}，自动恢复采集", id);
            let result = Self::run(*id, None).await;
            if result.get("ok").and_then(|v| v.as_bool()) != Some(true) {
                log::error!(
                    "[告警][守护] 任务 {} 自动恢复失败: {}",
                    id,
                    result
                        .get("error")
                        .and_then(|v| v.as_str())
                        .unwrap_or("unknown")
                );
            }
        }
        running_ids.len()
    }
}
