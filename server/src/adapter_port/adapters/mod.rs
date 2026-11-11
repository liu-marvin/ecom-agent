//! M6 外部服务适配器实现。
//!
//! P1（AI 抽象收敛）后，AI 相关适配器（`deepseek` / `qwen` / `deepseek_text_adapter` /
//! `openai_ai_adapter`）已全部删除，其协议实现统一收敛到 `crate::ai::provider`。
//! 本目录仅保留非 AI 的外部集成。
pub mod ecb_rate;
pub mod imgbb_image_host_adapter;
pub mod object_store_image_host_adapter;
pub mod ozon_api;
