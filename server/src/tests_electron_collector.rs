//! `electron_collector.rs` 中 `mod tests` 的测试代码。
//!
//! 从生产文件抽出，避免实现与测试混排；模块内 `use super::*;` 指向原生产模块，
//! 语义与抽出前一致。

use super::*;
use crate::collector_port::PageEnricher;
use crate::collectors::RawOzonItem;

/// 构造一个最小 RawOzonItem（字段按 RawOzonItem 定义补默认值，仅设关键字段用于前后对比）。
fn sample_item() -> RawOzonItem {
    let mut item = RawOzonItem::default();
    item.sku = 1801426198;
    item.title = "测试商品".to_string();
    item.weight_kg = 1.5;
    item.category_name = "已有类目".to_string();
    item.brand = "已有品牌".to_string();
    item.follow_sellers = 7;
    item.follow_lowest = 9.9;
    item.follow_highest = 19.9;
    item.length_cm = 20.0;
    item.width_cm = 15.0;
    item.height_cm = 10.0;
    item
}

/// enrich_follow 为空实现：调用后 RawOzonItem 关键字段不变、不 panic。
#[tokio::test]
async fn test_enrich_follow_is_noop() {
    let collector = ElectronCollector::new_dummy();
    let mut item = sample_item();
    let sku = item.sku;
    let weight = item.weight_kg;
    let cat = item.category_name.clone();
    let follow = item.follow_sellers;
    collector.enrich_follow(&mut item).await;
    assert_eq!(item.sku, sku);
    assert!((item.weight_kg - weight).abs() < 1e-9);
    assert_eq!(item.category_name, cat);
    assert_eq!(item.follow_sellers, follow);
}

/// enrich_sku3 为空实现：调用后 RawOzonItem 关键字段不变、不 panic。
#[tokio::test]
async fn test_enrich_sku3_is_noop() {
    let collector = ElectronCollector::new_dummy();
    let mut item = sample_item();
    let weight = item.weight_kg;
    let cat = item.category_name.clone();
    let len = item.length_cm;
    collector.enrich_sku3(&mut item).await;
    assert!((item.weight_kg - weight).abs() < 1e-9);
    assert_eq!(item.category_name, cat);
    assert!((item.length_cm - len).abs() < 1e-9);
}

/// enrich_detail 为空实现：调用后 RawOzonItem 关键字段不变、不 panic。
#[tokio::test]
async fn test_enrich_detail_is_noop() {
    let collector = ElectronCollector::new_dummy();
    let mut item = sample_item();
    let sku = item.sku;
    let title = item.title.clone();
    collector.enrich_detail(&mut item).await;
    assert_eq!(item.sku, sku);
    assert_eq!(item.title, title);
}

/// enrich_size_weight 为空实现：调用后 RawOzonItem 尺寸/重量关键字段不变、不 panic。
#[tokio::test]
async fn test_enrich_size_weight_is_noop() {
    let collector = ElectronCollector::new_dummy();
    let mut item = sample_item();
    let weight = item.weight_kg;
    let len = item.length_cm;
    let wid = item.width_cm;
    let hei = item.height_cm;
    collector.enrich_size_weight(&mut item).await;
    assert!((item.weight_kg - weight).abs() < 1e-9);
    assert!((item.length_cm - len).abs() < 1e-9);
    assert!((item.width_cm - wid).abs() < 1e-9);
    assert!((item.height_cm - hei).abs() < 1e-9);
}

/// 跨 URL 复用会话：navigate 走会话内导航，不 panic 并把驱动错误作为 Result 返回。
#[tokio::test]
async fn test_navigate_returns_error_instead_of_panic() {
    let collector = ElectronCollector::new_dummy();
    let result = collector
        .navigate("https://www.ozon.ru/search/?text=test")
        .await;
    assert!(result.is_err(), "dummy driver 导航应返回错误而不是 panic");
}

/// 测试专用：构造一个不启动 Electron 子进程的占位采集器（driver 为 dummy）。
/// 用于纯单测 enrich_follow / enrich_sku3 / enrich_detail / enrich_size_weight 等空实现
/// （这些实现不触碰 driver，仅 log::warn，验证其不修改 RawOzonItem、不 panic）。
impl ElectronCollector {
    pub(crate) fn new_dummy() -> Self {
        Self {
            driver: Arc::new(ElectronDriver::new_dummy()),
            electron_rebind_handle: None,
            current_url: Arc::new(Mutex::new(String::new())),
            config: ElectronSessionConfig {
                electron_app_path: String::new(),
                session_cookie: String::new(),
                skip_erp_login: true,
            },
            follow_offers_enabled: std::sync::atomic::AtomicBool::new(true),
            last_enrich_error: std::sync::Mutex::new(None),
            last_scroll_top: Arc::new(std::sync::atomic::AtomicI64::new(0)),
        }
    }
}

/// 币种折算：Ozon 按地区展示价格，中国区直接给人民币（"12,97 ¥"）。
/// 系统内部价格口径是卢布，采集价必须先折算，否则竞品利润会再乘一次汇率。
#[test]
fn cny_price_is_converted_to_rub() {
    // 汇率 1 RUB = 0.0821 CNY（2026-11 实测），12.97 ¥ ≈ 158 ₽
    let rub = price_to_rub_with_rate(12.97, "CNY", 0.0821);
    assert!(
        (rub - 157.98).abs() < 0.5,
        "人民币价格应折算成卢布，实际={rub}"
    );
}

#[test]
fn rub_price_is_left_untouched() {
    assert_eq!(price_to_rub_with_rate(299.0, "RUB", 0.0821), 299.0);
    assert_eq!(price_to_rub_with_rate(299.0, "", 0.0821), 299.0);
}

#[test]
fn cny_price_stays_raw_when_rate_not_ready() {
    // 汇率没拿到时宁可保持原值并告警，也不能瞎猜（猜错就是 12 倍误差）。
    assert_eq!(price_to_rub_with_rate(12.97, "CNY", 0.0), 12.97);
}

#[test]
fn zero_price_is_not_converted() {
    assert_eq!(price_to_rub_with_rate(0.0, "CNY", 0.0821), 0.0);
}

/// 采集卡解析必须把「页面展示币种」带进折算，否则入库的就是人民币数值。
#[test]
fn parse_ozon_card_converts_cny_price_field() {
    let card = serde_json::json!({
        "sku": 5952739648i64,
        "title": "Елочная игрушка 1 см ёлка разноцветный 100 шт",
        "url": "https://www.ozon.ru/product/elochka-5952739648/",
        "image_url": "",
        "price": 12.97,
        "old_price": 68.96,
        "price_currency": "CNY"
    });
    let item = parse_ozon_card(&card).expect("应解析出商品");
    // 汇率来自运行期缓存，单测环境下可能为 0（未刷新）→ 此时保持原值，不产生错误数据。
    let rate = crate::adapter_port::factory::build_exchange().current_rate();
    if rate > 0.0 {
        assert!(
            item.price > 100.0,
            "人民币价格应折算成卢布，实际={}",
            item.price
        );
    } else {
        assert_eq!(item.price, 12.97, "汇率未就绪时保持原值");
    }
}
