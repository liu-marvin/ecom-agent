//! 端口：`SourceCollector`（1688 货源采集）。
//!
//! 单一职责：用 Ozon 主图在 1688 图搜同款并抽取详情、关闭 1688 会话。
//! 等价于原 `source_collector::SourceCollectorTrait`（M5 将其提升/重命名进本端口，复用既有逻辑）。
use anyhow::Result;
use async_trait::async_trait;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

use crate::collector_port::types::{SourceFindResult, SourceProduct};

/// 1688 货源采集端口：图搜同款 / 详情抽取 / 关闭。
///
/// 等价于原 `SourceCollectorTrait`（search_and_extract_by_url / extract_detail / close）。
#[async_trait]
pub trait SourceCollector: Send + Sync {
    /// 用 Ozon 主图 URL 在 1688 图搜同款并抽取前 `top_x` 条（按相似度顺序）。
    ///
    /// `cancel` 为任务级取消信号，实现应在每次耗时操作前检查。
    /// 返回 `Vec<SourceFindResult>`，每个元素含失败原因（不吞 `None`）。
    async fn search_and_extract_by_url(
        &self,
        main_image_url: &str,
        top_x: usize,
        cancel: Arc<AtomicBool>,
    ) -> Vec<SourceFindResult>;

    /// 带基础相关性闸门的采集（早停版）。
    ///
    /// `candidate_limit` 是召回候选上限（通常 = top_x × 倍率），`target` 是最终想要的
    /// 合格货源条数。实现应在逐条抽详情的循环里用 `gate` 判定：
    /// 否决的直接丢弃，攒够 `target` 条合格即停，不再抓剩余候选的详情页。
    /// AI 信号是异步的，不进采集循环，由调用方在采集完成后统一兜底。
    ///
    /// 默认实现退化为「按 candidate_limit 全量采集后原样返回」，供测试桩与
    /// 未实现早停的采集器使用；Electron / PDD 采集器覆写。
    async fn search_and_extract_gated(
        &self,
        main_image_url: &str,
        candidate_limit: usize,
        target: usize,
        cancel: Arc<AtomicBool>,
        gate: Option<crate::application::sourcing_service::relevance::SourceGate>,
    ) -> Vec<SourceFindResult> {
        let _ = (target, gate);
        self.search_and_extract_by_url(main_image_url, candidate_limit.max(1), cancel)
            .await
    }

    /// 在当前 1688 详情页抽取 `SourceProduct`。
    async fn extract_detail(&self) -> Result<SourceProduct>;

    /// 关闭 1688 会话，释放资源。
    async fn close(&mut self);
}
