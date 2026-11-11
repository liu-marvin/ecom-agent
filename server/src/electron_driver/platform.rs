//! 宿主平台适配：二进制隔离属性、国内站点绕过名单、codesign 自愈、
//! 子进程资源监控、stderr 噪音过滤。
//!
//! 这里的每条逻辑都对应一个真实故障：打包后 .app 被 `com.apple.provenance` 标记导致
//! Broken pipe、Tauri bundle 内嵌 Electron 的 codesign 失效、Electron 内存泄漏拖死宿主机。
//!
//! 2026-11-11：系统代理自动探测（`scutil --proxy`）已移除，项目默认全链路直连；
//! 代理只能通过默认关闭的显式开关 `OZON_PROXY_URL` 恢复。改动前先读 launch.rs 注释。

use std::time::Duration;
use tokio::io::AsyncReadExt;
use tokio::process::{Child, Command};
use tokio::time::timeout;

/// 清除 macOS 的 com.apple.provenance 隔离属性（打包后 .app bundle 内二进制会被打上此标记，
/// 导致子进程无法启动 → Broken pipe）。
///
/// 关键：必须用 `-dr` 递归清除整个目录树上的 `com.apple.provenance`。
/// `-d` 单独作用于目录时只清目录本身的属性，不会递归到子文件；而整个 Electron.app
/// bundle 内还有 Helper 进程、Framework 等多个需要清理的子二进制。
/// 只清这一个 key（**不要**用 `-cr` 全清），否则会破坏 codesign 自身的 seal。
pub(super) fn strip_provenance(path: &std::path::Path) {
    if !path.exists() {
        return;
    }
    // 递归清除整个目录树上的 com.apple.provenance。
    // 关键：必须用 -dr 递归（-d 对目录只清目录本身的属性，不递归到子文件），
    // 只对 com.apple.provenance 一个 key（不要用 -cr 清所有属性，会破坏 codesign 的 seal）。
    let _ = std::process::Command::new("xattr")
        .args(["-dr", "com.apple.provenance", &path.to_string_lossy()])
        .output();
}

/// 国内站点白名单：**仅在显式回滚开关（`OZON_PROXY_URL` / `ozon.proxy_url`）启用时**
/// 随 `--proxy-bypass-list` 一起注入，让国内站点走直连（更快、避免卡顿）。
///
/// 默认策略是 `--no-proxy-server`（全站直连），此时该名单不参与。
///
/// 历史背景：名单曾刻意不含 Ozon 域名——国内直连 Ozon 会出现
/// `net::ERR_CONNECTION_RESET` / SSL handshake failed（-101），上一版误把 Ozon
/// 放进绕过列表导致采集时海量 SSL 报错。那是「系统代理方案」下的取舍；
/// 现在默认强制直连，该取舍只在用户显式启用回滚开关时重新生效。
pub(super) const DOMESTIC_BYPASS_LIST: &str = "*.pinduoduo.com;*.1688.com;*.taobao.com;*.tmall.com;*.jd.com;*.item.jd.com;localhost;127.0.0.1";

// 2026-11-11：删除了 `system_proxy_url()`（`scutil --proxy` 自动探测）。
// 项目默认全链路直连、绝不跟随 macOS 系统代理；Chromium 侧由
// `launch::apply_proxy_args` 显式注入 `--no-proxy-server`。
// 恢复代理只能通过默认关闭的显式开关 `OZON_PROXY_URL`，不再自动探测系统代理，
// 出口 IP 也不会再随宿主代理软件启停 / VPN 节点切换而跳变。

/// Electron.app 运行时自愈：仅清除隔离属性（provenance / quarantine），**绝不重签**。
///
/// 已在沙箱 macOS 26.3.1 验证的关键事实：
/// - npm 安装的 Electron.app 自带 `linker-signed` 原始签名，AMFI 接受，可直接 fork/exec 启动。
/// - 任何 `codesign --sign` / `--force --deep --sign` 重签都会移除这个 linker-signed stub，
///   把 Electron.app 变成 `not signed` / 不一致状态 → AMFI 在 fork 时拒绝 → SIGKILL（退出码 9）。
/// - 因此运行时自愈**只能清 xattr，不能碰 codesign**。
/// - 清隔离属性在 macOS 15 上能删干净；macOS 26 内核会自动重贴 provenance（删不掉），
///   但原始 linker-signed 状态本身就能启动，所以无害。
///
/// 仅 Tauri bundle 模式（bundled_exe 存在）下生效；dev 模式不触发。
#[cfg(target_os = "macos")]
pub(super) fn self_heal_electron_codesign(electron_app_dir: &std::path::Path) {
    use std::process::Command;

    // 仅清除隔离属性，绝不调用 codesign 重签（重签会破坏 linker-signed → SIGKILL）
    let _ = Command::new("xattr")
        .args(["-dr", "com.apple.provenance"])
        .arg(electron_app_dir)
        .output();
    let _ = Command::new("xattr")
        .args(["-dr", "com.apple.quarantine"])
        .arg(electron_app_dir)
        .output();

    log::info!(
        "[Electron] 运行时自愈: 已清除隔离属性（provenance/quarantine），保留原始 linker-signed 签名"
    );
}

#[cfg(not(target_os = "macos"))]
pub(super) fn self_heal_electron_codesign(_electron_app_dir: &std::path::Path) {
    // 非 macOS 平台 no-op
}

/// 是否为 Chromium WebRTC/STUN 的网络噪音行。
///
/// 典型样本（与采集无关，本机无 STUN 出口时必现）：
/// - `ERROR:services/network/p2p/socket_manager.cc:137) Failed to resolve address for stun.xxx., errorcode: -105`
/// - `ERROR:third_party/webrtc/p2p/base/stun_port.cc:124] Binding request timed out from 192.168.1.x:63687 (en0)`
pub(super) fn is_webrtc_noise(line: &str) -> bool {
    if line.contains("socket_manager.cc") || line.contains("stun_port.cc") {
        return true;
    }
    let l = line.to_ascii_lowercase();
    l.contains("failed to resolve address for stun.") || l.contains("binding request timed out")
}

/// 读取子进程 stderr 尾部最多 `max_bytes` 字节，用于启动失败时的诊断。
///
/// 在 spawn 后短时间内调用；若 200ms 内仍读不到数据（或进程已 EOF / 出错）即放弃，
/// 绝不阻塞主流程。仅在子进程已退出、需要排查"是 SIGKILL 还是 JS 报错"时调用。
pub(super) async fn read_child_stderr_tail(child: &mut Child, max_bytes: usize) -> String {
    let mut buf: Vec<u8> = Vec::with_capacity(max_bytes.min(4096));
    if let Some(mut stderr) = child.stderr.take() {
        let mut tmp = [0u8; 1024];
        loop {
            match timeout(Duration::from_millis(200), stderr.read(&mut tmp)).await {
                // 读到 0 字节 = EOF，停止
                Ok(Ok(0)) => break,
                // 读到数据：追加到 buf，达到 max_bytes 即停止
                Ok(Ok(n)) => {
                    let remaining = max_bytes.saturating_sub(buf.len());
                    if remaining == 0 {
                        break;
                    }
                    let take = n.min(remaining);
                    buf.extend_from_slice(&tmp[..take]);
                    if buf.len() >= max_bytes {
                        break;
                    }
                }
                // 读取出错或超时：放弃，避免阻塞
                Ok(Err(_)) | Err(_) => break,
            }
        }
    }
    String::from_utf8_lossy(&buf).to_string()
}

pub(super) const ELECTRON_MEMORY_ALERT_BYTES: u64 = 2 * 1024 * 1024 * 1024;

#[derive(Debug, Clone, Copy)]
pub(super) struct ProcessResourceSample {
    pub(super) cpu_percent: f64,
    pub(super) rss_bytes: u64,
    pub(super) virtual_bytes: u64,
}

impl ProcessResourceSample {
    pub(super) fn exceeds_memory_limit(self, limit: u64) -> bool {
        self.rss_bytes >= limit
    }
}

pub(super) fn parse_process_resource_sample(output: &str) -> ProcessResourceSample {
    let mut fields = output.split_whitespace();
    let cpu_percent = fields.next().and_then(|v| v.parse().ok()).unwrap_or(0.0);
    let rss_bytes = fields
        .next()
        .and_then(|v| v.parse::<u64>().ok())
        .unwrap_or(0)
        .saturating_mul(1024);
    let virtual_bytes = fields
        .next()
        .and_then(|v| v.parse::<u64>().ok())
        .unwrap_or(0)
        .saturating_mul(1024);
    ProcessResourceSample {
        cpu_percent,
        rss_bytes,
        virtual_bytes,
    }
}

#[cfg(unix)]
pub(super) fn monitor_process_resources(pid: u32) {
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_secs(30)).await;
            let output = match Command::new("ps")
                .args([
                    "-o",
                    "%cpu=",
                    "-o",
                    "rss=",
                    "-o",
                    "vsz=",
                    "-p",
                    &pid.to_string(),
                ])
                .output()
                .await
            {
                Ok(output) if output.status.success() => output,
                _ => break,
            };
            let text = String::from_utf8_lossy(&output.stdout);
            if text.trim().is_empty() {
                break;
            }
            let sample = parse_process_resource_sample(&text);
            if sample.exceeds_memory_limit(ELECTRON_MEMORY_ALERT_BYTES) {
                log::error!(
                    "[告警][Electron] PID {} 内存过高: RSS={}MB, VSZ={}MB, CPU={:.1}%",
                    pid,
                    sample.rss_bytes / 1024 / 1024,
                    sample.virtual_bytes / 1024 / 1024,
                    sample.cpu_percent
                );
            } else {
                log::info!(
                    "[监控][Electron] PID {} RSS={}MB, VSZ={}MB, CPU={:.1}%",
                    pid,
                    sample.rss_bytes / 1024 / 1024,
                    sample.virtual_bytes / 1024 / 1024,
                    sample.cpu_percent
                );
            }
        }
    });
}

#[cfg(not(unix))]
pub(super) fn monitor_process_resources(_pid: u32) {}
