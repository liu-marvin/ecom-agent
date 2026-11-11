//! 临时验证脚本（Electron 等价性）：启动 Electron 并打开 1688 SourceCollector 窗口再关闭，
//! 检查是否残留 Electron 进程。
//! 用法：cargo run --bin verify-source-collector
//!
//! 本脚本仅用于 Phase 1 的"驱动切换"等价性验证 —— 把原先的货源采集会话改造为
//! 走 ElectronDriver + ElectronSourceCollector（CDP 实现已于 Phase 2 从 source_collector.rs 删除）。
use ai_tool_core::collector_port::SourceCollector;
use ai_tool_core::config;
use ai_tool_core::electron_driver::ElectronDriver;
use ai_tool_core::electron_source_collector::ElectronSourceCollector;
use std::sync::Arc;
use std::time::Duration;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let _ = env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info"))
        .try_init();

    let app_path = match config::electron_app_path() {
        Some(p) => p,
        None => {
            eprintln!(
                "[验证] 未配置 electron_app_path（browser.electron_app_path），无法启动 Electron"
            );
            std::process::exit(1);
        }
    };
    println!("[验证] Electron 应用路径: {}", app_path);

    println!("[验证] 启动前属于本项目的临时 Electron 进程（应为空）:");
    list_temp_electron_processes();

    let cookie = "a=b; c=d"; // 空 cookie 不影响窗口生命周期测试
    println!("[验证] 正在启动 Electron 并打开 1688 SourceCollector...");

    // 启动 Electron 应用（stdio_mode=false：显示窗口，便于肉眼观察货源窗口是否存在）。
    let driver = match ElectronDriver::launch(&app_path, false).await {
        Ok(d) => d,
        Err(e) => {
            eprintln!("[验证] 启动 Electron 失败: {}", e);
            std::process::exit(1);
        }
    };
    // ElectronSourceCollector 需要 Arc<ElectronDriver> 句柄（与 factory.rs 的 "electron" 分支一致）。
    let driver_arc = Arc::new(driver);

    // 打开货源采集会话（注入 1688 cookie）。
    let mut collector = match ElectronSourceCollector::open(driver_arc.clone(), cookie).await {
        Ok(c) => {
            println!("[验证] ElectronSourceCollector 启动成功");
            c
        }
        Err(e) => {
            eprintln!("[验证] ElectronSourceCollector 启动失败: {}", e);
            // 启动失败也要清理已启动的 Electron 进程（driver_arc 离开作用域时 Drop 会 kill，这里显式收尾）。
            let d: &ElectronDriver = &driver_arc;
            let _ = d.kill().await;
            std::process::exit(1);
        }
    };

    println!("[验证] 启动后临时 Electron 进程（应看到 1 个主进程 + 若干 helper）:");
    list_temp_electron_processes();

    // 给用户/自动化测试留出观察窗口的时间
    println!("[验证] 等待 5 秒，可观察窗口是否存在...");
    tokio::time::sleep(Duration::from_secs(5)).await;

    println!("[验证] 正在关闭 ElectronSourceCollector...");
    collector.close().await;
    println!("[验证] ElectronSourceCollector.close() 已返回");

    // 彻底关闭 Electron 进程（关闭货源窗口后仍需 kill 整个 Electron 应用）。
    {
        let d: &ElectronDriver = &driver_arc;
        let _ = d.kill().await;
    }

    // 再等待进程退出
    println!("[验证] 等待 3 秒让 Electron 进程退出...");
    tokio::time::sleep(Duration::from_secs(3)).await;

    println!("[验证] 关闭后临时 Electron 进程（应为空）:");
    list_temp_electron_processes();

    println!("[验证] 完成。若关闭后仍有 Electron 进程，说明窗口/进程残留。");
    Ok(())
}

/// 只列出命令行包含 Electron / "AI Product Tool" 的进程，
/// 避免与用户日常 Chrome 进程混淆。
fn list_temp_electron_processes() {
    let out = std::process::Command::new("ps")
        .args(["-eo", "pid,comm,args"])
        .output();
    match out {
        Ok(o) if o.status.success() => {
            let text = String::from_utf8_lossy(&o.stdout);
            let mut found = false;
            for line in text.lines() {
                let lower = line.to_lowercase();
                // Electron 子进程命令名通常为 Electron / "AI Product Tool" / 所在 .app 名称
                if lower.contains("electron") || lower.contains("ai product tool") {
                    println!("  {}", line);
                    found = true;
                }
            }
            if !found {
                println!("  [无 Electron 进程]");
            }
        }
        _ => {
            println!("  [无法获取进程列表]");
        }
    }
    println!();
}
