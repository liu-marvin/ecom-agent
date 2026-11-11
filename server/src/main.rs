//! Axum REST 服务启动与装配（M1：路由注册与 handler 已收口至 `api` 模块）。
//!
//! 本文件仅保留：CLI 参数解析、静态目录解析、双写日志、运行时装配与启动。
//! 路由注册与 handler 接线统一由 `ai_tool_core::api::register_routes` 收口，
//! 行为等价（路由 path / 响应形态不变）。
//!
//! 设计依据：docs/refactor_m1_design.md §1.1 / §3.1。
use ai_tool_core as core;
use axum::Router;
use tower_http::cors::{Any, CorsLayer};

/// 解析命令行参数（Tauri 打包后通过 CLI 传入资源路径）。
/// 支持：--electron-app-path <path> --maozi-plugin-path <path> --data-dir <path> --frontend-dist <path>
fn parse_cli_args() {
    let args: Vec<String> = std::env::args().collect();
    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--electron-app-path" => {
                if i + 1 < args.len() {
                    std::env::set_var("ELECTRON_APP_PATH", &args[i + 1]);
                    log::info!("[CLI] electron-app-path = {}", args[i + 1]);
                    i += 2;
                    continue;
                }
            }
            "--maozi-plugin-path" => {
                if i + 1 < args.len() {
                    std::env::set_var("MAOZI_PLUGIN_PATH", &args[i + 1]);
                    log::info!("[CLI] maozi-plugin-path = {}", args[i + 1]);
                    i += 2;
                    continue;
                }
            }
            "--data-dir" => {
                if i + 1 < args.len() {
                    std::env::set_var("DATA_DIR", &args[i + 1]);
                    log::info!("[CLI] data-dir = {}", args[i + 1]);
                    i += 2;
                    continue;
                }
            }
            "--frontend-dist" => {
                if i + 1 < args.len() {
                    std::env::set_var("FRONTEND_DIST", &args[i + 1]);
                    log::info!("[CLI] frontend-dist = {}", args[i + 1]);
                    i += 2;
                    continue;
                }
            }
            _ => {}
        }
        i += 1;
    }
}

/// 双写日志：同时输出到 stdout（launchd 启动下通常会被丢弃）和 /tmp 文件，
/// 以便诊断 stack overflow / 崩溃（打包后 stdout 不可见，过去多次无法定位根因）。
struct DualLogger {
    file: std::sync::Mutex<std::fs::File>,
    level: log::LevelFilter,
}
impl log::Log for DualLogger {
    fn enabled(&self, metadata: &log::Metadata) -> bool {
        metadata.level() <= self.level
    }
    fn log(&self, record: &log::Record) {
        if !self.enabled(record.metadata()) {
            return;
        }
        let line = format!("[{}] {}", record.level(), record.args());
        let _ = std::println!("{}", line);
        if let Ok(mut f) = self.file.lock() {
            let _ = std::io::Write::write_all(&mut *f, format!("{}\n", line).as_bytes());
        }
    }
    fn flush(&self) {}
}

fn main() {
    // ★ 2026-11-11 出站策略：程序运行期间一律不走任何代理。
    // 必须在最早期、单线程阶段清除代理环境变量——Cargo.toml 关闭 system-proxy 只能
    // 挡住 macOS scutil 层，hyper-util::Matcher::from_system() 仍会无条件读
    // HTTP_PROXY / HTTPS_PROXY / ALL_PROXY。清理后所有未显式声明代理的 client 恒直连。
    // 唯一例外是默认关闭的回滚开关 OZON_PROXY_URL，不在清理列表内。
    core::egress::enforce_direct_egress();

    // 日志落盘到 /tmp/ai-product-tool-rust.log（覆盖模式，每次启动清空），
    // 同时保留 stdout 输出（开发/终端环境可见）。
    let log_path = "/tmp/ai-product-tool-rust.log";
    let log_file = std::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .open(log_path)
        .expect("无法创建 Rust 日志文件");
    let _ = log::set_boxed_logger(Box::new(DualLogger {
        file: std::sync::Mutex::new(log_file),
        level: log::LevelFilter::Debug,
    }));
    log::set_max_level(log::LevelFilter::Debug);
    // 注册 panic hook：打印 backtrace，帮助定位 stack overflow / 递归问题。
    std::panic::set_hook(Box::new(|info| {
        let backtrace = std::backtrace::Backtrace::capture();
        eprintln!("\n========== PANIC ==========");
        eprintln!("{:?}", info);
        log::error!("{:?}", info);
        eprintln!("\n---------- BACKTRACE ----------");
        eprintln!("{}", backtrace);
        log::error!("{}", backtrace);
        eprintln!("===========================\n");
    }));

    // 增大工作线程栈空间到 64MB，避免 Ozon 深层 JSON 解析/递归扫描时栈溢出。
    // 历史：16MB 仍溢出 → 32MB 仍溢出 → 64MB；同时配合 scan_detail 深度限制与
    // json_depth_estimate 前置过滤，确保极深/自引用 JSON 不会进入 serde_json 递归解析。
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(4)
        .thread_stack_size(128 * 1024 * 1024)
        .enable_all()
        .build()
        .expect("创建 Tokio Runtime 失败");
    runtime.block_on(async_main());
}

async fn async_main() {
    // 解析 CLI 参数（打包后 Tauri 传入资源路径）
    parse_cli_args();

    let cors = CorsLayer::new()
        .allow_origin(Any)
        .allow_methods(Any)
        .allow_headers(Any);
    // M1：路由注册与 handler 接线统一收口至 api 模块（行为等价）。
    let app = core::api::register_routes(Router::new()).layer(cors);

    // 启动自动补种：从 config.json 把缺失段一次性写入 app_config（幂等，
    // 不阻塞启动、忽略错误）。DATA_DIR 已由 parse_cli_args() 设置，db() 可安全初始化。
    let _ = tokio::task::spawn_blocking(|| {
        core::application::config_migration::seed_missing_from_file()
    })
    .await;

    // 启动补种：运行库类目表为空时，从随包只读 app.db 回填（Seller API 被关时
    // 24h 自动同步不可用，这是打包后分类数据唯一能自愈的路径）。必须在
    // spawn_category_sync() 之前完成，保证后台同步读到的是已补种的库。
    match tokio::task::spawn_blocking(|| {
        core::application::category_seed_service::seed_categories_if_empty()
    })
    .await
    {
        Ok(Ok(n)) => {
            if n > 0 {
                log::info!("[main] 类目启动补种完成：{} 行", n);
            }
        }
        Ok(Err(e)) => log::warn!("[main] 类目启动补种失败（不阻塞启动）: {}", e),
        Err(e) => log::warn!("[main] 类目启动补种任务异常（不阻塞启动）: {}", e),
    }

    // P1：启动 Ozon 类目树后台同步任务（幂等 + 容错，不阻塞启动）。
    core::spawn_category_sync();

    // Ozon 上架后反馈回写：状态/内容评级/价格指数/分仓库存，每 6h 一轮。
    core::spawn_feedback_sync();

    // 进程守护：服务重启后自动恢复上次仍为 running 的采集任务（从检查点续采）。
    tokio::spawn(async {
        let recovered = core::application::collection_orchestrator::CollectionOrchestrator::recover_interrupted().await;
        if recovered > 0 {
            log::warn!("[守护] 已自动恢复 {} 个中断的采集任务", recovered);
        }
    });

    // 启动时刷新一次汇率，之后每小时自动刷新
    tokio::spawn(async {
        core::exchange::refresh_rate().await;
        loop {
            tokio::time::sleep(std::time::Duration::from_secs(3600)).await;
            core::exchange::refresh_rate().await;
        }
    });

    let listener = match tokio::net::TcpListener::bind("127.0.0.1:8000").await {
        Ok(l) => l,
        Err(e) => {
            eprintln!(" 无法绑定端口 8000: {}", e);
            eprintln!("   可能已有其他实例在运行，请执行:");
            eprintln!("   lsof -ti:8000 | xargs kill -9");
            std::process::exit(1);
        }
    };
    println!("AI 选品工具服务已启动: http://127.0.0.1:8000");
    axum::serve(listener, app).await.unwrap();
}
