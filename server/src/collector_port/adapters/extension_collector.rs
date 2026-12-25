//! Extension 适配器：M7 收敛 + 真实 inbox 接线（M7-T4 服务端部分）。
//!
//! 经 `/api/browser-sync/products` 收扩展采集结果：handler 调用
//! `ExtensionCollector::global().push(...)` 写入共享 inbox；`collect_once` 从 inbox 取走
//! 并 best-effort 转换为 `RawOzonItem`。其余端口方法（`scroll_once` / `close` /
//! `OverlayNotifier` 等）保持占位语义（空实现），不破坏 `ProductCollector` /
//! `PageEnricher` / `OverlayNotifier` trait 约束。
use std::sync::Arc;
use std::sync::OnceLock;

use anyhow::Result;
use async_trait::async_trait;
use tokio::sync::Mutex;

use crate::api::handlers_ext::ScrapedProduct;
use crate::collector_port::overlay_notifier::{NullOverlayNotifier, OverlayNotifier};
use crate::collector_port::page_enricher::PageEnricher;
use crate::collector_port::product_collector::ProductCollector;
use crate::collector_port::types::{RawOzonItem, ScrollResult};

/// 进程内唯一 `ExtensionCollector` 实例（供 handler 推送、`collect_once` 取用同一 inbox）。
static EXTENSION_INSTANCE: OnceLock<ExtensionCollector> = OnceLock::new();

/// 浏览器扩展 content script 采集器（M7 收敛 + 真实 inbox）。
///
/// `inbox` 为进程内共享收件箱：扩展 push 的商品先入 inbox，`collect_once` 取走并转换。
/// 用 `Arc<tokio::sync::Mutex<...>>` 以支持 `&self`（`collect_once` / `push` 均只需 `&self`）。
pub struct ExtensionCollector {
    inbox: Arc<Mutex<Vec<ScrapedProduct>>>,
}

impl ExtensionCollector {
    /// 构造空 inbox 的采集器实例。
    pub fn new() -> Self {
        ExtensionCollector {
            inbox: Arc::new(Mutex::new(Vec::new())),
        }
    }

    /// 进程内唯一实例（供 handler 推送、`collect_once` 取用同一 inbox）。
    pub fn global() -> &'static ExtensionCollector {
        EXTENSION_INSTANCE.get_or_init(ExtensionCollector::new)
    }

    /// 扩展采集结果推入共享 inbox（由 `/api/browser-sync/products` handler 调用）。
    pub async fn push(&self, products: Vec<ScrapedProduct>) {
        let mut inbox = self.inbox.lock().await;
        inbox.extend(products);
    }
}

#[async_trait]
impl ProductCollector for ExtensionCollector {
    async fn collect_once(&self) -> Result<Vec<RawOzonItem>> {
        // 取走 inbox 中所有扩展推送商品，best-effort 转换为 RawOzonItem。
        let products = {
            let mut inbox = self.inbox.lock().await;
            std::mem::take(&mut *inbox)
        };
        let items: Vec<RawOzonItem> = products.into_iter().map(scraped_to_raw).collect();
        Ok(items)
    }

    async fn scroll_once(&self) -> Result<ScrollResult> {
        // 扩展采集为服务端收件箱模式，无页面滚动语义。
        Ok(ScrollResult {
            bottom: true,
            scrolled: false,
            content_changed: false,
        })
    }

    async fn scroll_once_wheel(&self, _delta_y: f64) -> Result<ScrollResult> {
        Ok(ScrollResult {
            bottom: true,
            scrolled: false,
            content_changed: false,
        })
    }

    async fn is_intercept_page(&self) -> bool {
        false
    }

    async fn close(&mut self) {}
}

#[async_trait]
impl PageEnricher for ExtensionCollector {
    async fn enrich_maozi_panel(&self, _items: &mut [RawOzonItem]) {}
    async fn enrich_follow(&self, _item: &mut RawOzonItem) {}
    async fn enrich_sku3(&self, _item: &mut RawOzonItem) {}
    async fn enrich_detail(&self, _item: &mut RawOzonItem) {}
    async fn enrich_size_weight(&self, _item: &mut RawOzonItem) {}
}

// ExtensionCollector 默认作为空浮层通知器（与 NullOverlayNotifier 语义一致）。
#[async_trait]
impl OverlayNotifier for ExtensionCollector {
    async fn set_visible(&self, _enabled: bool) {}
    async fn update(&self, _step: &str) {}
}

// 抑制未使用告警：NullOverlayNotifier 仅作对称展示（ExtensionCollector 自身已实现 OverlayNotifier）。
#[allow(dead_code)]
fn _assert_overlay_marker(_: NullOverlayNotifier) {}

/// 将扩展推送的 `ScrapedProduct` best-effort 映射为 `RawOzonItem`。
///
/// 映射：title→title、url→url/seo_url、price→price、image_url→image/images；
/// `currency` / `extra` 在 `RawOzonItem` 无对应字段，当前仅尽力映射可见字段
/// （后续如需落库可扩展 RawOzonItem 或独立存储，见汇报「字段待澄清」）。
fn scraped_to_raw(p: ScrapedProduct) -> RawOzonItem {
    let mut item = RawOzonItem::default();
    if let Some(title) = p.title {
        item.title = title;
    }
    if let Some(url) = p.url {
        item.url = url.clone();
        item.seo_url = url;
    }
    if let Some(price) = p.price {
        item.price = price;
    }
    if let Some(image_url) = p.image_url {
        item.image = image_url.clone();
        item.images = vec![image_url];
    }
    item
}
