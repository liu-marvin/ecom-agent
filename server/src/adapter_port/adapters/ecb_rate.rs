//! 汇率适配器：薄包装，委托 `crate::exchange` 现有函数（含全局缓存）。
use crate::adapter_port::exchange_port::ExchangePort;
use crate::exchange;
use serde_json::Value;

/// 无状态 unit struct；实际缓存由 `exchange` 模块的 `OnceLock<Mutex<CachedRate>>` 持有。
pub struct EcbRateAdapter;

#[async_trait::async_trait]
impl ExchangePort for EcbRateAdapter {
    fn current_rate(&self) -> f64 {
        exchange::current_rate()
    }

    fn rate_info(&self) -> Value {
        exchange::rate_info()
    }

    async fn refresh_rate(&self) -> Value {
        exchange::refresh_rate().await
    }

    async fn ensure_rate(&self) -> f64 {
        exchange::ensure_rate().await
    }

    fn rub_to_cny(&self, rub: f64) -> f64 {
        exchange::rub_to_cny(rub)
    }
}
