//! 外部服务适配层（M6）：把 `ozon`/`llm`/`exchange` 三个外部集成抽取为
//! 「端口（port）+ 适配器（adapter）+ 工厂（factory）」的依赖倒置层。
//!
//! 端口 trait：
//! - [`OzonPort`]：Ozon Seller API 上架/佣金接口。
//! - [`AiPort`]：AI 文本优化 / 图片生成（L3 业务服务的稳定边界）。
//! - [`ExchangePort`]：汇率获取（sync 读缓存 + async 刷新）。
//! - [`ImageHostPort`]：图床上传。
//!
//! 适配器：
//! - `OzonApiAdapter`（单一实现）
//! - `EcbRateAdapter`（单一实现，内部复用全局缓存）
//! - `ImgbbAdapter`（单一实现）
//!
//! **P1（AI 抽象收敛）变更**：原 `LlmPort` 链路（`llm_port` + `DeepSeekAdapter` +
//! `QwenAdapter` + `crate::llm`）是一套「假多供应商」——两个适配器都委托同一个
//! `llm::llm_optimize`，与 `AiPort` 路径完全重复。P1 已整体删除，`/api/llm/optimize`
//! 改由 `AiService::optimize_text` 承接。`AiPort` 的**实现**亦统一迁至
//! [`crate::ai::AiModule`]，原 `OpenAiAdapter` / `DeepSeekTextAdapter` 一并删除。
//!
//! 工厂 [`factory`] 按 `config` 注入适配器（唯一分派来源）；application 服务只依赖端口 trait，
//! 不依赖具体适配器实现。详见 `docs/refactor_m6_design.md`。
pub mod adapters;
pub mod ai_port;
pub mod error;
pub mod exchange_port;
pub mod factory;
pub mod image_host_port;
pub mod ozon_port;

// 便捷重导出：application 层 `use crate::adapter_port::{OzonPort, ...}` 即可。
pub use ai_port::{AiError, AiPort, ImageEditRequest, TextOptimizeRequest};
pub use error::AdapterError;
pub use exchange_port::ExchangePort;
pub use factory::{build_ai, build_exchange, build_image_host, build_ozon};
pub use image_host_port::{ImageHostError, ImageHostPort};
pub use ozon_port::OzonPort;
