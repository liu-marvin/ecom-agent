use super::*;
use crate::browser_driver::ego_lite::session_exec::{
    SessionRequest, SessionResponse, SessionTransport,
};
use async_trait::async_trait;
use std::sync::Arc;

struct HandoffMockTransport;

#[async_trait]
impl SessionTransport for HandoffMockTransport {
    async fn send_and_recv(&self, req: &SessionRequest) -> Result<SessionResponse> {
        Ok(SessionResponse {
            id: req.id,
            ok: true,
            result: json!({ "cmd": req.cmd }),
            error: None,
        })
    }

    async fn restart(&self) -> Result<()> {
        Ok(())
    }

    async fn close(&self) -> Result<()> {
        Ok(())
    }
}

#[tokio::test]
async fn handoff_and_resume_flow_works() {
    let _guard = super::test_guard().await;
    super::reset_state_for_tests();
    let exec = SessionExecutor::new(Arc::new(HandoffMockTransport), 1000);
    hand_off(&exec, "captcha").await.expect("hand_off");
    let st = current_handoff_state();
    assert!(st.active);
    assert_eq!(st.reason, "captcha");

    // 异步唤醒
    tokio::spawn(async {
        tokio::time::sleep(Duration::from_millis(30)).await;
        resume_handoff();
    });

    wait_for_control(&exec, 5)
        .await
        .expect("wait_for_control should resume");
    assert!(!current_handoff_state().active);
}

#[tokio::test]
async fn wait_for_control_times_out_when_not_resumed() {
    let _guard = super::test_guard().await;
    super::reset_state_for_tests();
    let exec = SessionExecutor::new(Arc::new(HandoffMockTransport), 1000);
    hand_off(&exec, "slider").await.expect("hand_off");
    let err = wait_for_control(&exec, 1).await.unwrap_err();
    assert!(err.to_string().contains("超时"));
    assert!(!current_handoff_state().active);
}
