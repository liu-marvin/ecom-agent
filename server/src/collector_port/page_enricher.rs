//! 端口：`PageEnricher`（页面数据补全）。
//!
//! 单一职责：补全商品运营指标 / 尺寸重量 / 轮播图等。
//! 等价于原 `CollectorTrait` 的 enrich 职责子集。
//!
//! ⚠️ 行为等价护栏：`enrich_follow` / `enrich_size_weight` 当前在编排层为**注释态**
//! （`collection_orchestrator.rs:366 / :368`），端口保留方法但编排层**不重新启用**（§7.5）。
use anyhow::Result;
use async_trait::async_trait;

use crate::collector_port::types::RawOzonItem;

/// 页面数据补全端口：enrich_* 5 个方法。
#[async_trait]
pub trait PageEnricher: Send + Sync {
    /// 阶段E：毛子 ERP 插件面板数据提取（按 SKU 回写）。活跃（collection_orchestrator.rs:333）。
    async fn enrich_maozi_panel(&self, items: &mut [RawOzonItem]);

    /// 读取并清空最近一次毛子面板补全遇到的渲染假死等致命错误（不改变已有 `enrich_maozi_panel` 签名）。
    fn take_last_enrich_error(&self) -> Option<String> {
        None
    }

    /// 设置是否执行「列表页跟卖报价分布」探针（由任务的 price_basis 决定）。
    /// 默认空实现：不改变其它适配器的既有行为。
    fn set_follow_offers_enabled(&self, _enabled: bool) {}

    /// PDP 面板补全：逐个打开商品详情页读取 `.mz-widget-product`，返回命中数。
    /// 默认未实现；仅 EgoLite 游标模式覆写。
    async fn enrich_maozi_panel_pdp(&self, _items: &mut [RawOzonItem]) -> Result<usize> {
        Err(anyhow::anyhow!(
            "enrich_maozi_panel_pdp 未在该补全适配器上实现"
        ))
    }

    /// 阶段3：补全跟卖数 / 最低价。⚠️ 当前编排已注释（collection_orchestrator.rs:366），端口保留方法但不启用。
    async fn enrich_follow(&self, item: &mut RawOzonItem);

    /// 阶段2：sku3 轻量补全重量 / 尺寸 / 类目（被 enrich_size_weight 内部调用）。
    async fn enrich_sku3(&self, item: &mut RawOzonItem);

    /// 阶段4：详情页 API 补充轮播图（被 enrich_size_weight 内部调用）。
    async fn enrich_detail(&self, item: &mut RawOzonItem);

    /// 阶段4：尺寸 / 重量综合补全（sku3 → 详情页）。⚠️ 当前编排已注释（collection_orchestrator.rs:368），端口保留方法但不启用。
    async fn enrich_size_weight(&self, item: &mut RawOzonItem);
}
