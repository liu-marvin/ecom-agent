//! M5 回归护栏：采集端口层（4 个单一职责 port + 复合 OzonCollector + 工厂）的 API 表面未被破坏。
//!
//! 设计依据：docs/refactor_m5_design.md §3（端口拆分）/ §3.4（组合 trait + blanket impl）/ §7.8（工厂）。
//! 本测试为 M5「`CollectorTrait` → 4 端口 + 工厂注入」留一道编译期 + 运行期护栏：
//!
//! 1) 编译期解析：引用 4 个 port trait（`ProductCollector` / `PageEnricher` / `SourceCollector` /
//!    `OverlayNotifier`）与复合 trait `OzonCollector`；以 bound 证明既有结构体已正确实现端口
//!    （`ElectronCollector: OzonCollector`、`electron_source_collector::ElectronSourceCollector: SourceCollector`、
//!    `collector_port::adapters::ExtensionCollector: OzonCollector`，覆盖 E0225 组合 trait 风险）；
//!    引用 4 个 DTO 重导出（`RawOzonItem` / `ScrollResult` / `SourceFindResult` / `SourceProduct`）；
//!    以 3 个本地 wrapper（body 仅类型检查、从不执行）精确锁定 3 个工厂函数签名
//!    （`build_product_collector` / `build_source_collector` / `build_overlay_notifier`）的参数个数 /
//!    参数类型 / 返回类型——若 M5 改坏任一工厂签名，wrapper body 将无法编译，立即暴露回归。
//!    若 M5 改坏了任意 trait 名称 / impl 关系 / 重导出可见性，本测试将无法编译。
//!
//! 2) 运行期 smoke（无浏览器依赖）：
//!    - 构造 `NullOverlayNotifier` 并以其为 `OverlayNotifier` 运行 `set_visible` / `update`
//!      （async，fire-and-forget 安全，不依赖页面/DOM/浏览器），证明 trait 实现与 vtable 调度正确；
//!    - 调用工厂 `build_overlay_notifier()` 得到 `Arc<dyn OverlayNotifier>`（`ElectronSourceCollector`
//!      实现 `SourceCollector`；此路径下工厂降级为 Null 实现），证明工厂在默认路径下可安全产出 trait 对象。
//!    - `build_product_collector` / `build_source_collector` 的签名已在编译期锁定；
//!      其运行期需浏览器/Electron 会话，故不在此调用（与任务书一致：构造可降级为编译期断言）。
//!
//! 注意：本测试不改动任何业务源码；不调用需浏览器/Electron 会话的采集方法。
use ai_tool_core::browser_driver::BrowserDriver;
use ai_tool_core::collector_port::adapters::extension_collector::ExtensionCollector;
use ai_tool_core::collector_port::factory;
use ai_tool_core::collector_port::{
    NullOverlayNotifier, OverlayNotifier, OzonCollector, PageEnricher, ProductCollector,
    SourceCollector,
};
use ai_tool_core::collector_port::{RawOzonItem, ScrollResult, SourceFindResult, SourceProduct};
use ai_tool_core::electron_collector::ElectronCollector;
use ai_tool_core::electron_source_collector::ElectronSourceCollector;
use std::sync::Arc;

// ---------- 编译期 API 表面护栏 ----------

// 1) 四个 port trait + 复合 trait 定义存在（bound 引用即强制解析）。
fn _assert_product_collector<T: ProductCollector>() {}
fn _assert_page_enricher<T: PageEnricher>() {}
fn _assert_source_collector<T: SourceCollector>() {}
fn _assert_overlay_notifier<T: OverlayNotifier>() {}
fn _assert_ozon_collector<T: OzonCollector>() {}

// 2) 工厂函数签名精确锁（wrapper body 仅类型检查、从不执行，避免真实浏览器调用）。
//    若 M5 改坏任一工厂的参数个数 / 参数类型 / 返回类型，下方 `.await` / call 将编译失败。
#[allow(dead_code)]
async fn _pc_factory_wrapper(
    url: &str,
    ozon_cookie: &str,
    _a1688_cookie: &str,
    plugin_path: &str,
    skip_erp_login: bool,
) -> anyhow::Result<(
    Box<dyn OzonCollector>,
    Option<Arc<dyn BrowserDriver>>,
    Arc<dyn OverlayNotifier>,
)> {
    factory::build_product_collector(url, ozon_cookie, _a1688_cookie, plugin_path, skip_erp_login)
        .await
}

#[allow(dead_code)]
async fn _sc_factory_wrapper(
    a1688_cookie: &str,
    electron_driver: Option<Arc<dyn BrowserDriver>>,
) -> anyhow::Result<Box<dyn SourceCollector>> {
    factory::build_source_collector(a1688_cookie, electron_driver).await
}

#[allow(dead_code)]
fn _overlay_factory_wrapper() -> Arc<dyn OverlayNotifier> {
    factory::build_overlay_notifier()
}

#[tokio::test]
async fn m5_collector_port_api_surface_intact() {
    // ---------- 编译期护栏（在 test body 内强制类型检查） ----------
    // DTO 重导出可见性仍在。
    let _r: Option<RawOzonItem> = None;
    let _s: Option<ScrollResult> = None;
    let _sf: Option<SourceFindResult> = None;
    let _sp: Option<SourceProduct> = None;

    // 端口 / 复合 trait 定义存在，且既有结构体已正确实现端口（组合 blanket impl 生效）。
    _assert_product_collector::<ElectronCollector>();
    _assert_page_enricher::<ElectronCollector>();
    _assert_overlay_notifier::<ElectronCollector>();
    _assert_source_collector::<ElectronSourceCollector>();
    _assert_ozon_collector::<ElectronCollector>();
    _assert_ozon_collector::<ExtensionCollector>();

    // 工厂签名锁由 _pc_factory_wrapper / _sc_factory_wrapper / _overlay_factory_wrapper 的
    // body 在编译期保证（此处引用函数项，确保未被优化掉且可见性正确）。
    let _ = _pc_factory_wrapper;
    let _ = _sc_factory_wrapper;
    let _ = _overlay_factory_wrapper;
    let _ = factory::build_product_collector;
    let _ = factory::build_source_collector;
    let _ = factory::build_overlay_notifier;

    // ---------- 运行期 smoke（无浏览器 / 无 CDP 会话） ----------
    // 1) NullOverlayNotifier 实现 OverlayNotifier；可安全调用异步方法（fire-and-forget）。
    let null = NullOverlayNotifier;
    null.set_visible(false).await; // 编译期 + 运行期共同证明 impl 与 vtable 调度正确
    null.update("m5_smoke").await;

    // 2) 工厂 build_overlay_notifier() 在测试场景产出 Null 实现，
    //    返回有效 Arc<dyn OverlayNotifier>（运行期证明工厂产出 trait 对象，无需浏览器）。
    let overlay: Arc<dyn OverlayNotifier> = factory::build_overlay_notifier();
    assert_eq!(
        Arc::strong_count(&overlay),
        1,
        "工厂应返回独立持有的 Arc<dyn OverlayNotifier>"
    );
    overlay.set_visible(true).await;
    overlay.update("m5_factory_smoke").await;
}
