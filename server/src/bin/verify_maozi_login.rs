//! 临时验证脚本（Electron 等价性）：启动 Electron 并尝试毛子 ERP 自动登录（含自动滑块拖动）。
//! 运行后无论成败都会关闭 Electron 进程。
//! 用法：cargo run --bin verify-maozi-login
//!
//! 本脚本仅用于 Phase 1 的"驱动切换"等价性验证 —— 把原先的浏览器登录
//! 改造为走 ElectronDriver::maozi_login（CDP 实现已删除，现仅 Electron 路径）。
use ai_tool_core::config;
use ai_tool_core::electron_driver::ElectronDriver;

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

    let (phone, password) = match config::maozi_credentials() {
        Some(c) => c,
        None => {
            eprintln!("[验证] 未配置毛子ERP账号密码（ozon.maozi_phone / ozon.maozi_password）");
            std::process::exit(1);
        }
    };
    println!(
        "[验证] 账号: {}****{}",
        &phone[..3],
        &phone[phone.len() - 4..]
    );

    // 启动 Electron 应用（stdio_mode=false：显示窗口，便于观察登录/滑块过程）。
    let driver = match ElectronDriver::launch(&app_path, false).await {
        Ok(d) => d,
        Err(e) => {
            eprintln!("[验证] 启动 Electron 失败: {}", e);
            std::process::exit(1);
        }
    };

    println!("[验证] 正在尝试毛子 ERP 自动登录...");
    // 调 ElectronDriver 的毛子登录（max_wait 单位秒，参照 electron_collector.rs 的 60s）。
    let result = match driver.maozi_login(&phone, &password, 60u64).await {
        Ok(v) => v,
        Err(e) => {
            eprintln!("[验证] 登录失败（RPC 错误）: {}", e);
            let _ = driver.kill().await;
            std::process::exit(1);
        }
    };

    // 解析返回结果（结构对齐 electron_collector.rs 中 maozi_login 的返回值）。
    let success = result
        .get("success")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let already = result
        .get("alreadyLoggedIn")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let elapsed = result.get("elapsed").and_then(|v| v.as_u64()).unwrap_or(0);

    if success {
        if already {
            println!(
                "[验证] 登录成功（检测到已登录态，跳过登录流程），耗时 {}s",
                elapsed
            );
        } else {
            println!("[验证] 登录成功，耗时 {}s", elapsed);
        }
    } else {
        let err_msg = result
            .get("error")
            .and_then(|v| v.as_str())
            .unwrap_or("未知错误");
        println!("[验证] 登录返回未成功: {}", err_msg);
    }

    let _ = driver.kill().await;
    println!("[验证] Electron 已关闭");
    Ok(())
}
