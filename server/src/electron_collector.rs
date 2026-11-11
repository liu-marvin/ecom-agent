//! Electron 采集器：通过 ElectronDriver 驱动采集窗口，提取 Ozon 商品数据。
//!
//! 与 CDP Collector 的对比：
//! - CDP Collector：直接通过 Chrome DevTools Protocol 控制本机 Chrome，执行 JS 提取 DOM。
//! - Electron Collector：通过 JSON-RPC over stdio 控制 Electron 应用，由 Electron 执行 JS。
//! - 两者共享相同的数据结构（RawOzonItem）和采集逻辑，可在配置中切换。

use crate::collector_port::{OverlayNotifier, PageEnricher, ProductCollector};
use crate::collectors::{RawOzonItem, ScrollResult, SourceStatus};
use crate::electron_driver::ElectronDriver;
use anyhow::{anyhow, Result};
use serde_json::Value;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::Mutex;

/// Electron 采集器：持有 ElectronDriver 实例。
/// 由调用方（run_task）逐步编排：collect_once → scroll_once → 循环。
pub struct ElectronCollector {
    /// 使用 Mutex 包装，支持在 &self 方法中获取可变访问权
    driver: Arc<ElectronDriver>,
    config: ElectronSessionConfig,
    /// 当前页面 URL：跨 URL 复用会话时用于重启后恢复当前页面。
    current_url: Arc<Mutex<String>>,
}

#[derive(Clone)]
struct ElectronSessionConfig {
    electron_app_path: String,
    session_cookie: String,
    skip_erp_login: bool,
}

async fn launch_initialized_driver(
    electron_app_path: &str,
    url: &str,
    session_cookie: &str,
    skip_erp_login: bool,
) -> Result<ElectronDriver> {
    // 启动 Electron 应用（stdio 模式：隐藏窗口，纯命令行控制）
    let driver = ElectronDriver::launch(electron_app_path, true).await?;

    // 健康检查：首次启动（含二进制下载/签名自愈）可能较慢，改用重试轮询而非单次短超时
    let mut health_ok = false;
    for attempt in 1..=20 {
        match tokio::time::timeout(Duration::from_secs(3), driver.ping()).await {
            Ok(Ok(_)) => {
                health_ok = true;
                break;
            }
            Ok(Err(e)) => log::debug!("[Electron] 健康检查第 {} 次失败: {}", attempt, e),
            Err(_) => log::debug!("[Electron] 健康检查第 {} 次超时", attempt),
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    if health_ok {
        log::info!("[Electron] 应用健康检查通过");
    } else {
        let _ = driver.kill().await;
        return Err(anyhow!(
            "Electron 健康检查连续失败，终止本次启动并等待监督器重试"
        ));
    }

    // 若配置了毛子 ERP 账号密码，先完成网页登录，确保插件 token 有效。
    // enrichment 采集路径显式传入 skip_erp_login=true 以跳过 ERP 登录（设计 §4.5：enrichment
    // 不依赖毛子 ERP 登录）；货源/主采集路径 skip_erp_login=false，毛子ERP登录为**前置门槛**：
    // 只有登录成功才允许继续采集，否则终止本次任务（避免白屏/未登录态下空跑）。
    if !skip_erp_login {
        match crate::config::maozi_credentials() {
            Some((phone, password)) => {
                log::info!("[Electron][毛子ERP] 检测到账号配置，开始自动登录（前置校验）...");
                match driver.maozi_login(&phone, &password, 10).await {
                    Ok(result) => {
                        let success = result
                            .get("success")
                            .and_then(|v| v.as_bool())
                            .unwrap_or(false);
                        let already = result
                            .get("alreadyLoggedIn")
                            .and_then(|v| v.as_bool())
                            .unwrap_or(false);
                        let elapsed = result.get("elapsed").and_then(|v| v.as_u64()).unwrap_or(0);
                        let err = result
                            .get("error")
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .to_string();
                        if success {
                            if already {
                                log::info!("[Electron][毛子ERP] 检测到已登录状态，跳过登录流程");
                            } else {
                                log::info!("[Electron][毛子ERP] 自动登录成功（耗时 {}s）", elapsed);
                            }
                        } else {
                            // 登录未成功 → 作为前置条件拦截采集任务
                            let reason = if !err.is_empty() {
                                err
                            } else {
                                format!(
                                    "自动登录未成功（耗时 {}s），毛子ERP可能处于未登录状态",
                                    elapsed
                                )
                            };
                            let _ = driver.kill().await;
                            return Err(anyhow!(
                                "毛子ERP登录前置校验未通过，已终止本次采集：{}\n\
                                 请检查：①「设置 → 毛子ERP登录」账号密码是否正确；\
                                 ②网络/代理能否访问 ozon.maozierp.com（白屏多为系统代理被禁用导致，\
                                 新版已默认沿用系统代理，仅 Ozon 走直连）。",
                                reason
                            ));
                        }
                    }
                    Err(e) => {
                        let _ = driver.kill().await;
                        return Err(anyhow!(
                            "毛子ERP登录调用失败，已终止本次采集：{}\n\
                             请确认毛子ERP账号已配置且网络可访问 ozon.maozierp.com。",
                            e
                        ));
                    }
                }
            }
            None => {
                // 未配置账号密码 → 登录前置条件无法满足，拦截采集
                let _ = driver.kill().await;
                return Err(anyhow!(
                    "未配置毛子ERP账号密码，无法满足「登录成功才能采集」的前置条件，已终止本次采集。\n\
                     请在「设置 → 毛子ERP登录」中填入账号密码后重试。"
                ));
            }
        }
    } else {
        log::info!("[Electron][毛子ERP] skip_erp_login=true，跳过自动登录（enrichment 路径）");
    }

    // 打开采集窗口并导航到目标 URL
    let open_result = driver.open(url, session_cookie).await?;
    log::info!("[Electron] 采集窗口已打开: {:?}", open_result);
    wait_page_loaded(&driver).await;

    Ok(driver)
}

/// 等待页面加载（通过轮询 collect_once 检查是否有商品）。
async fn wait_page_loaded(driver: &ElectronDriver) {
    log::info!("[Electron] 等待页面加载完成...");
    for i in 1..=30 {
        match driver.collect_once().await {
            Ok(result) => {
                let items = result.get("items").and_then(|v| v.as_array());
                let count = items.map(|arr| arr.len()).unwrap_or(0);
                log::info!("[Electron] 页面状态检测（第 {} 次）: {} 个商品", i, count);
                if count > 0 {
                    log::info!("[Electron] 页面已加载完成（第 {} 次检测）", i);
                    return;
                }
            }
            Err(e) => {
                log::warn!("[Electron] 采集失败: {} (第 {} 次)", e, i);
            }
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    log::warn!("[Electron] 页面 30 秒内未检测到商品卡片，按当前页面继续采集");
}

/// 启动一次 Electron 采集会话：打开采集窗口，注入 Cookie，导航到目标 URL。
pub async fn open_electron_collector(
    electron_app_path: &str,
    url: &str,
    session_cookie: &str,
    skip_erp_login: bool,
) -> Result<ElectronCollector> {
    let config = ElectronSessionConfig {
        electron_app_path: electron_app_path.to_string(),
        session_cookie: session_cookie.to_string(),
        skip_erp_login,
    };
    let driver =
        launch_initialized_driver(electron_app_path, url, session_cookie, skip_erp_login).await?;
    Ok(ElectronCollector {
        driver: Arc::new(driver),
        current_url: Arc::new(Mutex::new(url.to_string())),
        config,
    })
}

/// 解析 `stage1_collect.js` 返回的单个卡片 JSON；缺少 sku 或标题的卡片直接丢弃。
/// 币种折算：系统内部价格口径统一为**卢布**（竞品利润 = 卢布价 × 汇率），
/// 但 Ozon 会按访问者地区把价格展示成本币——中国区直接给人民币（`12,97 ¥`）。
/// 若不折算，采集价会变成人民币数值，竞品利润再乘一次汇率，整体错 12 倍。
pub(crate) fn price_to_rub(value: f64, currency: &str) -> f64 {
    let rate = crate::adapter_port::factory::build_exchange().current_rate();
    price_to_rub_with_rate(value, currency, rate)
}

/// `price_to_rub` 的纯计算版本（汇率由调用方给出，便于单测）。
fn price_to_rub_with_rate(value: f64, currency: &str, rate: f64) -> f64 {
    if value <= 0.0 {
        return value;
    }
    match currency.trim().to_ascii_uppercase().as_str() {
        "" | "RUB" => value,
        "CNY" => {
            if rate > 0.0 {
                value / rate
            } else {
                // 汇率未就绪时不能瞎猜（猜错就是 12 倍误差），保持原值并告警。
                log::warn!(
                    "[Electron] 汇率未就绪，人民币价格 {:.2} 无法折算成卢布，按原值使用",
                    value
                );
                value
            }
        }
        other => {
            log::warn!(
                "[Electron] 未支持的页面展示币种 '{}'，价格 {:.2} 按原值使用",
                other,
                value
            );
            value
        }
    }
}

fn parse_ozon_card(item_json: &Value) -> Option<RawOzonItem> {
    // stage1_collect.js 返回的字段：sku(number), title, url, image_url, images, price(number) 等
    let sku = item_json
        .get("sku")
        .and_then(|v| v.as_i64())
        .or_else(|| {
            item_json
                .get("sku")
                .and_then(|v| v.as_str())
                .and_then(|s| s.parse::<i64>().ok())
        })
        .unwrap_or(0);
    let title = item_json
        .get("title")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    if sku == 0 || title.is_empty() {
        return None;
    }
    let url = item_json
        .get("url")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let image = item_json
        .get("image_url")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let images = item_json
        .get("images")
        .and_then(|v| v.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str().map(|s| s.to_string()))
                .collect()
        })
        .unwrap_or_else(|| vec![image.clone()]);
    // 页面展示币种（stage1 探测得出）：非卢布时要先折算，否则后续利润率全错。
    let currency = item_json
        .get("price_currency")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let price = price_to_rub(
        item_json
            .get("price")
            .and_then(|v| v.as_f64())
            .unwrap_or(0.0),
        currency,
    );
    let old_price = price_to_rub(
        item_json
            .get("old_price")
            .and_then(|v| v.as_f64())
            .unwrap_or(0.0),
        currency,
    );
    let rating = item_json
        .get("rating")
        .and_then(|v| v.as_f64())
        .unwrap_or(0.0);
    let review_count = item_json
        .get("review_count")
        .and_then(|v| v.as_i64())
        .unwrap_or(0);
    let seo_url = item_json
        .get("seo_url")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let has_list_carousel = item_json
        .get("has_list_carousel")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);

    Some(RawOzonItem {
        sku,
        skus: vec![],
        title,
        url: url.clone(),
        image,
        images,
        price,
        old_price,
        rating,
        review_count,
        seo_url,
        has_list_carousel,
        follow_lowest: 0.0,
        follow_highest: 0.0,
        follow_sellers: 0,
        follow_offers: vec![],
        weight_kg: 0.0,
        category_id: 0,
        description_category_id: 0,
        category_name: String::new(),
        length_cm: 0.0,
        width_cm: 0.0,
        height_cm: 0.0,
        brand: String::new(),
        shipping_mode: String::new(),
        source_status: SourceStatus::Pending,
        plugin_weight_kg: 0.0,
        plugin_length_cm: 0.0,
        plugin_width_cm: 0.0,
        plugin_height_cm: 0.0,
        maozi: None,
        pdp: None,
        available_stock: -1,
    })
}

/// 用列表页补充字段探针（`EXTRACT_OZON_LIST_EXTRA_JS`）回填划线价与库存。
///
/// 新增字段放在探针里而不是 `stage1_collect.js`：后者内置在 Electron app 内，
/// 改它必须重新打包应用；本探针经 evaluate 传入，改完立即生效。
/// 探测失败不影响主采集结果，仅告警。
async fn patch_list_extra(driver: &ElectronDriver, items: &mut [RawOzonItem]) {
    // —— 列表页补充字段（划线价 / 库存）——
    // 新增的列表页字段放这里而不是改 stage1_collect.js：后者内置在 Electron app 里，
    // 改它必须重新打包应用；本探针经 evaluate 传入，改完立即生效。
    match driver
        .evaluate(crate::enrichment_probes::EXTRACT_OZON_LIST_EXTRA_JS)
        .await
    {
        Ok(extra) => {
            if extra.get("ok").and_then(|v| v.as_bool()) == Some(false) {
                let reason = extra
                    .get("reason")
                    .and_then(|v| v.as_str())
                    .unwrap_or("未知");
                let detail = extra.get("detail").and_then(|v| v.as_str()).unwrap_or("");
                log::warn!(
                    "[Electron] 列表页补充字段探针返回 ok=false: {} {}",
                    reason,
                    detail
                );
            }

            let mut extra_map: std::collections::HashMap<i64, (f64, i64, f64)> =
                std::collections::HashMap::new();
            // 诊断口径：分别统计「探针条数」与「探针真正取到值的条数」。
            // 只打印探针条数会把「探针跑了但全是空值」伪装成成功（曾导致
            // 「划线价 0 个，探针共 24 条」无法定位是选择器失效还是 SKU 没对上）。
            let mut probe_with_old = 0usize;
            let mut probe_with_stock = 0usize;
            if let Some(arr) = extra.get("items").and_then(|x| x.as_array()) {
                for it in arr {
                    let sku = it.get("sku").and_then(|x| x.as_i64()).unwrap_or(0);
                    if sku == 0 {
                        continue;
                    }
                    // 探针价格同样是页面展示币种，先折算成卢布再与主采集值比对。
                    let probe_cur = it
                        .get("price_currency")
                        .and_then(|x| x.as_str())
                        .unwrap_or("");
                    let old_price =
                        price_to_rub(it.get("old_price").and_then(|x| x.as_f64()).unwrap_or(0.0), probe_cur);
                    let stock = it.get("stock").and_then(|x| x.as_i64()).unwrap_or(-1);
                    let price =
                        price_to_rub(it.get("price").and_then(|x| x.as_f64()).unwrap_or(0.0), probe_cur);
                    if old_price > 0.0 {
                        probe_with_old += 1;
                    }
                    if stock >= 0 {
                        probe_with_stock += 1;
                    }
                    extra_map.insert(sku, (old_price, stock, price));
                }
            }
            let mut patched_stock = 0usize;
            let mut patched_old = 0usize;
            let mut patched_price = 0usize;
            let mut matched = 0usize;
            let mut missing_old = 0usize;
            for item in items.iter_mut() {
                if let Some((old, stock, probe_price)) = extra_map.get(&item.sku) {
                    matched += 1;
                    if item.old_price <= 0.0 {
                        if *old > 0.0 {
                            item.old_price = *old;
                            patched_old += 1;
                        } else {
                            missing_old += 1;
                        }
                    }
                    if item.available_stock < 0 && *stock >= 0 {
                        item.available_stock = *stock;
                        patched_stock += 1;
                    }
                    // 采集价纠偏：主采集价缺失，或被毛子 ERP 面板的「月销售额 ₽x ≈ ¥y」文案
                    // 污染（量级远高于真实售价）时，以本探针的价格为准。
                    // 该探针经 evaluate 传入，改完即生效，不依赖 Electron app 内的 stage1 脚本版本。
                    if *probe_price > 0.0 {
                        if item.price <= 0.0 {
                            item.price = *probe_price;
                            patched_price += 1;
                        } else if item.price > *probe_price * 3.0 {
                            log::warn!(
                                "[Electron] 采集价疑似被插件面板文案污染: SKU {} 主采集={:.2} 探针={:.2}，采用探针值",
                                item.sku, item.price, *probe_price
                            );
                            item.price = *probe_price;
                            patched_price += 1;
                        }
                    }
                }
            }
            log::info!(
                    "[Electron] 列表页补充字段已合并: 划线价 {} 个, 库存 {} 个, 采集价纠偏 {} 个 \
                     （主采集 {} 个 / 探针 SKU 匹配 {} 个；探针 {} 条，其中划线价 {} 条、库存 {} 条；\
                     匹配上但探针也没取到划线价 {} 个）",
                    patched_old,
                    patched_stock,
                    patched_price,
                    items.len(),
                    matched,
                    extra_map.len(),
                    probe_with_old,
                    probe_with_stock,
                    missing_old
                );
        }
        Err(e) => {
            // 补充字段失败不应影响主采集结果，仅告警。
            log::warn!("[Electron] 列表页补充字段采集失败（不影响主流程）: {}", e);
        }
    }
}

impl ElectronCollector {
    /// 获取底层 ElectronDriver 的 Arc 引用，用于 1688 货源采集等场景。
    pub fn driver_arc(&self) -> Arc<ElectronDriver> {
        self.driver.clone()
    }

    /// 在同一会话内导航到新 URL：复用 Electron 进程、登录态和插件，不重建子进程。
    pub async fn navigate(&self, url: &str) -> Result<()> {
        let driver: &ElectronDriver = &self.driver;
        driver.open(url, &self.config.session_cookie).await?;
        wait_page_loaded(driver).await;
        *self.current_url.lock().await = url.to_string();
        log::info!("[Electron] 采集窗口已导航到新 URL: {}", url);
        Ok(())
    }

    /// 在同一个共享句柄内重启，1688 会话引用的 Arc 无需替换。
    pub async fn restart(&self) -> Result<()> {
        let config = self.config.clone();
        // 重启时恢复当前页面：跨 URL 复用会话时不应回到首个 URL。
        let current_url = self.current_url.lock().await.clone();
        let driver: &ElectronDriver = &self.driver;
        let _ = tokio::time::timeout(Duration::from_secs(5), driver.kill()).await;
        let new_driver = launch_initialized_driver(
            &config.electron_app_path,
            &current_url,
            &config.session_cookie,
            config.skip_erp_login,
        )
        .await?;
        driver.rebind(new_driver).await;
        log::info!("[Electron] 采集进程已完成自动重启并恢复原 URL");
        Ok(())
    }

    /// 阶段1：提取「当前 DOM」已渲染的商品卡片（不滚动）。
    pub async fn collect_once(&self) -> Result<Vec<RawOzonItem>> {
        let driver: &ElectronDriver = &self.driver;
        let result = driver.collect_once().await?;
        let items_json = result
            .get("items")
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default();

        let mut items: Vec<RawOzonItem> = items_json.iter().filter_map(parse_ozon_card).collect();

        patch_list_extra(driver, &mut items).await;

        log::info!("[Electron] 采集到 {} 个商品", items.len());
        Ok(items)
    }

    /// 阶段1-滚动：下滚一屏，返回滚动结果。
    /// 关键修正：stage1_scroll.js 现在返回真实滚动距离 distance；
    /// 若 distance=0 说明页面未真正滚动（插件占位/滚动失效），应视为 content_changed=false，
    /// 让 Rust 侧尽早触发停止条件，避免无意义循环。
    pub async fn scroll_once(&self) -> Result<ScrollResult> {
        let driver: &ElectronDriver = &self.driver;
        let result = driver.scroll_once().await?;
        let scrolled = result
            .get("scrolled")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let bottom = result
            .get("bottom")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let distance = result
            .get("distance")
            .and_then(|v| v.as_f64())
            .unwrap_or(0.0);
        let plugin_h = result
            .get("pluginH")
            .and_then(|v| v.as_f64())
            .unwrap_or(0.0);
        let scroll_step = result
            .get("scrollStep")
            .and_then(|v| v.as_f64())
            .unwrap_or(0.0);
        let actual_top = result
            .get("actualTop")
            .and_then(|v| v.as_f64())
            .unwrap_or(0.0);
        let target_top = result
            .get("targetTop")
            .and_then(|v| v.as_f64())
            .unwrap_or(0.0);

        log::info!(
            "[Electron] 滚动完成: scrolled={}, bottom={}, distance={:.0}, pluginH={:.0}, scrollStep={:.0}, actualTop={:.0}, targetTop={:.0}",
            scrolled, bottom, distance, plugin_h, scroll_step, actual_top, target_top
        );

        // 真正滚动过的标志：distance > 10 且 scrolled=true。
        // 有些页面 distance=0 但 scrolled=true（旧版脚本残留），统一按未滚动处理。
        let really_scrolled = scrolled && distance > 10.0;
        Ok(ScrollResult {
            bottom,
            scrolled: really_scrolled,
            content_changed: really_scrolled,
        })
    }

    /// 尝试从插件面板补全尺寸/重量/类目/品牌/销量等数据。
    /// Electron 端执行 `maozi_panel_extract.js`，返回 `{ sku: { fields } }` 结构，
    /// Rust 侧复用 CDP 方案已有的 `parse_maozi_panel_page` / `apply_maozi_panel` 进行解析。
    pub async fn enrich_maozi_panel(&self, items: &mut [RawOzonItem]) -> Result<()> {
        let driver: &ElectronDriver = &self.driver;
        let mut panel_data = Value::Object(serde_json::Map::new());
        for attempt in 1..=3 {
            match driver.enrich_maozi_panel().await {
                Ok(result) => {
                    panel_data = result
                        .get("panelData")
                        .cloned()
                        .unwrap_or(Value::Object(serde_json::Map::new()));
                    if panel_data
                        .as_object()
                        .map(|m| !m.is_empty())
                        .unwrap_or(false)
                        || attempt == 3
                    {
                        break;
                    }
                    log::warn!(
                        "[Electron][毛子ERP] 面板为空，第 {}/3 次提取，等待渲染后重试",
                        attempt
                    );
                }
                Err(e) if attempt < 3 => {
                    log::warn!("[Electron][毛子ERP] 第 {}/3 次面板提取失败: {}", attempt, e);
                }
                Err(e) => return Err(e),
            }
            tokio::time::sleep(Duration::from_millis(800)).await;
        }
        // 列表页跟卖报价分布：毛子插件那个「卖家/地区/SKU/价格」浮层的数据源，
        // 就是 Ozon 的 webSellerList composer 端点（与详情页弹层同源）。这里用独立
        // 异步探针按 SKU 抓取完整 sellers[] 并合并进面板 JSON，使 p25/p50/mean
        // 在首采入库阶段就能生效，不再恒回退「(采集价+跟卖最低价)/2」。
        // 探针内部已做单 SKU 失败隔离/去重/页面内缓存；此处失败只告警，不影响面板字段。
        match driver
            .evaluate(crate::enrichment_probes::MAOZI_FOLLOW_OFFERS_JS)
            .await
        {
            Ok(raw) => {
                // 兼容 evaluate 返回 JSON 字符串与直接返回对象两种形态。
                let offers = match raw.as_str() {
                    Some(s) => serde_json::from_str::<Value>(s).unwrap_or(Value::Null),
                    None => raw,
                };
                let mut injected = 0usize;
                if let (Some(by_sku), Some(panel)) =
                    (offers.as_object(), panel_data.as_object_mut())
                {
                    for (sku, arr) in by_sku {
                        if arr.as_array().map(|a| a.is_empty()).unwrap_or(true) {
                            continue;
                        }
                        match panel.get_mut(sku) {
                            Some(Value::Object(fields)) => {
                                fields.insert("follow_offers".to_string(), arr.clone());
                            }
                            _ => {
                                let mut fields = serde_json::Map::new();
                                fields.insert("follow_offers".to_string(), arr.clone());
                                panel.insert(sku.clone(), Value::Object(fields));
                            }
                        }
                        injected += 1;
                    }
                }
                log::info!(
                    "[Electron][毛子ERP] 列表页跟卖报价分布已合并: {} 个 SKU",
                    injected
                );
            }
            Err(e) => log::warn!(
                "[Electron][毛子ERP] 列表页跟卖报价探针失败（不影响已有面板字段）: {}",
                e
            ),
        }
        let map = crate::collectors::parse_maozi_panel_page(&panel_data);

        let mut matched = 0usize;
        let mut missing = 0usize;
        for item in items.iter_mut() {
            if item.sku == 0 {
                missing += 1;
                log::warn!("[Electron][毛子ERP] 面板补全失败: SKU 为 0");
                continue;
            }
            if let Some(data) = map.get(&item.sku) {
                crate::collectors::apply_maozi_panel(item, data);
                matched += 1;
                let ad_pct = item.maozi.as_ref().map(|m| m.ad_spend_ratio).unwrap_or(0.0);
                let comms = item
                    .maozi
                    .as_ref()
                    .map(|m| {
                        if m.rfbs_commission_rates.is_empty() {
                            String::from("无")
                        } else {
                            m.rfbs_commission_rates
                                .iter()
                                .map(|r| format!("{:.1}%", r * 100.0))
                                .collect::<Vec<_>>()
                                .join(",")
                        }
                    })
                    .unwrap_or_else(|| String::from("无"));
                log::info!(
                    "[Electron][毛子ERP] SKU {} 面板数据已应用: weight={:.3}kg, dims={:.1}x{:.1}x{:.1}cm, category={}, 广告率={:.2}%, rFBS佣金=[{}]",
                    item.sku,
                    item.weight_kg,
                    item.length_cm,
                    item.width_cm,
                    item.height_cm,
                    item.category_name,
                    ad_pct * 100.0,
                    comms
                );
            } else {
                log::warn!(
                    "[Electron][毛子ERP] SKU {}, missing {} 面板数据未找到",
                    item.sku,
                    missing
                );
                missing += 1;
            }
        }

        log::info!(
            "[Electron][毛子ERP] 面板补全完成: 命中 {} 个 SKU, 未匹配 {} 个, 面板总条目 {} 个",
            matched,
            missing,
            map.len()
        );

        Ok(())
    }

    /// 获取当前 session 的 Cookie。
    pub async fn get_cookies(&self) -> Result<String> {
        let driver: &ElectronDriver = &self.driver;
        let result = driver.get_cookies().await?;
        let cookies = result
            .get("cookies")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        Ok(cookies)
    }

    /// 关闭采集窗口与 Electron 实例。
    pub async fn close(&self) -> Result<()> {
        log::info!("[Electron] 关闭采集窗口和 Electron 实例");
        let driver: &ElectronDriver = &self.driver;
        driver.kill().await
    }
}

/// 为 ElectronCollector 实现 ProductCollector 端口（采集 / 滚动 / 拦截检测 / 关闭）。
#[async_trait::async_trait]
impl ProductCollector for ElectronCollector {
    async fn collect_once(&self) -> Result<Vec<RawOzonItem>> {
        self.collect_once().await
    }

    async fn is_intercept_page(&self) -> bool {
        // Electron 方案暂不实现风控页检测，返回 false
        false
    }

    async fn scroll_once(&self) -> Result<ScrollResult> {
        self.scroll_once().await
    }

    async fn scroll_once_wheel(&self, _delta_y: f64) -> Result<ScrollResult> {
        // Electron 方案暂不支持虚拟滚动兜底，降级为普通滚动
        self.scroll_once().await
    }

    async fn run_probe(&self, js: &str) -> Result<serde_json::Value> {
        let driver: &ElectronDriver = &self.driver;
        driver.evaluate(js).await
    }

    async fn navigate(&self, url: &str, _cookie: &str) -> Result<()> {
        ElectronCollector::navigate(self, url).await
    }

    async fn restart(&self) -> Result<()> {
        ElectronCollector::restart(self).await
    }

    async fn close(&mut self) {
        // 必须委托给固有 close(&self)，不能写 self.close()：
        // 在 &mut self 的 trait 方法里，self.close() 会优先解析回本 trait 方法（&mut self 0 次 autoref 胜出），
        // 导致无限递归 → 栈溢出 abort。用完全限定语法显式调用固有方法断开递归。
        let _ = ElectronCollector::close(&*self).await;
    }
}

/// 为 ElectronCollector 实现 PageEnricher 端口（页面数据补全）。
#[async_trait::async_trait]
impl PageEnricher for ElectronCollector {
    async fn enrich_maozi_panel(&self, items: &mut [RawOzonItem]) {
        if let Err(e) = self.enrich_maozi_panel(items).await {
            log::warn!("[Electron] enrich_maozi_panel 失败: {}", e);
        }
    }

    async fn enrich_follow(&self, _item: &mut RawOzonItem) {
        // Electron 方案暂不支持跟卖数补全
        log::warn!("[Electron] enrich_follow 暂未实现");
    }

    async fn enrich_sku3(&self, _item: &mut RawOzonItem) {
        // Electron 方案暂不支持 sku3 API 补全
        log::warn!("[Electron] enrich_sku3 暂未实现");
    }

    async fn enrich_detail(&self, _item: &mut RawOzonItem) {
        // Electron 方案暂不支持详情页补全
        log::warn!("[Electron] enrich_detail 暂未实现");
    }

    async fn enrich_size_weight(&self, _item: &mut RawOzonItem) {
        // Electron 方案暂不支持尺寸/重量补全
        log::warn!("[Electron] enrich_size_weight 暂未实现");
    }
}

/// 为 ElectronCollector 实现 OverlayNotifier 端口（页面状态浮层）。
#[async_trait::async_trait]
impl OverlayNotifier for ElectronCollector {
    async fn set_visible(&self, _enabled: bool) {
        // Electron 方案暂不支持页面状态浮层
        log::warn!("[Electron] set_visible 暂未实现");
    }

    async fn update(&self, _step: &str) {
        // Electron 方案暂不支持页面状态浮层
        log::warn!("[Electron] update 暂未实现");
    }
}

#[cfg(test)]
#[path = "tests_electron_collector.rs"]
mod tests_electron_collector;
