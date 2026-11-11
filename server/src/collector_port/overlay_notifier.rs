//! 端口：`OverlayNotifier`（页面状态浮层通知器）。
//!
//! 后端仅持 `Arc<dyn OverlayNotifier>`「发事件」，不直接操作页面 DOM 之外的客户端 UI。
//! 当前仅保留空实现 `NullOverlayNotifier`（Electron 模式不注入页面浮层，fire-and-forget 安全）；
//! M7 客户端实现替换后，后端彻底不再触碰页面 UI（评审 A1/A2 闭环，§1 / §7.5）。
use async_trait::async_trait;

/// 页面状态浮层通知端口：设置可见性 / 更新文案。
///
/// 方法为 `async fn`，Electron 模式下由 `NullOverlayNotifier` 空实现安全托管（fire-and-forget）。
#[async_trait]
pub trait OverlayNotifier: Send + Sync {
    /// 设置页面状态浮层可见性。
    async fn set_visible(&self, enabled: bool);

    /// 更新页面状态浮层内容（步骤 / 进度 / 错误码）。
    async fn update(&self, step: &str);
}

/// 默认空实现：无 UI 环境（测试 / 非 CDP / M7 客户端未接入前）使用，fire-and-forget 安全。
pub struct NullOverlayNotifier;

#[async_trait]
impl OverlayNotifier for NullOverlayNotifier {
    async fn set_visible(&self, _enabled: bool) {}
    async fn update(&self, _step: &str) {}
}
