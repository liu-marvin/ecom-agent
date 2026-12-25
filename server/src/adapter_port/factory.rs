//! 工厂：按 `config` 注入外部服务适配器（唯一分派来源）。
//!
//! - `build_ozon` / `build_exchange`：单一实现（无 provider 维度）。
//! - `build_ai`：AI 能力（文本 / 图像）。P1 起不再按 provider 分派到两套适配器，
//!   而是统一委托 [`crate::ai::AiModule`]——厂商差异下沉为 `ProviderConfig` 参数。
//! - `build_image_host`：图床适配器。
//!
//! 与 M5 `collector_port::factory` 对称：全仓唯一读取配置并选择适配器的地方，消除散落的配置读取。
use std::sync::Arc;

use serde_json::Value;

use crate::adapter_port::adapters::ecb_rate::EcbRateAdapter;
use crate::adapter_port::adapters::imgbb_image_host_adapter::ImgbbAdapter;
use crate::adapter_port::adapters::object_store_image_host_adapter::ObjectStoreAdapter;
use crate::adapter_port::adapters::ozon_api::OzonApiAdapter;
use crate::adapter_port::{AiPort, ExchangePort, ImageHostPort, OzonPort};
use crate::ai::AiModule;

/// 构建 Ozon Seller API 适配器（单一实现）。
pub fn build_ozon() -> Box<dyn OzonPort> {
    Box::new(OzonApiAdapter::default())
}

/// 构建汇率适配器（单一实现，内部保留全局缓存）。
pub fn build_exchange() -> Box<dyn ExchangePort> {
    Box::new(EcbRateAdapter)
}

/// 构建 AI 适配器。
///
/// 配置字段：provider / api_key / base_url / model / text_model / image_model
/// （键名与优先级与 P1 前逐字对齐，存量配置零改动）。
/// `ai_optimize_text` 使用 `llm` 配置；`ai_edit_image` 使用 `image_provider` 配置。
///
/// **P1 变更**：返回的不再是 `OpenAiAdapter` / `DeepSeekTextAdapter`（已删除），
/// 而是 [`AiModule`]——它复用进程级单例 `reqwest::Client`，因此本函数的 6 处调用点
/// 不再各自新建连接池。函数签名与返回类型 `Arc<dyn AiPort>` 保持不变。
pub fn build_ai(config: &Value) -> Arc<dyn AiPort> {
    AiModule::port_from_legacy(config)
}

/// 构建图床适配器。
///
/// **P4 变更**：主用对象存储（S3 / OSS / COS），未配置时回落 ImgBB。
///
/// 配置字段：
/// - `put_url_template`：含 `{key}` 占位符的预签名 PUT 地址 —— 配置齐备即启用对象存储；
/// - `public_url_template`：含 `{key}` 的公开读地址（可选，缺省复用 put 模板）；
/// - `api_key`：ImgBB 密钥（回落通道）。
///
/// 之所以用「预签名 URL 模板」而非 SigV4，是因为 P4 铁律禁止引入新依赖
/// （SigV4 需 `hmac` / `sha2`）。详见
/// [`crate::adapter_port::adapters::object_store_image_host_adapter`]。
pub fn build_image_host(config: &Value) -> Arc<dyn ImageHostPort> {
    let put_tpl = config["put_url_template"].as_str().unwrap_or("");
    if ObjectStoreAdapter::is_configured(put_tpl) {
        let public_tpl = config["public_url_template"]
            .as_str()
            .unwrap_or("")
            .to_string();
        return Arc::new(ObjectStoreAdapter::new(put_tpl.to_string(), public_tpl));
    }
    let api_key = config["api_key"].as_str().unwrap_or("").to_string();
    Arc::new(ImgbbAdapter::new(api_key))
}
