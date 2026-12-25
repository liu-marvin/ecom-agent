//! 统一出站策略：默认全链路直连，绝不跟随系统代理 / 环境变量代理。
//!
//! ## 为什么需要这个模块（2026-11-11）
//!
//! Ozon 店铺出现「账号可疑活动」限制，平台客服把「代理有误」列为可疑活动示例。
//! 全仓复核发现项目此前存在三套互相分叉的出口：
//!   - Electron / Chromium：无显式配置时自动 `scutil --proxy` 探测系统代理并注入
//!     `--proxy-server`（→ `127.0.0.1:7890`，随宿主开关 / VPN 节点切换而跳变）；
//!   - 3 处 reqwest 链路：显式 `.no_proxy()` 直连住宅 IP；
//!   - 其余 20+ 处 `reqwest::Client::new()`：`Cargo.toml` 虽关闭了 `system-proxy` /
//!     `macos-system-configuration`（不再读 scutil / 注册表），但 `hyper-util` 的
//!     `Matcher::from_system()` **无条件先调 `from_env()`**，仍会读 `HTTP_PROXY` /
//!     `HTTPS_PROXY` / `ALL_PROXY` / `NO_PROXY`（含小写变体）。
//!
//! 因此「不走任何代理」必须同时做到两件事：
//!   1. 进程入口清除所有代理类环境变量（本模块 `enforce_direct_egress()`）；
//!   2. Electron 显式 `--no-proxy-server` —— Chromium 在 macOS 上**默认就会**读系统
//!      代理，仅「不传 `--proxy-server`」并不等于直连（见 `electron_driver::launch`）。
//!
//! ## 唯一例外（默认关闭的回滚开关）
//!
//! `OZON_PROXY_URL`（或 `app_config.ozon.proxy_url`）显式设置时，Electron 与
//! composer / 属性字典链路会恢复走该代理，用于「直连下 Ozon 网页不可达 / 毛子 ERP
//! 白屏」时无需改代码即可回滚。该变量**不在清理列表中**。未设置时全链路直连，
//! 与 `docs/OVERVIEW.md:27`「Seller API 与 composer 采集只在住宅 IP 下真连通」一致。

/// reqwest / curl 会自动读取的代理环境变量（大小写两种写法）。
///
/// `NO_PROXY` 也一并清除：它本身不是出口，但保留它没有意义，
/// 且会让「是否曾被外部注入代理」的判断变得不透明。
pub const PROXY_ENV_VARS: [&str; 8] = [
    "HTTP_PROXY",
    "HTTPS_PROXY",
    "ALL_PROXY",
    "NO_PROXY",
    "http_proxy",
    "https_proxy",
    "all_proxy",
    "no_proxy",
];

/// 在进程入口清除所有代理类环境变量，让所有未显式声明代理的 HTTP client
/// 变成无条件直连。
///
/// **调用时机**：必须在任何 HTTP client 创建之前、且在任何子线程 / tokio runtime
/// 启动之前调用（`main()` 第一行）。`std::env::remove_var` 在多线程环境下存在数据
/// 竞争风险；本函数只在进程入口单线程阶段执行一次，幂等可重入。
///
/// 注意：edtion 2021 下 `remove_var` 是 safe 的；若将来升级到 edition 2024，
/// 需要包一层 `unsafe` 并重新评估线程模型。
pub fn enforce_direct_egress() {
    let mut removed: Vec<&str> = Vec::new();
    for key in PROXY_ENV_VARS {
        if std::env::var_os(key).is_some() {
            std::env::remove_var(key);
            removed.push(key);
        }
    }
    let summary = if removed.is_empty() {
        "(none)".to_string()
    } else {
        removed.join(",")
    };
    eprintln!(
        "[egress] 出站策略=强制直连（不走任何系统代理/环境变量代理）; 已清除: {}",
        summary
    );
}

/// 构建一个**无条件直连**的 reqwest client。
///
/// 替换所有 `reqwest::Client::new()` 点位：即使外部注入了代理环境变量，
/// `.no_proxy()` 也会把 `auto_sys_proxy` 置为 false，彻底屏蔽自动探测。
pub fn direct_client() -> reqwest::Client {
    direct_builder()
        .build()
        .expect("构建直连 HTTP client 失败（无额外配置的 builder 不应失败）")
}

/// 构建一个默认 `.no_proxy()` 的 `ClientBuilder`，允许调用方继续叠加
/// timeout / cookie jar / redirect 等配置。
///
/// 语义提醒：若随后再调用 `.proxy(...)`，reqwest 会以显式代理覆盖直连设置
/// （这正是 `OZON_PROXY_URL` 回滚开关的工作方式）。
pub fn direct_builder() -> reqwest::ClientBuilder {
    reqwest::Client::builder().no_proxy()
}
