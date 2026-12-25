//! 汇率端口（sync 读缓存 + async 刷新，匹配 `exchange` 模块现状）。
//!
//! `current_rate`/`rate_info`/`rub_to_cny` 为 sync（仅读 `Mutex` 全局缓存，不触网）；
//! `refresh_rate`/`ensure_rate` 为 async（触网请求外部 API，不阻塞 worker）。
//! 返回形态保留既有 `f64`/`Value`（与 `exchange::*` 一致）。
use serde_json::Value;

#[async_trait::async_trait]
pub trait ExchangePort: Send + Sync {
    /// 同步读取当前缓存汇率（不触网）。委托 `crate::exchange::current_rate`。
    fn current_rate(&self) -> f64;

    /// 当前汇率信息（用于前端展示，sync 读缓存）。委托 `crate::exchange::rate_info`。
    fn rate_info(&self) -> Value;

    /// 异步刷新汇率（触网）。委托 `crate::exchange::refresh_rate`。
    async fn refresh_rate(&self) -> Value;

    /// 确保汇率可用：缓存为 0 时尝试刷新一次（async）。委托 `crate::exchange::ensure_rate`。
    async fn ensure_rate(&self) -> f64;

    /// 卢布按当前汇率换算人民币（sync）。委托 `crate::exchange::rub_to_cny`（当前无调用方）。
    fn rub_to_cny(&self, rub: f64) -> f64;
}
