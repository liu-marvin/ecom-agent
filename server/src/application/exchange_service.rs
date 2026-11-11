//! 汇率用例服务：薄包装 `exchange` 模块。
//! 主要用于业务层聚合；`main.rs` 直接调用 `core::exchange::*` 模块函数，本服务供应用层复用。
use crate::adapter_port::factory;
use serde_json::Value;

pub struct ExchangeService;

impl ExchangeService {
    pub fn rate_info() -> Value {
        factory::build_exchange().rate_info()
    }

    pub async fn refresh() -> Value {
        factory::build_exchange().refresh_rate().await
    }
}
