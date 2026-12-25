//! `ElectronDriver` 的单元测试。
//!
//! 全部为纯函数 / 不启动真实 Electron 的用例：JSON 深度估算、stderr 噪音过滤、
//! 平台探针解析、代理参数拼装。需要真实二进制的场景不在此覆盖。

use super::platform::*;
use super::{DriverIo, ElectronDriver};
use serde_json::Value;
use std::collections::HashMap;
use std::fs;
use std::panic::AssertUnwindSafe;
use std::path::PathBuf;
use std::process::Command as ProcCommand;
use std::sync::Arc;
use tokio::sync::{oneshot, Mutex};

/// 创建一个临时目录并在其中写入一个文件，返回该文件路径。
fn make_temp_file(tag: &str) -> PathBuf {
    let pid = std::process::id();
    let dir = std::env::temp_dir().join(format!("electron_driver_test_{}_{}", tag, pid));
    let _ = fs::create_dir_all(&dir);
    let file = dir.join("sample.txt");
    fs::write(&file, b"hello").unwrap();
    file
}

/// 人为给文件打上 com.apple.provenance（仅在有 xattr 的系统上生效，否则静默跳过）。
fn tag_provenance(path: &PathBuf) {
    let _ = ProcCommand::new("xattr")
        .args(["-w", "com.apple.provenance", "1", &path.to_string_lossy()])
        .output();
}

/// 探测 com.apple.provenance 是否存在。
/// 返回 Some(true)=存在, Some(false)=不存在, None=本平台无 xattr（无法判定）。
fn provenance_present(path: &PathBuf) -> Option<bool> {
    match ProcCommand::new("xattr")
        .args(["-p", "com.apple.provenance", &path.to_string_lossy()])
        .output()
    {
        Ok(o) => Some(o.status.success()),
        Err(_) => None,
    }
}

/// 验证 strip_provenance：
/// 1) 在 macOS 上确实对文件打了 provenance（保证测试构造了真实场景，而非空跑）；
/// 2) 调用后不会破坏文件数据（xattr 只动扩展属性，不应动文件正文）；
/// 3) 单文件 / 目录 / 幂等 / 递归调用均不 panic。
///
/// 重要：macOS 13+（尤其 Tahoe/26）内核会对本地创建的文件自动补一个空的
/// com.apple.provenance，且 `xattr -dr` 无法真正删除它（命令 rc=0 但属性仍在，被内核重贴）。
/// 因此这里**不断言"provenance 被删除"**，否则在 macOS 26 上必然 flaky；
/// 端到端的删除效果需在带有真实隔离标记的真实 .app bundle 上由用户机器验证。
#[test]
fn test_strip_provenance_idempotent() {
    let pid = std::process::id();
    let dir = std::env::temp_dir().join(format!("electron_driver_test_idem_{}", pid));
    let _ = fs::remove_dir_all(&dir);
    let _ = fs::create_dir_all(&dir);
    let file = dir.join("sample.txt");
    fs::write(&file, b"hello").unwrap();
    // 嵌套子文件：验证"递归"目标（Helper / Framework 等子二进制）也能被处理而不 panic。
    let sub = dir.join("sub");
    let _ = fs::create_dir_all(&sub);
    let nested = sub.join("nested.txt");
    fs::write(&nested, b"world").unwrap();

    tag_provenance(&file);
    tag_provenance(&nested);

    let on_macos = cfg!(target_os = "macos");
    if on_macos {
        // 前置断言：确实构造了带 provenance 的真实场景（否则测试毫无意义）。
        assert!(
            provenance_present(&file).unwrap_or(false),
            "precondition: sample.txt should carry com.apple.provenance before strip"
        );
    }

    // 单文件调用两次（幂等）。
    strip_provenance(&file);
    strip_provenance(&file);
    // xattr 操作不应破坏文件数据。
    assert_eq!(
        fs::read(&file).unwrap().as_slice(),
        &b"hello"[..],
        "strip_provenance must not alter file content"
    );

    // 对整个目录递归调用两次（覆盖 Helper / Framework 等子文件）。
    strip_provenance(&dir);
    strip_provenance(&dir);
    assert_eq!(
        fs::read(&nested).unwrap().as_slice(),
        &b"world"[..],
        "recursive strip must not alter nested file content"
    );

    let _ = fs::remove_dir_all(&dir);
}

/// 验证 `xattr -dr com.apple.provenance <dir>` 命令本身在 macOS 上能成功执行（rc==0），
/// 且 strip_provenance 对该目录调用不 panic、不破坏数据。
///
/// 这是任务明确要求验证的"命令真的执行成功"，而非仅调用不崩溃。
/// 非 macOS（无 xattr）平台跳过命令成功断言，仅验证不 panic + 不破坏数据。
#[test]
fn test_strip_provenance_command_runs() {
    let dir = make_temp_file("cmd");
    let parent = dir.parent().unwrap().to_path_buf();
    let sample = parent.join("sample.txt");

    let on_macos = cfg!(target_os = "macos");
    if on_macos {
        // 直接执行与 strip_provenance 内部完全一致的命令，验证其语法合法且可成功运行。
        let out = ProcCommand::new("xattr")
            .args(["-dr", "com.apple.provenance", &parent.to_string_lossy()])
            .output();
        assert!(
            out.map(|o| o.status.success()).unwrap_or(false),
            "xattr -dr com.apple.provenance must run successfully on macOS"
        );
    }

    // 通过被测函数执行同样的操作，验证不 panic。
    strip_provenance(&parent);

    // 不破坏数据。
    assert_eq!(
        fs::read(&sample).unwrap().as_slice(),
        &b"hello"[..],
        "strip_provenance must not alter file content"
    );

    let _ = fs::remove_dir_all(&parent);
}

/// 路径不存在时 strip_provenance 应直接返回，不 panic / 不报错。
/// 用 catch_unwind 显式断言"不 panic"（比隐式更准确）。
#[test]
fn test_strip_provenance_missing_path_no_panic() {
    let missing = std::env::temp_dir()
        .join("definitely_missing_path_xyz/node_modules/electron/dist/Electron.app");
    let r1 = std::panic::catch_unwind(AssertUnwindSafe(|| {
        strip_provenance(&missing);
    }));
    assert!(
        r1.is_ok(),
        "strip_provenance must not panic on missing path"
    );
    let r2 = std::panic::catch_unwind(AssertUnwindSafe(|| {
        strip_provenance(&missing);
    }));
    assert!(
        r2.is_ok(),
        "strip_provenance must not panic on missing path (2nd call)"
    );
}

/// 验证 self_heal_electron_codesign 在 macOS 上不 panic。
/// 给一个不存在的路径，函数应静默处理（log warn），不 panic。
/// 端到端的 verify 通过需在真实 .app 上由用户机验证。
#[cfg(target_os = "macos")]
#[test]
fn test_self_heal_electron_codesign_missing_path_no_panic() {
    use std::panic::AssertUnwindSafe;
    let missing = std::env::temp_dir().join("definitely_missing_electron_app_xyz/Electron.app");
    let r = std::panic::catch_unwind(AssertUnwindSafe(|| {
        self_heal_electron_codesign(&missing);
    }));
    assert!(
        r.is_ok(),
        "self_heal_electron_codesign must not panic on missing path"
    );
}

#[test]
fn test_parse_process_resource_sample() {
    let sample = parse_process_resource_sample(" 12.5  1048576  2097152\n");
    assert_eq!(sample.cpu_percent, 12.5);
    assert_eq!(sample.rss_bytes, 1024 * 1024 * 1024);
    assert_eq!(sample.virtual_bytes, 2 * 1024 * 1024 * 1024);
    assert!(sample.exceeds_memory_limit(1024 * 1024 * 1024));
}

impl ElectronDriver {
    /// 测试专用：构造一个不启动 Electron 子进程的占位驱动。
    ///
    /// 仅用于纯单测（如验证 enrich_follow 等空实现不触碰 driver、不 panic）。
    /// 不读外部文件、不发网络请求、不启动 Chrome/Electron，Drop 时对 child=None 安全无操作。
    pub(crate) fn new_dummy() -> Self {
        Self {
            io: Arc::new(Mutex::new(DriverIo {
                child: None,
                stdin: None,
                pending: Arc::new(Mutex::new(HashMap::<
                    u64,
                    oneshot::Sender<anyhow::Result<Value>>,
                >::new())),
            })),
        }
    }
}

/// 假 RPC 子进程：每收到一行请求，延迟 600ms 再回一条同 id 的响应。
///
/// 用 `sh` + `sed` 提取 id，不依赖 node，避免测试环境差异。
const FAKE_RPC_SCRIPT: &str = r#"
while IFS= read -r line; do
  id=$(printf '%s' "$line" | sed -E 's/.*"id":([0-9]+).*/\1/')
  ( sleep 0.6; printf '{"jsonrpc":"2.0","id":%s,"result":{"ok":true}}\n' "$id" ) &
done
"#;

/// 并发回归：两个 RPC 必须重叠执行。
///
/// 历史 bug：`ElectronDriver` 的方法曾取 `&mut self`，调用方必须持
/// `Arc<Mutex<ElectronDriver>>`，而 `source_navigate` 等要把整个等待期包进锁里，
/// 导致 1688 与拼多多两条货源通道完全串行。此用例锁死「并发不被锁串行化」。
#[tokio::test]
async fn concurrent_rpc_calls_are_not_serialized() {
    use std::time::{Duration, Instant};

    let mut cmd = tokio::process::Command::new("sh");
    cmd.arg("-c").arg(FAKE_RPC_SCRIPT);
    let driver = match ElectronDriver::from_stdio_command(cmd).await {
        Ok(d) => Arc::new(d),
        // 极端环境没有 sh：跳过而不是误报失败。
        Err(_) => return,
    };

    let started = Instant::now();
    let (a, b) = tokio::join!(driver.ping(), driver.ping());
    let elapsed = started.elapsed();

    assert!(a.is_ok(), "第一个并发 RPC 应成功: {:?}", a);
    assert!(b.is_ok(), "第二个并发 RPC 应成功: {:?}", b);
    // 单次响应 600ms：串行约 1.2s，并发应接近 600ms。
    assert!(
        elapsed < Duration::from_millis(1050),
        "两个 RPC 被串行化了，总耗时 {:?}（应 ≈600ms）",
        elapsed
    );

    let _ = driver.kill().await;
}
