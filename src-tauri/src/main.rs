#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

/// 清除 macOS 的 com.apple.provenance 隔离属性（打包后 .app bundle 内二进制会被打上此标记，
/// 导致子进程无法启动 → 后端不运行 → 白屏）。
fn strip_provenance(path: &std::path::Path) {
    if !path.exists() {
        return;
    }
    let _ = Command::new("xattr")
        .args(["-d", "com.apple.provenance", &path.to_string_lossy()])
        .output();
    eprintln!("[Tauri] 已清除 provenance: {}", path.display());
}

/// 递归清除目录下所有文件的 com.apple.provenance 属性
fn strip_provenance_recursive(dir: &std::path::Path) {
    if !dir.is_dir() {
        return;
    }
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.flatten() {
            let p = entry.path();
            if p.is_dir() {
                strip_provenance_recursive(&p);
            } else {
                strip_provenance(&p);
            }
        }
    }
}

/// 获取可写的数据目录。
/// 打包后 .app bundle 内是只读的，需要将数据重定向到 ~/Library/Application Support/AI选品工具/
fn writable_data_dir(resource_data_dir: &std::path::Path) -> PathBuf {
    // 检查是否在 .app bundle 内（Resources 路径特征）
    let in_app_bundle = resource_data_dir
        .to_string_lossy()
        .contains("Contents/Resources");

    if in_app_bundle {
        // 重定向到用户目录下的可写位置
        let home = std::env::var("HOME").unwrap_or_else(|_| "/tmp".to_string());
        let app_data = PathBuf::from(home)
            .join("Library")
            .join("Application Support")
            .join("AI选品工具");
        if let Err(e) = fs::create_dir_all(&app_data) {
            eprintln!("[Tauri] 创建可写数据目录失败: {}", e);
        }

        // 仅在可写库不存在时复制：用户目录若残留旧库，重新打包不会覆盖，
        // 类目等种子数据可能永久缺失。后端启动时用 CATEGORY_SEED_DB 做空表补种兜底。
        let bundle_db = resource_data_dir.join("app.db");
        let writable_db = app_data.join("app.db");
        if !writable_db.exists() && bundle_db.exists() {
            match fs::copy(&bundle_db, &writable_db) {
                Ok(_) => eprintln!(
                    "[Tauri] 已从 bundle 复制数据库到: {}",
                    writable_db.display()
                ),
                Err(e) => eprintln!("[Tauri] 复制 app.db 失败（由后端补种兜底）: {}", e),
            }
        }

        // 同样复制 config.json（如果可写目录没有）
        let bundle_cfg = resource_data_dir.join("config.json");
        let writable_cfg = app_data.join("config.json");
        if !writable_cfg.exists() && bundle_cfg.exists() {
            if let Err(e) = fs::copy(&bundle_cfg, &writable_cfg) {
                eprintln!("[Tauri] 复制 config.json 失败: {}", e);
            }
        }

        // 复制 logistics.json 和 ozon_tariffs.json
        for fname in &["logistics.json", "ozon_tariffs.json"] {
            let src = resource_data_dir.join(fname);
            let dst = app_data.join(fname);
            if !dst.exists() && src.exists() {
                if let Err(e) = fs::copy(&src, &dst) {
                    eprintln!("[Tauri] 复制 {} 失败: {}", fname, e);
                }
            }
        }

        app_data
    } else {
        resource_data_dir.to_path_buf()
    }
}

/// 桌面端入口：启动本地 Rust 后端（axum 服务），Tauri 窗口通过
/// http://127.0.0.1:8000 访问其前端与 API。
/// Tauri 退出时自动杀掉后端进程，释放 8000 端口。
fn main() {
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|x| x.to_path_buf()))
        .unwrap_or_default();

    // 打包后：.app/Contents/Resources/resources/
    //   exe 位于 Contents/MacOS/ai-product-tool，需向上一级到 Contents/ 再进 Resources/
    // 开发模式：exe 同级目录
    let resource_dir = exe_dir
        .parent() // Contents/MacOS -> Contents
        .unwrap_or(&exe_dir)
        .join("Resources")
        .join("resources");
    let resource_dir = if resource_dir.exists() {
        resource_dir
    } else {
        exe_dir.clone()
    };

    let server_bin = resource_dir.join(if cfg!(windows) {
        "ai-tool-server.exe"
    } else {
        "ai-tool-server"
    });

    let electron_app_path = resource_dir.join("electron-app");

    // 保存后端 PID，退出时杀掉
    let backend_pid: Arc<AtomicU32> = Arc::new(AtomicU32::new(0));

    if server_bin.exists() {
        // 1. 杀掉占用 8000 端口的旧进程
        eprintln!("[Tauri] 清理端口 8000...");
        let _ = Command::new("sh")
            .args(["-c", "lsof -ti:8000 | xargs kill -9 2>/dev/null"])
            .output();
        thread::sleep(Duration::from_millis(500));

        // 2. 清除 com.apple.provenance 隔离属性（macOS 打包后自动添加，阻止子进程执行）
        eprintln!("[Tauri] 清除 provenance 隔离属性...");
        strip_provenance(&server_bin);
        // 同时清除数据库和配置文件的 provenance（SQLite 需要写入）
        let bundle_data_dir = resource_dir.join("data");
        strip_provenance_recursive(&bundle_data_dir);
        // 同时清除整个 electron-app 目录的 provenance + quarantine
        // （macOS 15 上有效，26 内核重贴删不掉但无害，运行时 electron_driver 会自愈）
        if electron_app_path.exists() {
            eprintln!("[Tauri] 清除 electron-app 隔离属性...");
            strip_provenance_recursive(&electron_app_path);
            let _ = Command::new("xattr")
                .args([
                    "-dr",
                    "com.apple.quarantine",
                    &electron_app_path.to_string_lossy(),
                ])
                .output();
        }

        // 3. 获取可写数据目录（.app bundle 内只读，需重定向到 ~/Library/Application Support/）
        let data_dir = writable_data_dir(&bundle_data_dir);
        eprintln!("[Tauri] 数据目录: {}", data_dir.display());

        // 4. 构建命令行参数
        let mut args = Vec::new();

        // 反向控制残留移除（决策 #1 / #3）：不再向子进程注入 --electron-app-path /
        // --maozi-plugin-path。后端改用 config（browser.driver / ozon.maozi_plugin_path）
        // 或内置默认路径自行决策，WebView 宿主（Tauri）不再反向控制 electron-app。
        // 保留其余启动参数（--data-dir / --frontend-dist 等）。

        args.push("--data-dir".to_string());
        args.push(data_dir.to_string_lossy().to_string());

        let frontend_dist = resource_dir.join("frontend").join("dist");
        if frontend_dist.exists() {
            args.push("--frontend-dist".to_string());
            args.push(frontend_dist.to_string_lossy().to_string());
        }

        eprintln!("[Tauri] 启动后端: {} {:?}", server_bin.display(), args);

        // 5. 启动后端
        let mut cmd = Command::new(&server_bin);
        cmd.args(&args).current_dir(&resource_dir);
        // ★ 2026-11-11：后端进程一律不走任何代理。Tauri 壳可能继承宿主的
        // HTTP_PROXY/HTTPS_PROXY/ALL_PROXY，而 reqwest 关闭 system-proxy 后仍会读
        // 这些环境变量。在进程启动边界一次性剥离，把「直连」变成代码保证。
        // 注意：不移除 OZON_PROXY_URL —— 它是默认关闭的显式回滚开关。
        for key in [
            "HTTP_PROXY",
            "HTTPS_PROXY",
            "ALL_PROXY",
            "NO_PROXY",
            "http_proxy",
            "https_proxy",
            "all_proxy",
            "no_proxy",
        ] {
            cmd.env_remove(key);
        }
        eprintln!("[Tauri] 后端出站策略: 强制直连（已剥离代理环境变量）");
        // 把随包只读库传给后端：运行库类目表为空时由后端启动补种，
        // 避免「用户目录残留旧空库 + Seller API 被关」导致分类永久为空。
        let seed_db = bundle_data_dir.join("app.db");
        if seed_db.exists() {
            cmd.env("CATEGORY_SEED_DB", &seed_db);
            eprintln!("[Tauri] 类目种子库: {}", seed_db.display());
        }
        match cmd.spawn() {
            Ok(child) => {
                let pid = child.id();
                backend_pid.store(pid, Ordering::SeqCst);
                eprintln!("[Tauri] 后端已启动，PID: {}", pid);
            }
            Err(e) => {
                eprintln!("[Tauri] 启动后端失败: {}", e);
            }
        }

        // 6. 等待后端就绪（最多 10 秒）
        eprintln!("[Tauri] 等待后端就绪...");
        let mut ready = false;
        for i in 1..=20 {
            thread::sleep(Duration::from_millis(500));
            if let Ok(output) = Command::new("curl")
                .args([
                    "-s",
                    "-o",
                    "/dev/null",
                    "-w",
                    "%{http_code}",
                    "http://127.0.0.1:8000/api/health",
                ])
                .output()
            {
                let code = String::from_utf8_lossy(&output.stdout);
                if code == "200" {
                    eprintln!("[Tauri] 后端就绪（第 {} 次检测）", i);
                    ready = true;
                    break;
                }
            }
        }

        if !ready {
            eprintln!("[Tauri] 后端启动超时，窗口将显示白屏");
        }
    } else {
        eprintln!(
            "未找到后端二进制：{}，请确保已执行打包脚本",
            server_bin.display()
        );
    }

    // 7. 启动 Tauri 窗口，退出时杀掉后端
    let pid_for_setup = backend_pid.clone();
    let pid_for_run = backend_pid.clone();
    tauri::Builder::default()
        .plugin(tauri_plugin_shell::init())
        .plugin(tauri_plugin_opener::init())
        .setup(move |_app| {
            let _ = pid_for_setup; // 持有引用，防止提前释放
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![])
        .build(tauri::generate_context!())
        .expect("error while building tauri application")
        .run(move |_app_handle, event| {
            match event {
                // 任务完成后保持后端服务常驻：用户关闭窗口（或任务结束触发关窗）不退出 app，
                // 后端 ai-tool-server 继续运行，可随时再跑下一个任务。
                tauri::RunEvent::ExitRequested { api, .. } => {
                    api.prevent_exit();
                }
                tauri::RunEvent::Exit => {
                    // 真正退出时（如后端收到退出指令）杀掉后端
                    let pid = pid_for_run.load(Ordering::SeqCst);
                    if pid > 0 {
                        eprintln!("[Tauri] 退出，杀掉后端 PID: {}", pid);
                        unsafe {
                            libc::kill(pid as i32, libc::SIGTERM);
                        }
                        // 等待进程退出
                        thread::sleep(Duration::from_millis(500));
                        // 强制杀掉
                        unsafe {
                            libc::kill(pid as i32, libc::SIGKILL);
                        }
                        // 也清理端口上可能残留的进程
                        let _ = Command::new("sh")
                            .args(["-c", "lsof -ti:8000 | xargs kill -9 2>/dev/null"])
                            .output();
                    }
                }
                _ => {}
            }
        });
}
