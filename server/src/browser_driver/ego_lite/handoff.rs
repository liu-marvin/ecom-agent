//! EgoLite 人机交接协议（`handOff` / `waitForControl`）。

use super::session_exec::SessionExecutor;
use anyhow::{anyhow, Result};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::sync::{Mutex, OnceLock};
use std::time::Duration;
use tokio::sync::Notify;

#[cfg(test)]
#[path = "tests_handoff.rs"]
mod tests_handoff;

/// 测试专用：串行化共享全局交接状态的用例，避免并行测试相互污染。
/// 使用 tokio::sync::Mutex，其 guard 为 Send，可跨 .await 持有。
#[cfg(test)]
static TEST_LOCK: OnceLock<tokio::sync::Mutex<()>> = OnceLock::new();

#[cfg(test)]
pub(crate) async fn test_guard() -> tokio::sync::MutexGuard<'static, ()> {
    TEST_LOCK
        .get_or_init(|| tokio::sync::Mutex::new(()))
        .lock()
        .await
}

/// 测试专用：重置全局交接状态。
#[cfg(test)]
pub(crate) fn reset_state_for_tests() {
    let mut state = state_lock().lock().unwrap_or_else(|err| err.into_inner());
    state.active = false;
    state.reason.clear();
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct HumanActionRequired {
    pub active: bool,
    pub reason: String,
    pub driver: String,
}

impl Default for HumanActionRequired {
    fn default() -> Self {
        Self {
            active: false,
            reason: String::new(),
            driver: "egolite".to_string(),
        }
    }
}

static HANDOFF_STATE: OnceLock<Mutex<HumanActionRequired>> = OnceLock::new();
static RESUME_NOTIFY: OnceLock<Notify> = OnceLock::new();

fn state_lock() -> &'static Mutex<HumanActionRequired> {
    HANDOFF_STATE.get_or_init(|| Mutex::new(HumanActionRequired::default()))
}

fn resume_notify() -> &'static Notify {
    RESUME_NOTIFY.get_or_init(Notify::new)
}

/// 获取当前人机交接状态
pub fn current_handoff_state() -> HumanActionRequired {
    state_lock().lock().map(|g| g.clone()).unwrap_or_default()
}

/// 唤醒等待中的人机交接任务（供 `POST /api/browser-driver/ego/resume` 调用）
pub fn resume_handoff() -> HumanActionRequired {
    if let Ok(mut g) = state_lock().lock() {
        g.active = false;
    }
    resume_notify().notify_waiters();
    current_handoff_state()
}

/// 交出控制权给用户，并更新全局 `human_action_required` 状态
pub async fn hand_off(session: &SessionExecutor, reason: &str) -> Result<()> {
    session
        .exec("hand_off", json!({ "reason": reason }))
        .await?;
    if let Ok(mut g) = state_lock().lock() {
        g.active = true;
        g.reason = reason.to_string();
        g.driver = "egolite".to_string();
    }
    Ok(())
}

/// 等待用户处理完成后，调用 `waitForControl()` 恢复控制权
pub async fn wait_for_control(session: &SessionExecutor, timeout_secs: u64) -> Result<()> {
    let wait_secs = timeout_secs.max(1);
    let wait_dur = Duration::from_secs(wait_secs);

    // 若当前处于 active 交接态，先等待前端点击「继续」唤醒（或超时）。
    // 先注册 notified() 再二次校验 active，避免「检查后、注册前」resume 触发导致丢唤醒。
    if current_handoff_state().active {
        let notified = resume_notify().notified();
        if current_handoff_state().active && tokio::time::timeout(wait_dur, notified).await.is_err()
        {
            if let Ok(mut g) = state_lock().lock() {
                g.active = false;
            }
            return Err(anyhow!(
                "EgoLite 人机交接等待超时（{wait_secs}s），任务已自动标记失败"
            ));
        }
    }

    session
        .exec("wait_for_control", json!({ "timeoutSecs": wait_secs }))
        .await?;
    if let Ok(mut g) = state_lock().lock() {
        g.active = false;
        g.reason.clear();
    }
    Ok(())
}
