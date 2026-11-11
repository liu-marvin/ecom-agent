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

impl CollectionOrchestrator {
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
                .map(|v| v.as_i64().map(|n| n != 0).or_else(|| v.as_bool()).unwrap_or(false))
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
        let provider = s(&task, "logistics_provider");
        let method = s(&task, "shipping_method");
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

        // 插件路径（毛子 ERP）：env > config.json > 默认硬编码；必须存在且包含 manifest.json。
        let plugin_path = match config::maozi_plugin_path() {
            Ok(p) => p,
            Err(e) => {
                let msg = format!("[启动] 毛子 ERP 插件路径解析失败: {}", e);
                log::error!("{}", msg);
                let _ = RusqliteTaskRepository::update_status(
                    id, "error", 0.0, 0, total_expected, &msg, &msg, None, Some(&now_str()),
                )
                .await;
                return Err(json!({ "ok": false, "error": msg }));
            }
        };

        // 目标 URL 空检必须在访问 urls[0] 前执行。
        if urls.is_empty() {
            let msg =
                "任务没有配置任何目标 URL，无法执行采集。请在任务中至少填写一个 Ozon 目标链接。"
                    .to_string();
            log::error!("[启动] {}", msg);
            let _ = RusqliteTaskRepository::update_status(
                id, "failed", 0.0, 0, total_expected, &msg, &msg, None, Some(&now_str()),
            )
            .await;
            return Err(json!({ "ok": false, "error": msg }));
        }

        // C) Electron 可用性预检（体验增强）：Phase 2 起仅 Electron 驱动。
        if config::electron_app_path().is_none() {
            let msg = "Electron 采集器不可用：未配置 Electron 应用路径（config.browser.electron_app_path）。请在设置页填写 Electron 应用目录或打包后的 .app 路径。".to_string();
            log::error!("[启动] {}", msg);
            let _ = RusqliteTaskRepository::update_status(
                id, "failed", 0.0, 0, total_expected, &msg, &msg, None, Some(&now_str()),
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
            RusqliteProductRepository::count_for_task(id).await.unwrap_or(0)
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
                    id, "failed", 0.0, 0, total_expected, &msg, &msg, None, Some(&now_str()),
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
