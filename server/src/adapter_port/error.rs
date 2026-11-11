//! 外部适配器层统一错误类型（与 `persistence::error::PersistenceError` 分层）。
//!
//! 端口方法对外的返回形态仍为既有的 `Value` / `anyhow::Result`（行为等价），
//! `AdapterError` 仅在适配器内部使用，并在端口边界映射回 `Value` / `{ ok: false }` 形态。
//!
//! M6 的薄包装适配器直接委托现有模块函数（其返回形态已是 `Value` / `anyhow::Result`），
//! 故无需在边界强制转换；`AdapterError` 作为分层错误类型保留，供后续富适配器使用。
//!
//! 手写 `Display` / `Error`（与 M4 `PersistenceError` 一致，不引入 `thiserror` 新依赖）。
#[derive(Debug)]
pub enum AdapterError {
    /// reqwest 网络/状态码错误。
    Http(String),
    /// 凭证缺失 / 认证失败（如未配置 LLM Key、Ozon Client-Id）。
    Auth(String),
    /// 配置读取失败（如 plugin_path 缺失）。
    Config(String),
    /// 浏览器驱动错误（maozi 登录，现经 Electron 驱动）。
    Browser(String),
    /// spawn_blocking JoinError（如未来同步适配用得到）。
    Join(String),
    /// 其他错误。
    Other(String),
}

impl std::fmt::Display for AdapterError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            AdapterError::Http(s) => write!(f, "HTTP 错误: {s}"),
            AdapterError::Auth(s) => write!(f, "认证错误: {s}"),
            AdapterError::Config(s) => write!(f, "配置错误: {s}"),
            AdapterError::Browser(s) => write!(f, "浏览器驱动错误: {s}"),
            AdapterError::Join(s) => write!(f, "任务错误: {s}"),
            AdapterError::Other(s) => write!(f, "{s}"),
        }
    }
}

impl std::error::Error for AdapterError {}

impl From<reqwest::Error> for AdapterError {
    fn from(e: reqwest::Error) -> Self {
        AdapterError::Http(e.to_string())
    }
}

impl From<anyhow::Error> for AdapterError {
    fn from(e: anyhow::Error) -> Self {
        AdapterError::Other(e.to_string())
    }
}
