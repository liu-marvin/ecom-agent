//! 启动子进程：解析二进制优先级、落出站参数、建 stdio 管道、接管 stdout/stderr。
//!
//! 拆成独立模块是因为「找到可执行的 Electron」和「跑起来之后怎么通信」是两件事 ——
//! 前者踩的是打包/签名/下载的坑，后者踩的是管道与生命周期管理的坑。

use anyhow::{anyhow, Result};
use serde_json::Value;
use std::collections::HashMap;
#[cfg(unix)]
use std::os::unix::process::ExitStatusExt;
use std::path::Path;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::{Child, Command};
use tokio::sync::{oneshot, Mutex};

use super::platform::*;
use super::{safe_parse_json, MAX_RPC_LINE_LEN};

/// 按优先级解析要启动的 Electron 二进制，并在 spawn 前完成两件自愈：
/// codesign 重签（Tauri bundle 内嵌场景）与二进制下载（开发模式首次启动）。
///
/// 优先级：
///   1. electron-app/Contents/MacOS/AI Product Tool（electron-builder 独立打包产物）
///   2. node_modules/electron/dist/Electron.app/Contents/MacOS/Electron（Tauri bundle 内嵌）
///   3. node_modules/.bin/electron（开发模式，需要 node 在 PATH 中）
///   4. npx electron（最后的回退）
pub(super) async fn resolve_launch_command(
    exec_path: &Path,
    electron_app_path: &str,
) -> Result<Command> {
    // 查找 Electron 原生二进制（不依赖 node_modules/.bin/electron，因为那是 #!/usr/bin/env node 脚本，
    // Tauri 子进程环境中找不到 node 会导致立即退出码 1）。
    // 优先级：
    //   1. electron-app/Contents/MacOS/AI Product Tool（electron-builder 独立打包产物）
    //   2. node_modules/electron/dist/Electron.app/Contents/MacOS/Electron（Tauri bundle 内嵌的 Electron）
    //   3. node_modules/.bin/electron（开发模式，需要 node 在 PATH 中）
    //   4. npx electron（最后的回退）
    let bundled_exe =
        exec_path.join("node_modules/electron/dist/Electron.app/Contents/MacOS/Electron");
    let macos_exe = exec_path.join("Contents/MacOS/AI Product Tool");
    // 整个 Electron.app 目录（含 Helper 进程与 Framework），递归清 provenance 的目标。
    let electron_app_dir = exec_path.join("node_modules/electron/dist/Electron.app");

    // 启动前自愈：对内层 Electron.app 做 codesign verify，失败则自动重签
    // 这层兜底逻辑保证即使 build-app.sh 漏了步骤，运行时仍能让 Electron 启动
    // 仅在 Tauri bundle 模式（bundled_exe 存在）下生效
    if bundled_exe.exists() && electron_app_dir.exists() {
        self_heal_electron_codesign(&electron_app_dir);
    }

    // 启动前自愈：开发模式下若 Electron 二进制未下载（node_modules/electron/dist/Electron.app 不存在），
    // 会落入 node_modules/.bin/electron 脚本，在子进程内现下载并打印 "Downloading Electron binary..."，
    // 导致首次 ping 健康检查（仅 5s）超时、自动登录 30s 超时、最终进程被强杀。
    // 这里在 spawn 之前同步（async）触发一次性的 install.js 下载，确保二进制就绪后再启动。
    // 已下载则直接跳过，零开销。
    if !electron_app_dir.exists() {
        let install_js = exec_path.join("node_modules/electron/install.js");
        log::warn!(
            "[Electron] 未检测到 Electron 二进制（{}），尝试自动下载...",
            electron_app_dir.display()
        );
        let output = Command::new("node")
            .arg(&install_js)
            .output()
            .await
            .map_err(|e| {
                anyhow!(
                    "[Electron] 无法执行 Electron 二进制下载命令（node 可能不在 PATH）：{}。\
                         请手动执行：cd {} && node node_modules/electron/install.js 下载后再试。",
                    e,
                    electron_app_path
                )
            })?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(anyhow!(
                    "[Electron] Electron 二进制下载失败（node 可能不在 PATH 或网络不可达）。\
                     请手动执行：cd {} && node node_modules/electron/install.js  下载后再试。\nstderr: {}",
                    electron_app_path,
                    stderr
                ));
        }
        log::info!("[Electron] Electron 二进制下载完成");
    }

    let cmd = if macos_exe.exists() {
        // 独立打包的 Electron .app
        log::info!(
            "[Electron] 独立打包模式，使用二进制: {}",
            macos_exe.display()
        );
        strip_provenance(&macos_exe);
        Command::new(&macos_exe)
    } else if bundled_exe.exists() {
        // Tauri bundle 内嵌的 Electron（打包后 node_modules/.bin/electron 是 node 脚本不可用）
        log::info!(
            "[Electron] Tauri bundle 模式，使用内嵌 Electron: {}",
            bundled_exe.display()
        );
        // 递归清除整个 Electron.app 目录的 com.apple.provenance，
        // 确保 Helper / Framework 等子二进制也被清理（单清主二进制不够）。
        strip_provenance(&electron_app_dir);
        let mut c = Command::new(&bundled_exe);
        c.arg(exec_path).current_dir(exec_path);
        c
    } else {
        // 开发模式
        let local_electron = exec_path.join("node_modules").join(".bin").join("electron");
        if local_electron.exists() {
            log::info!(
                "[Electron] 开发模式，使用本地 electron: {}",
                local_electron.display()
            );
            // 开发模式下同样递归清整个 Electron.app 目录的 provenance。
            strip_provenance(&electron_app_dir);
            let mut c = Command::new(&local_electron);
            c.arg(exec_path).current_dir(exec_path);
            c
        } else {
            log::info!("[Electron] 开发模式，回退到 npx");
            let mut c = Command::new("npx");
            c.arg("electron").arg(exec_path).current_dir(exec_path);
            c
        }
    };
    Ok(cmd)
}

/// 出站策略：默认强制直连，绝不跟随系统代理。
///
/// 2026-11-11 起项目统一「不走任何代理」。关键点：**Chromium 在 macOS 上默认就会**
/// 读取系统代理（scutil / Clash 的 `127.0.0.1:7890`），所以仅「不传 `--proxy-server`」
/// 并不等于直连，必须显式 `--no-proxy-server`。
///
/// 这行 `--no-proxy-server` 历史上曾导致 `ozon.maozierp.com` 白屏（当时项目为修白屏
/// 改成自动探测系统代理）。因此保留一个**默认关闭的显式回滚开关**：设置
/// `OZON_PROXY_URL`（或 `app_config.ozon.proxy_url`）才注入 `--proxy-server`，
/// 用于「直连下 Ozon 网页不可达」时无需改代码即可恢复。
///
/// 未设置开关时，Electron 渲染进程、主进程 `net.request`、插件请求全部直连；
/// Rust 侧所有出站链路由 `crate::egress` 保证直连。
pub(super) fn apply_proxy_args(cmd: &mut Command) {
    match crate::config::proxy_url() {
        Some(p) => {
            log::warn!(
                "[Electron] 回滚开关已启用：使用显式代理 {}（默认策略应为强制直连）",
                p
            );
            cmd.arg(format!("--proxy-server={}", p));
            cmd.arg(format!("--proxy-bypass-list={}", DOMESTIC_BYPASS_LIST));
        }
        None => {
            log::info!("[Electron] 出站策略=强制直连（--no-proxy-server，不跟随系统代理）");
            cmd.arg("--no-proxy-server");
        }
    }
}

/// 配置 stdio 管道、启动子进程，并在启动 500ms 后确认它没有立即退出。
pub(super) async fn spawn_and_verify(cmd: &mut Command, electron_app_path: &str) -> Result<Child> {
    // 父进程若是从另一个 Electron 应用的 shell 派生（如在 WorkBuddy 终端里跑
    // backfill-follow 等 CLI），会继承 ELECTRON_RUN_AS_NODE=1 / NODE_OPTIONS，
    // 导致子 Electron 以纯 Node 模式启动：`require('electron').app` 为 undefined，
    // 报 "Cannot read properties of undefined (reading 'whenReady')"。
    // 这里无条件剥离，对正常打包环境是 no-op。
    cmd.env_remove("ELECTRON_RUN_AS_NODE");
    cmd.env_remove("NODE_OPTIONS");

    // 配置 stdio 管道
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped()); // 捕获 stderr 以便诊断启动失败原因

    // 启动子进程
    let mut child = cmd.spawn().map_err(|e| {
        anyhow!(
            "启动 Electron 应用失败: {}。请确保已安装 Electron 或打包应用。",
            e
        )
    })?;

    // 启动后短暂等待，检查子进程是否立即退出（provenance 隔离、缺少依赖等）
    tokio::time::sleep(Duration::from_millis(500)).await;
    match child.try_wait() {
        Ok(Some(status)) => {
            // 启动失败：读取 stderr 尾部（最多 2KB）以便区分 SIGKILL 与 JS 报错。
            let stderr_tail = read_child_stderr_tail(&mut child, 2048).await;
            // status.signal() 仅 Unix 平台可用；非 Unix（如 Windows）用 None 兜底，
            // 避免 server crate 在非 unix 目标上因 ExitStatusExt 不在作用域而编译失败。
            #[cfg(unix)]
            let exit_signal = status.signal();
            #[cfg(not(unix))]
            let exit_signal: Option<i32> = None;
            return Err(anyhow!(
                "Electron 子进程启动后立即退出（退出码: {:?}, 信号: {:?}）。\
                     启动路径: {}\n\nstderr 尾部:\n{}\n\n\
                     可能原因：\n\
                     1. com.apple.provenance 未清除（macOS Sonoma+ 会 SIGKILL 带此属性的子进程）\n\
                     2. 缺少 Electron.app 的 Helper 进程或 Framework\n\
                     3. 启动参数 / 路径 / 当前目录不对\n\
                     4. --stdio 模式下 Electron 主进程未正确启动",
                status.code(),
                exit_signal,
                electron_app_path,
                stderr_tail
            ));
        }
        Ok(None) => {
            log::info!("[Electron] 子进程存活，PID: {:?}", child.id());
        }
        Err(e) => {
            log::warn!("[Electron] 检查子进程状态失败: {}", e);
        }
    }
    Ok(child)
}

/// 后台读取 Electron 的 stderr，过滤 Chromium 每次启动必刷的 WebRTC/STUN 噪音后落日志。
pub(super) fn spawn_stderr_drain(stderr: tokio::process::ChildStderr) {
    tokio::spawn(async move {
        tokio::spawn(async move {
            let mut lines = BufReader::new(stderr).lines();
            // Chromium 每次启动都会做一轮 WebRTC ICE 探测，把内置 STUN 列表逐个
            // 解析一遍。本机没有对应 DNS/UDP 出口时一刷就是几百行
            // （`socket_manager.cc` / `stun_port.cc`），既淹掉真正的业务日志，
            // 又让日志文件几分钟就涨到几十 MB。这类行与采集无关，直接聚合计数。
            let mut noise_count: u64 = 0;
            let mut last_flush = std::time::Instant::now();
            loop {
                match lines.next_line().await {
                    Ok(Some(line)) => {
                        if is_webrtc_noise(&line) {
                            noise_count += 1;
                            // 最多 60s 汇总一次，避免噪音行本身又变成噪音
                            if last_flush.elapsed() >= Duration::from_secs(60) {
                                log::warn!(
                                        "[Electron][stderr] 已忽略 {} 条 WebRTC/STUN 网络噪音（本机无 STUN 出口，属预期）",
                                        noise_count
                                    );
                                noise_count = 0;
                                last_flush = std::time::Instant::now();
                            }
                            continue;
                        }
                        log::warn!("[Electron][stderr] {}", line);
                    }
                    Ok(None) => {
                        if noise_count > 0 {
                            log::warn!(
                                    "[Electron][stderr] 已忽略 {} 条 WebRTC/STUN 网络噪音（本机无 STUN 出口，属预期）",
                                    noise_count
                                );
                        }
                        log::info!("[Electron] stderr 读取结束");
                        break;
                    }
                    Err(e) => {
                        log::warn!("[Electron] stderr 读取失败: {}", e);
                        break;
                    }
                }
            }
        });
    });
}

/// 后台读取 stdout 的 JSON-RPC 响应，按 id 唤醒对应的等待方；通道关闭时统一唤醒全部等待方。
pub(super) fn spawn_stdout_reader(
    stdout_reader: BufReader<tokio::process::ChildStdout>,
    pending: Arc<Mutex<HashMap<u64, oneshot::Sender<Result<Value>>>>>,
    shutdown_intent: &'static AtomicBool,
    pid: u32,
    batch_id: u64,
) {
    // 启动后台任务读取 stdout 并分发响应。
    let pending_clone = pending.clone();
    tokio::spawn(async move {
        let mut lines = stdout_reader.lines();
        let close_reason = loop {
            let line = match lines.next_line().await {
                Ok(Some(line)) => line,
                Ok(None) => break "stdout EOF（子进程可能已退出）".to_string(),
                Err(e) => break format!("stdout 读取失败: {}", e),
            };
            if line.trim().is_empty() {
                continue;
            }
            if line.len() > MAX_RPC_LINE_LEN {
                log::warn!(
                    "[Electron] RPC 响应单行长度 {} 超过阈值 {}，丢弃以防栈溢出",
                    line.len(),
                    MAX_RPC_LINE_LEN
                );
                continue;
            }
            match safe_parse_json(&line) {
                Ok(resp) => {
                    let id = resp.get("id").and_then(|v| v.as_u64()).unwrap_or(0);
                    let result = if let Some(err) = resp.get("error") {
                        Err(anyhow!("Electron RPC 错误: {}", err))
                    } else {
                        let result_val = resp.get("result").cloned().unwrap_or(Value::Null);
                        if let Some(err) = result_val.get("error").and_then(|v| v.as_str()) {
                            Err(anyhow!("Electron 方法执行失败: {}", err))
                        } else {
                            Ok(result_val)
                        }
                    };
                    let mut pending = pending_clone.lock().await;
                    if let Some(tx) = pending.remove(&id) {
                        let _ = tx.send(result);
                    }
                }
                Err(e) => {
                    log::warn!("[Electron] 安全解析 JSON-RPC 响应失败: {} (line 长度: {}, 前 200 字符: {})", e, line.len(), &line[..line.len().min(200)]);
                }
            }
        };
        // 主动 kill() 会先把 shutdown_intent 置 true：此时 stdout EOF 是预期内的正常关闭，
        // 不再无条件落 ERROR（历史上 42 次窗口重建全被误报成「RPC 通道关闭」）。
        let intent = if shutdown_intent.load(Ordering::SeqCst) {
            "graceful"
        } else {
            "unexpected"
        };
        let mut pending = pending_clone.lock().await;
        let pending_left = pending.len();
        if intent == "graceful" {
            log::info!(
                "event=electron_exit intent=graceful exit_code=0 pending={} pid={} batch_id={} RPC通道关闭: {}",
                pending_left, pid, batch_id, close_reason
            );
        } else {
            // 通道层拿不到子进程真实退出码（由 mod.rs child_wait 分支用 status.code() 补齐），
            // 这里只落 WARN，确保注入 kill -9 时全局恰好只有 1 条 ERROR。
            log::warn!(
                "event=electron_exit intent=unexpected exit_code=na pending={} pid={} batch_id={} RPC通道关闭: {}",
                pending_left, pid, batch_id, close_reason
            );
        }
        for (_, tx) in pending.drain() {
            let _ = tx.send(Err(anyhow!("Electron RPC 通道关闭: {}", close_reason)));
        }
    });
}
