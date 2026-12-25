use super::*;
use std::sync::atomic::AtomicUsize;

struct MockTransport {
    mode: &'static str,
    attempts: AtomicUsize,
}

impl MockTransport {
    fn new(mode: &'static str) -> Self {
        Self {
            mode,
            attempts: AtomicUsize::new(0),
        }
    }
}

#[async_trait]
impl SessionTransport for MockTransport {
    async fn send_and_recv(&self, req: &SessionRequest) -> Result<SessionResponse> {
        let n = self.attempts.fetch_add(1, Ordering::SeqCst);
        match self.mode {
            "ok" => Ok(SessionResponse {
                id: req.id,
                ok: true,
                result: json!({ "cmd": req.cmd, "args": req.args }),
                error: None,
            }),
            "biz_err" => Ok(SessionResponse {
                id: req.id,
                ok: false,
                result: Value::Null,
                error: Some("element not found".to_string()),
            }),
            "flaky_then_ok" => {
                if n == 0 {
                    Err(anyhow!("broken pipe"))
                } else {
                    Ok(SessionResponse {
                        id: req.id,
                        ok: true,
                        result: json!({ "recovered": true }),
                        error: None,
                    })
                }
            }
            "timeout" => {
                tokio::time::sleep(Duration::from_millis(400)).await;
                Ok(SessionResponse {
                    id: req.id,
                    ok: true,
                    result: Value::Null,
                    error: None,
                })
            }
            _ => Err(anyhow!("unknown mode")),
        }
    }

    async fn restart(&self) -> Result<()> {
        Ok(())
    }

    async fn close(&self) -> Result<()> {
        Ok(())
    }
}

#[tokio::test]
async fn exec_parses_success_response() {
    let exec = SessionExecutor::new(Arc::new(MockTransport::new("ok")), 1000);
    let res = exec
        .exec("collect_once", json!({ "page": 1 }))
        .await
        .expect("should succeed");
    assert_eq!(res["cmd"], "collect_once");
    assert_eq!(res["args"]["page"], 1);
}

#[tokio::test]
async fn exec_maps_business_error_without_retry() {
    let transport = Arc::new(MockTransport::new("biz_err"));
    let exec = SessionExecutor::new(transport.clone(), 1000).with_retries(2);
    let err = exec.exec("evaluate", json!({})).await.unwrap_err();
    assert!(err.to_string().contains("element not found"));
    assert_eq!(transport.attempts.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn exec_retries_on_transport_error() {
    let transport = Arc::new(MockTransport::new("flaky_then_ok"));
    let exec = SessionExecutor::new(transport.clone(), 1000).with_retries(1);
    let res = exec.exec("ping", json!({})).await.expect("should recover");
    assert_eq!(res["recovered"], true);
    assert_eq!(transport.attempts.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn exec_times_out_and_reports_error() {
    let exec = SessionExecutor::new(Arc::new(MockTransport::new("timeout")), 100).with_retries(0);
    let err = exec.exec("open", json!({})).await.unwrap_err();
    assert!(err.to_string().contains("超时"));
}

/// 真实 CLI 传输管道探针：用未知命令让桥接器快速返回错误，验证
/// spawn → stdin 注入脚本 → stderr 读取 __APT_RESP__ 响应 全链路。
/// 不含 GUI 依赖（不触发 taskSpace），故可在无浏览器环境运行。
#[tokio::test]
async fn real_transport_plumbing_probe() {
    // 该测试依赖本机 ego-browser，仅手工验证用；默认忽略以免无 CLI 环境失败。
    if std::env::var("APT_RUN_REAL_PROBE").ok().as_deref() != Some("1") {
        eprintln!("SKIP real probe (set APT_RUN_REAL_PROBE=1)");
        return;
    }
    let t = super::StdioSessionTransport::new("ego-browser", "apt-probe", "");
    let req = super::SessionRequest {
        id: 42,
        cmd: "__unknown_probe__".into(),
        args: serde_json::json!({}),
    };
    match super::SessionTransport::send_and_recv(&t, &req).await {
        Ok(resp) => eprintln!(
            "REAL RESP: id={} ok={} error={:?}",
            resp.id, resp.ok, resp.error
        ),
        Err(e) => eprintln!("REAL ERR: {}", e),
    }
}

#[test]
fn build_script_uses_top_level_await_not_iife() {
    let req = super::SessionRequest {
        id: 7,
        cmd: "open".into(),
        args: serde_json::json!({"url":"x"}),
    };
    let script = super::StdioSessionTransport::build_script(&req, "apt-collect", "p1");
    // 顶层 await 必须存在，且不能是被 IIFE 包住的 `(async () =>`
    assert!(
        script.contains("var __result = await"),
        "必须用顶层 await: {}",
        &script[..200]
    );
    assert!(
        !script.contains("(async () =>"),
        "不能用 IIFE（退出前不会等待）"
    );
    assert!(script.contains("__APT_RESP__"), "必须有响应前缀");
    assert!(script.contains("createAptBridge"), "必须注入桥接器");
    // 必须注入共享探针，否则 collect_once 回退到不存在的 window.__APT_*__ → 静默 0 结果
    assert!(
        script.contains("stage1_collect"),
        "必须注入 stage1_collect 探针"
    );
    assert!(
        script.contains("setProbes("),
        "必须向桥接器注入 probes（setProbes 兜底）"
    );
    assert!(
        script.contains("__APT_SKIP_AUTO_INIT__"),
        "必须关闭桥接器无参自初始化，否则探针注入被抢占"
    );
    // spaceName 必须是传入的固定名（一个 space 多 tab），不能是时间戳/pid run_id
    assert!(
        script.contains("spaceName: \"apt-collect\""),
        "spaceName 必须是固定用途名: {}",
        &script[..400]
    );
}

/// 两个 transport 实例传入相同的 space 名时，注入脚本的 spaceName 相同 →
/// 它们共享同一个 taskSpace（一个 space 多 tab），但各自 session id 不同（runtime 隔离）。
#[test]
fn same_space_name_yields_same_space_in_script() {
    let a = super::StdioSessionTransport::new("ego-browser", "ai-product-tool-collect", "p1");
    let b = super::StdioSessionTransport::new("ego-browser", "ai-product-tool-collect", "p1");
    // space_name 字段固定相同（私有字段，同模块测试可访问）
    assert_eq!(
        a.space_name, b.space_name,
        "同用途 driver 必须共享 space 名"
    );
    // run_id 必须不同（各自独立 session/runtime，避免并发抢 tab）
    assert_ne!(a.run_id, b.run_id, "不同 driver 必须有不同 session id");
}
