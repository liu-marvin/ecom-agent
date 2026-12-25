//! Electron 采集器：通过 ElectronDriver 驱动采集窗口，提取 Ozon 商品数据。
//!
//! 与 CDP Collector 的对比：
//! - CDP Collector：直接通过 Chrome DevTools Protocol 控制本机 Chrome，执行 JS 提取 DOM。
//! - Electron Collector：通过 JSON-RPC over stdio 控制 Electron 应用，由 Electron 执行 JS。
//! - 两者共享相同的数据结构（RawOzonItem）和采集逻辑，可在配置中切换。

use crate::browser_driver::BrowserDriver;
use crate::collector_port::{OverlayNotifier, PageEnricher, ProductCollector};
use crate::collectors::{RawOzonItem, ScrollResult, SourceStatus};
use crate::electron_driver::ElectronDriver;
use anyhow::{anyhow, Result};
use serde_json::Value;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::Mutex;

/// 会话重启后恢复滚动位置的共享探针（与 EgoLite 桥接器注入同源）。
const SCROLL_RESTORE_JS: &str = include_str!("../shared/js/scroll_restore.js");

/// Electron 采集器：持有 ElectronDriver 实例。
/// 由调用方（run_task）逐步编排：collect_once → scroll_once → 循环。
pub struct ElectronCollector {
    /// 统一浏览器驱动（Electron / EgoLite 同接口）。
    driver: Arc<dyn BrowserDriver>,
    /// Electron 专用：原地换子进程连接（rebind）所需的具柄。
    /// EgoLite 模式下为 None；重启走 trait 的 restart_session()。
    electron_rebind_handle: Option<Arc<ElectronDriver>>,
    config: ElectronSessionConfig,
    /// 当前页面 URL：跨 URL 复用会话时用于重启后恢复当前页面。
    current_url: Arc<Mutex<String>>,
    /// 是否执行「列表页跟卖报价分布」探针（由任务的 price_basis 决定）。
    /// 默认 true：enrichment 等非任务路径保持既有行为不变。
    follow_offers_enabled: AtomicBool,
    last_enrich_error: std::sync::Mutex<Option<String>>,
    /// 最近一次成功滚动后的 scrollTop：会话重启后页面归零，用于恢复位置，
    /// 避免重扫已采区域触发「连续无新增」误判停止。
    last_scroll_top: Arc<AtomicI64>,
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
    let total_started = std::time::Instant::now();
    // 启动 Electron 应用（stdio 模式：隐藏窗口，纯命令行控制）
    let launch_started = std::time::Instant::now();
    let driver = ElectronDriver::launch(electron_app_path, true).await?;
    crate::log_latency("-", "Electron进程启动", launch_started, "");

    // 健康检查：首次启动（含二进制下载/签名自愈）可能较慢，改用重试轮询而非单次短超时
    let health_started = std::time::Instant::now();
    let mut health_ok = false;
    let mut health_attempts = 0usize;
    for attempt in 1..=20 {
        health_attempts = attempt;
        match tokio::time::timeout(Duration::from_secs(3), driver.ping()).await {
            Ok(Ok(_)) => {
                health_ok = true;
                break;
            }
            Ok(Err(e)) => log::debug!("[Ozon采集] 健康检查第 {} 次失败: {}", attempt, e),
            Err(_) => log::debug!("[Ozon采集] 健康检查第 {} 次超时", attempt),
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    crate::log_latency(
        "-",
        "Electron健康检查",
        health_started,
        &format!(
            "结果={} 轮询次数={}",
            if health_ok { "通过" } else { "失败" },
            health_attempts
        ),
    );
    if health_ok {
        log::info!("[Ozon采集] 应用健康检查通过");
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
        let login_started = std::time::Instant::now();
        match crate::config::maozi_credentials() {
            Some((phone, password)) => {
                log::info!("[毛子ERP] 检测到账号配置，开始自动登录（前置校验）...");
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
                            crate::log_latency(
                                "-",
                                "ERP登录",
                                login_started,
                                &format!("结果=成功 已登录={}", already),
                            );
                            if already {
                                log::info!("[毛子ERP] 检测到已登录状态，跳过登录流程");
                            } else {
                                log::info!("[毛子ERP] 自动登录成功（耗时 {}s）", elapsed);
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
        log::info!("[毛子ERP] skip_erp_login=true，跳过自动登录（enrichment 路径）");
    }

    // 打开采集窗口并导航到目标 URL
    let open_started = std::time::Instant::now();
    let open_result = driver.open(url, session_cookie).await?;
    log::info!("[Ozon采集] 采集窗口已打开: {:?}", open_result);
    crate::log_latency("-", "采集窗口打开与Cookie注入", open_started, "");

    let first_screen_started = std::time::Instant::now();
    wait_page_loaded(&driver).await;
    crate::log_latency("-", "首屏等待wait_page_loaded", first_screen_started, "");

    crate::log_latency("-", "Electron就绪总耗时", total_started, "");
    Ok(driver)
}

/// 等待首屏商品链接出现（轻量 evaluate 探针，不使用全 DOM 扫描的 collect_once RPC）。
/// 20 轮 × 300ms ≈ 6s 上界；失败不阻断，后续 collect_once 还会再抓一次。
async fn wait_page_loaded(driver: &dyn BrowserDriver) {
    log::info!("[Ozon采集] 等待页面加载完成...");
    const READY_PROBE: &str = "document.readyState === 'complete' && document.querySelectorAll('a[href*=\"/product/\"]').length > 0";
    for i in 1..=20 {
        match driver.evaluate(READY_PROBE).await {
            Ok(v) => {
                // Electron evaluate 通常返回 bool；兼容个别版本回传字符串 "true"。
                let ready = v.as_bool() == Some(true) || v.as_str() == Some("true");
                log::info!("[Ozon采集] 页面状态检测（第 {} 次）: ready={}", i, ready);
                if ready {
                    log::info!("[Ozon采集] 页面已加载完成（第 {} 次检测）", i);
                    return;
                }
            }
            Err(e) => {
                log::warn!("[Ozon采集] 就绪探测失败: {} (第 {} 次)", e, i);
            }
        }
        tokio::time::sleep(Duration::from_millis(300)).await;
    }
    log::warn!("[Ozon采集] 页面约 6 秒内未检测到首屏商品链接，按当前页面继续采集");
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
    let driver_arc: Arc<ElectronDriver> = Arc::new(driver);
    // Electron 模式保留具柄用于原地 rebind；与 driver 指向同一实例。
    let electron_rebind_handle = Some(driver_arc.clone());
    let driver: Arc<dyn BrowserDriver> = driver_arc;
    Ok(ElectronCollector {
        driver,
        electron_rebind_handle,
        current_url: Arc::new(Mutex::new(url.to_string())),
        config,
        follow_offers_enabled: AtomicBool::new(true),
        last_enrich_error: std::sync::Mutex::new(None),
        last_scroll_top: Arc::new(AtomicI64::new(0)),
    })
}

/// 以任意 `BrowserDriver`（如 EgoLite）构造采集器。EgoLite 免登录，打开页面即可。
pub async fn open_collector_with_driver(
    driver: Arc<dyn BrowserDriver>,
    url: &str,
) -> Result<ElectronCollector> {
    driver.open(url, "").await?;
    Ok(ElectronCollector {
        driver,
        electron_rebind_handle: None,
        current_url: Arc::new(Mutex::new(url.to_string())),
        config: ElectronSessionConfig {
            electron_app_path: String::new(),
            session_cookie: String::new(),
            skip_erp_login: true,
        },
        follow_offers_enabled: AtomicBool::new(true),
        last_enrich_error: std::sync::Mutex::new(None),
        last_scroll_top: Arc::new(AtomicI64::new(0)),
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
                    "[Ozon采集] 汇率未就绪，人民币价格 {:.2} 无法折算成卢布，按原值使用",
                    value
                );
                value
            }
        }
        other => {
            log::warn!(
                "[Ozon采集] 未支持的页面展示币种 '{}'，价格 {:.2} 按原值使用",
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
    // 发货区域（stage1_collect.js 提取）：供采集阶段中国跨境准入过滤与前端徽章使用。
    let delivery_scope = item_json
        .get("delivery_scope")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let origin_country = item_json
        .get("origin_country")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let delivery_text = item_json
        .get("delivery_text")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();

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
        delivery_scope,
        origin_country,
        delivery_text,
        has_cn_cross_border_seller: false,
        source_status: SourceStatus::Pending,
        plugin_weight_kg: 0.0,
        plugin_length_cm: 0.0,
        plugin_width_cm: 0.0,
        plugin_height_cm: 0.0,
        maozi: None,
        maozi_panel_state: crate::collectors::MaoziPanelState::NotChecked,
        pdp: None,
        available_stock: -1,
    })
}

/// 用列表页补充字段探针（`EXTRACT_OZON_LIST_EXTRA_JS`）回填划线价与库存。
///
/// 新增字段放在探针里而不是 `stage1_collect.js`：后者内置在 Electron app 内，
/// 改它必须重新打包应用；本探针经 evaluate 传入，改完立即生效。
/// 探测失败不影响主采集结果，仅告警。
async fn patch_list_extra(driver: &dyn BrowserDriver, items: &mut [RawOzonItem]) -> Result<(), String> {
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
                    "[Ozon采集] 列表页补充字段探针返回 ok=false: {} {}",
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
                    let old_price = price_to_rub(
                        it.get("old_price").and_then(|x| x.as_f64()).unwrap_or(0.0),
                        probe_cur,
                    );
                    let stock = it.get("stock").and_then(|x| x.as_i64()).unwrap_or(-1);
                    let price = price_to_rub(
                        it.get("price").and_then(|x| x.as_f64()).unwrap_or(0.0),
                        probe_cur,
                    );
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
                                "[Ozon采集] 采集价疑似被插件面板文案污染: SKU {} 主采集={:.2} 探针={:.2}，采用探针值",
                                item.sku, item.price, *probe_price
                            );
                            item.price = *probe_price;
                            patched_price += 1;
                        }
                    }
                }
            }
            log::info!(
                    "[Ozon采集] 列表页补充字段已合并: 划线价 {} 个, 库存 {} 个, 采集价纠偏 {} 个 \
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
            // 普通失败不影响主采集结果，仅告警；但渲染进程假死意味着页面已失效，
            // 必须向上透传让编排器触发会话重启，否则后续轮次会在空白/挂起页上空转。
            let msg = e.to_string();
            if crate::application::collection_orchestrator::CollectionOrchestrator::is_renderer_hung_error(&msg) {
                return Err(format!("列表页补充字段采集触发渲染进程假死: {}", msg));
            }
            log::warn!("[Ozon采集] 列表页补充字段采集失败（不影响主流程）: {}", msg);
        }
    }
    Ok(())
}

impl ElectronCollector {
    /// 获取底层驱动的统一 Arc 引用，用于 1688/拼多多货源采集复用同一会话。
    pub fn driver_arc(&self) -> Arc<dyn BrowserDriver> {
        self.driver.clone()
    }

    /// 在同一会话内导航到新 URL：复用 Electron 进程、登录态和插件，不重建子进程。
    /// - 切换到新 URL：归零 last_scroll_top，避免把上一 URL 的滚动位置带到新页面；
    /// - 同 URL 再次导航（主动重建页面）：清空堆积 DOM 与毛子 widget，并尽力恢复滚动位置。
    pub async fn navigate(&self, url: &str) -> Result<()> {
        let driver: &dyn BrowserDriver = self.driver.as_ref();
        let is_same_url = self.current_url.lock().await.as_str() == url;
        let restore_target = if is_same_url {
            self.last_scroll_top.load(Ordering::Relaxed)
        } else {
            self.last_scroll_top.store(0, Ordering::Relaxed);
            0
        };
        driver.open(url, &self.config.session_cookie).await?;
        wait_page_loaded(driver).await;
        *self.current_url.lock().await = url.to_string();
        if restore_target > 0 {
            self.restore_scroll_position_to(restore_target).await;
        }
        log::info!(
            "[Ozon采集] 采集窗口已导航到{} URL: {}（恢复位置={}）",
            if is_same_url { "同 URL 重建" } else { "新" },
            url,
            restore_target
        );
        Ok(())
    }

    /// 在同一个共享句柄内重启，1688 会话引用的 Arc 无需替换。
    ///
    /// Electron：kill → 重启子进程 → rebind（保持共享 Arc 句柄不变）。
    /// EgoLite：走 trait 的 restart_session() 重建持久化会话。
    pub async fn restart(&self) -> Result<()> {
        if let Some(handle) = &self.electron_rebind_handle {
            let config = self.config.clone();
            // 重启时恢复当前页面：跨 URL 复用会话时不应回到首个 URL。
            let current_url = self.current_url.lock().await.clone();
            let _ = tokio::time::timeout(Duration::from_secs(5), handle.kill()).await;
            let new_driver = launch_initialized_driver(
                &config.electron_app_path,
                &current_url,
                &config.session_cookie,
                config.skip_erp_login,
            )
            .await?;
            handle.rebind(new_driver).await;
            log::info!("[Ozon采集] 采集进程已完成自动重启并恢复原 URL");
        } else {
            self.driver.restart_session().await?;
            // EgoLite 重建会话后重新打开当前页面，保持 URL 连续。
            let current_url = self.current_url.lock().await.clone();
            if !current_url.is_empty() {
                self.driver.open(&current_url, "").await?;
                // 给新打开的 Ozon 页面与毛子插件留出短暂渲染初始化窗口。
                tokio::time::sleep(Duration::from_millis(1500)).await;
            }
            log::info!("[EgoLite] 采集会话已完成重启并恢复原 URL");
        }
        self.restore_scroll_position().await;
        Ok(())
    }

    /// 会话重建后尽力恢复重启前的滚动位置：页面归零后若继续从头扫描，
    /// 已记录的 seen 会让「连续无新增」误触发停止，无法回到原进度。
    async fn restore_scroll_position(&self) {
        let target = self.last_scroll_top.load(Ordering::Relaxed);
        self.restore_scroll_position_to(target).await;
    }

    /// 逐步滚回指定位置，每步派发滚动事件等待 Ozon 懒加载增高页面。
    async fn restore_scroll_position_to(&self, target: i64) {
        if target <= 0 {
            return;
        }
        let driver: &dyn BrowserDriver = self.driver.as_ref();
        let inject = format!("globalThis.__APT_RESTORE_TARGET__ = {target};");
        if let Err(e) = driver.evaluate(&inject).await {
            log::warn!("[Ozon采集] 注入滚动恢复目标失败: {}", e);
            return;
        }
        match driver.evaluate(SCROLL_RESTORE_JS).await {
            Ok(raw) => log::info!("[Ozon采集] 滚动位置恢复: target={} result={}", target, raw),
            Err(e) => log::warn!("[Ozon采集] 滚动位置恢复失败: {}", e),
        }
    }

    /// 阶段1：提取「当前 DOM」已渲染的商品卡片（不滚动）。
    pub async fn collect_once(&self) -> Result<Vec<RawOzonItem>> {
        let driver: &dyn BrowserDriver = self.driver.as_ref();
        let result = driver.collect_once().await?;
        let items_json = result
            .get("items")
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default();

        let mut items: Vec<RawOzonItem> = items_json.iter().filter_map(parse_ozon_card).collect();

        patch_list_extra(driver, &mut items)
            .await
            .map_err(|e| anyhow::anyhow!("{}", e))?;

        log::info!("[Ozon采集] 采集到 {} 个商品", items.len());
        Ok(items)
    }

    /// 阶段1-滚动：下滚一屏，返回滚动结果。
    /// 关键修正：stage1_scroll.js 现在返回真实滚动距离 distance；
    /// 若 distance=0 说明页面未真正滚动（插件占位/滚动失效），应视为 content_changed=false，
    /// 让 Rust 侧尽早触发停止条件，避免无意义循环。
    pub async fn scroll_once(&self) -> Result<ScrollResult> {
        let driver: &dyn BrowserDriver = self.driver.as_ref();
        let result = driver.scroll_once().await?;
        let parsed = Self::parse_scroll_result(&result);
        self.record_scroll_top(&result, &parsed);
        Ok(parsed)
    }

    /// 记录真实到达的 scrollTop，供会话重启后恢复滚动位置。
    fn record_scroll_top(&self, raw: &Value, parsed: &ScrollResult) {
        if !parsed.scrolled && !parsed.bottom {
            return;
        }
        if let Some(top) = raw.get("actualTop").and_then(|v| v.as_f64()) {
            if top >= 0.0 {
                self.last_scroll_top.store(top as i64, Ordering::Relaxed);
            }
        }
    }

    /// 解析滚动探针返回的统一结构，供 `scroll_once` 与 `scroll_once_wheel` 复用。
    fn parse_scroll_result(result: &Value) -> ScrollResult {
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
            "[Ozon采集] 滚动完成: scrolled={}, bottom={}, distance={:.0}, pluginH={:.0}, scrollStep={:.0}, actualTop={:.0}, targetTop={:.0}",
            scrolled, bottom, distance, plugin_h, scroll_step, actual_top, target_top
        );

        // 真正滚动过的标志：distance > 10 且 scrolled=true。
        // 有些页面 distance=0 但 scrolled=true（旧版脚本残留），统一按未滚动处理。
        let really_scrolled = scrolled && distance > 10.0;
        ScrollResult {
            bottom,
            scrolled: really_scrolled,
            content_changed: really_scrolled,
        }
    }

    /// 尝试从插件面板补全尺寸/重量/类目/品牌/销量等数据。
    /// Electron 端执行 `maozi_panel_extract.js`，返回 `{ widgets_found: N, data: { sku: { fields } } }`，
    /// Rust 侧读取 `widgets_found` 区分"插件未渲染"(0)和"插件渲染但无有效数据"(>0)。
    /// 返回 `(panel_data, widgets_found)` 元组，供上游决定重试/丢弃策略。
    pub async fn enrich_maozi_panel(&self, items: &mut [RawOzonItem]) -> Result<(Value, usize)> {
        let total_started = std::time::Instant::now();
        let driver: &dyn BrowserDriver = self.driver.as_ref();
        let mut panel_data = Value::Object(serde_json::Map::new());
        let mut widgets_found = 0usize;
        let extract_started = std::time::Instant::now();
        let mut panel_attempts = 0usize;

        // 单次提取：读 widgets_found + data，返回是否拿到有效面板数据。
        // 「有效」指解析后至少有一个 SKU 的字段不是占位符（parse 层已过滤 "--"）。
        let extract_once = |panel_data: &Value| -> bool {
            !crate::collectors::parse_maozi_panel_page(panel_data).is_empty()
        };

        for attempt in 1..=3 {
            panel_attempts = attempt;
            match driver.enrich_maozi_panel().await {
                Ok(result) => {
                    let panel_result = result
                        .get("panelData")
                        .cloned()
                        .unwrap_or(Value::Object(serde_json::Map::new()));
                    widgets_found = panel_result
                        .get("widgets_found")
                        .and_then(|v| v.as_u64())
                        .unwrap_or(0) as usize;
                    panel_data = panel_result
                        .get("data")
                        .cloned()
                        .unwrap_or(Value::Object(serde_json::Map::new()));
                    // widget 没渲染 → 等渲染；widget 渲染了但数据全占位 → 由下方短轮询处理。
                    if widgets_found > 0 || attempt == 3 {
                        break;
                    }
                    log::warn!(
                        "[毛子ERP] 插件未渲染 (widgets_found=0)，第 {}/3 次提取，等待渲染后重试",
                        attempt
                    );
                }
                Err(e) if attempt < 3 => {
                    log::warn!("[毛子ERP] 第 {}/3 次面板提取失败: {}", attempt, e);
                }
                Err(e) => return Err(e),
            }
            tokio::time::sleep(Duration::from_millis(800)).await;
        }

        // 短轮询兜底：widget 已渲染但数据仍是占位符时，按配置做少量快速重试。
        // 毛子插件卡片进视口后异步填数据，常几百 ms 内就绪；这里只兜住「快速填充」，
        // 慢场景交给跨轮 defer（不写 seen，下一轮滚动进视口后重采），不在此长等。
        let (poll_delay_ms, poll_max) = crate::config::source_maozi_fill_poll();
        if widgets_found > 0 && !extract_once(&panel_data) && poll_delay_ms > 0 && poll_max > 0 {
            for _ in 0..poll_max {
                tokio::time::sleep(Duration::from_millis(poll_delay_ms)).await;
                match driver.enrich_maozi_panel().await {
                    Ok(result) => {
                        let pr = result
                            .get("panelData")
                            .cloned()
                            .unwrap_or(Value::Object(serde_json::Map::new()));
                        panel_data = pr
                            .get("data")
                            .cloned()
                            .unwrap_or(Value::Object(serde_json::Map::new()));
                        if extract_once(&panel_data) {
                            break;
                        }
                    }
                    Err(e) => {
                        log::warn!("[毛子ERP] 数据填充轮询提取失败: {}", e);
                    }
                }
            }
        }
        // 每屏等待策略：本屏所有 SKU 的面板数据就绪后才进入三态判定，
        // 避免网络慢/懒加载时拿到不完整数据。超时未就绪的仍按 Absent 处理，
        // 由下游 DeferNotLoaded 下轮重采（不丢弃、不按未知放行）。
        let (wait_all, timeout_ms, interval_ms) = crate::config::source_maozi_wait_all();
        if wait_all {
            let wait_started = std::time::Instant::now();
            let mut polls = 0usize;
            loop {
                let ready_map = crate::collectors::parse_maozi_panel_page(&panel_data);
                let missing = items
                    .iter()
                    .filter(|i| i.sku != 0 && !ready_map.contains_key(&i.sku))
                    .count();
                if missing == 0 {
                    break;
                }
                if wait_started.elapsed() >= Duration::from_millis(timeout_ms) {
                    log::warn!(
                        "[毛子ERP] 本屏面板等待超时（{}ms），仍有 {} 个 SKU 未就绪，按未加载处理下轮重采",
                        timeout_ms,
                        missing
                    );
                    break;
                }
                tokio::time::sleep(Duration::from_millis(interval_ms)).await;
                polls += 1;
                match driver.enrich_maozi_panel().await {
                    Ok(result) => {
                        let pr = result
                            .get("panelData")
                            .cloned()
                            .unwrap_or_else(|| Value::Object(serde_json::Map::new()));
                        let found = pr
                            .get("widgets_found")
                            .and_then(|v| v.as_u64())
                            .unwrap_or(0) as usize;
                        if found > widgets_found {
                            widgets_found = found;
                        }
                        panel_data = pr
                            .get("data")
                            .cloned()
                            .unwrap_or_else(|| Value::Object(serde_json::Map::new()));
                    }
                    Err(e) => {
                        if crate::application::collection_orchestrator::CollectionOrchestrator::is_renderer_hung_error(&e.to_string()) {
                            return Err(e);
                        }
                        log::warn!("[毛子ERP] 面板等待轮询失败: {}", e);
                    }
                }
            }
            crate::log_latency(
                "-",
                "毛子面板等待就绪",
                wait_started,
                &format!(
                    "轮询={} 超时={}ms 间隔={}ms 耗时={}ms",
                    polls,
                    timeout_ms,
                    interval_ms,
                    wait_started.elapsed().as_millis()
                ),
            );
        }
        crate::log_latency(
            "-",
            "毛子面板提取含重试",
            extract_started,
            &format!(
                "重试次数={} widgets_found={} 卡片数={}",
                panel_attempts,
                widgets_found,
                items.len()
            ),
        );
        // 列表页跟卖报价分布：毛子插件那个「卖家/地区/SKU/价格」浮层的数据源，
        // 就是 Ozon 的 webSellerList composer 端点（与详情页弹层同源）。这里用独立
        // 异步探针按 SKU 抓取完整 sellers[] 并合并进面板 JSON，使 p25/p50/mean
        // 在首采入库阶段就能生效，不再恒回退「(采集价+跟卖最低价)/2」。
        // 探针内部已做单 SKU 失败隔离/去重/页面内缓存；此处失败只告警，不影响面板字段。
        // 由任务的 price_basis 决定：默认 collection_price 口径不消费 follow_offers，
        // 跳过整段探针（含页面内 fetch），避免拖慢主采集关键路径。
        let probe_started = std::time::Instant::now();
        if self.follow_offers_enabled.load(Ordering::Relaxed) {
            // 只把本屏 tiles 且毛子面板已就绪的 SKU 注入白名单，既减少 70%+ 无效跟卖请求，
            // 也防止仅含 follow_offers 的空壳对象把未加载面板的卡片误标为 Present + 0 销量。
            let pre_map = crate::collectors::parse_maozi_panel_page(&panel_data);
            let skus: Vec<String> = items
                .iter()
                .filter(|i| i.sku != 0 && pre_map.contains_key(&i.sku))
                .map(|i| i.sku.to_string())
                .collect();
            if skus.is_empty() {
                log::info!(
                    "[毛子ERP] 本屏暂无已就绪毛子面板 SKU，跳过列表页跟卖报价探针"
                );
                crate::log_latency(
                    "-",
                    "跟卖探针",
                    probe_started,
                    "执行=否 原因=本屏暂无已就绪毛子面板",
                );
            } else {
                let allow = serde_json::to_string(&skus).unwrap_or_else(|_| "[]".to_string());
                let script = format!(
                    "window.__MZ_SKUS_ONLY__ = {};\n{}",
                    allow,
                    crate::enrichment_probes::MAOZI_FOLLOW_OFFERS_JS
                );
                match driver.evaluate(&script).await {
                    Ok(raw) => {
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
                                if let Some(Value::Object(fields)) = panel.get_mut(sku) {
                                    fields.insert("follow_offers".to_string(), arr.clone());
                                    injected += 1;
                                }
                            }
                        }
                        log::info!(
                            "[毛子ERP] 列表页跟卖报价分布已合并: {} 个 SKU",
                            injected
                        );
                    }
                    Err(e) => {
                        let msg = e.to_string();
                        if crate::application::collection_orchestrator::CollectionOrchestrator::is_renderer_hung_error(&msg) {
                            log::warn!(
                                "[毛子ERP] 跟卖探针触发渲染进程假死，上报以重启会话: {}",
                                msg
                            );
                            return Err(e);
                        }
                        log::warn!(
                            "[毛子ERP] 列表页跟卖报价探针失败（不影响已有面板字段）: {}",
                            msg
                        );
                    }
                }
                crate::log_latency(
                    "-",
                    "跟卖探针",
                    probe_started,
                    &format!("执行=是 注入SKU数={}", skus.len()),
                );
            }
        } else {
            log::info!("[毛子ERP] price_basis=collection_price，跳过列表页跟卖报价探针");
            crate::log_latency(
                "-",
                "跟卖探针",
                probe_started,
                "执行=否 原因=price_basis=collection_price",
            );
        }
        let map = crate::collectors::parse_maozi_panel_page(&panel_data);

        let mut matched = 0usize;
        let mut missing = 0usize;
        for item in items.iter_mut() {
            if item.sku == 0 {
                item.maozi_panel_state = crate::collectors::MaoziPanelState::Absent;
                missing += 1;
                log::warn!("[毛子ERP] 面板补全失败: SKU 为 0");
                continue;
            }
            if let Some(data) = map.get(&item.sku) {
                // 只有真正解析到有效面板（占位符 "--" 已被 parse 层过滤）才算 Present。
                item.maozi_panel_state = crate::collectors::MaoziPanelState::Present;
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
                    "[毛子ERP] SKU {} 面板数据已应用: weight={:.3}kg, dims={:.1}x{:.1}x{:.1}cm, category={}, 广告率={:.2}%, rFBS佣金=[{}]",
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
                // widget 渲染了但该 SKU 数据未填充（懒加载常见）：标记 Absent，
                // 让下游延迟到下一轮滚动（卡片进视口后再填数据）时重采。
                item.maozi_panel_state = crate::collectors::MaoziPanelState::Absent;
                log::warn!(
                    "[毛子ERP] SKU {}, missing {} 面板数据未找到（懒加载未就绪，下轮重采）",
                    item.sku,
                    missing
                );
                missing += 1;
            }
        }

        log::info!(
            "[毛子ERP] 面板补全完成: 命中 {} 个 SKU, 未匹配 {} 个, 面板总条目 {} 个",
            matched,
            missing,
            map.len()
        );
        crate::log_latency(
            "-",
            "毛子面板补全总耗时",
            total_started,
            &format!("命中={} 未匹配={} 面板条目={}", matched, missing, map.len()),
        );

        Ok((panel_data, widgets_found))
    }

    /// 游标驱动发现层：按 Ozon 列表 JSON 路径取一页商品与下一页游标。
    /// 复用 `parse_ozon_card` 保证与旧 wheel 链路产出的 `RawOzonItem` 同构。
    pub async fn collect_api_page(&self, path: &str) -> Result<(Vec<RawOzonItem>, Option<String>)> {
        let driver: &dyn BrowserDriver = self.driver.as_ref();
        let raw = driver.collect_api(path).await?;
        if raw.get("ok").and_then(|v| v.as_bool()) == Some(false) {
            let err = raw
                .get("error")
                .and_then(|v| v.as_str())
                .unwrap_or("未知错误");
            anyhow::bail!("游标接口采集失败: {err}");
        }
        let items: Vec<RawOzonItem> = raw
            .get("items")
            .and_then(|v| v.as_array())
            .map(|a| a.iter().filter_map(parse_ozon_card).collect())
            .unwrap_or_default();
        let next = raw
            .get("nextPage")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        Ok((items, next))
    }

    /// PDP 面板补全：逐个打开商品详情页，读取 `.mz-widget-product` 并复用现有面板解析规则。
    /// 返回命中面板的 SKU 数；控制权交还用户或渲染进程假死时立即上报终止。
    pub async fn enrich_maozi_panel_pdp(&self, items: &mut [RawOzonItem]) -> Result<usize> {
        let driver: &dyn BrowserDriver = self.driver.as_ref();
        let mut matched = 0usize;
        for item in items.iter_mut() {
            if item.sku == 0 || item.url.is_empty() {
                item.maozi_panel_state = crate::collectors::MaoziPanelState::Absent;
                continue;
            }
            let pdp_url = item.url.split('?').next().unwrap_or(&item.url);
            if let Err(e) = driver.open_pdp(pdp_url).await {
                let msg = e.to_string();
                if crate::application::collection_orchestrator::CollectionOrchestrator::is_control_handed_off_error(&msg)
                    || crate::application::collection_orchestrator::CollectionOrchestrator::is_renderer_hung_error(&msg)
                {
                    return Err(e);
                }
                log::warn!("[毛子ERP][PDP] 打开失败 sku={}: {}", item.sku, msg);
                item.maozi_panel_state = crate::collectors::MaoziPanelState::Absent;
                continue;
            }
            let panel_data = self.read_pdp_panel(driver, item.sku).await;
            if let Some(data) =
                crate::collectors::parse_maozi_panel_page(&panel_data).remove(&item.sku)
            {
                item.maozi_panel_state = crate::collectors::MaoziPanelState::Present;
                crate::collectors::apply_maozi_panel(item, &data);
                matched += 1;
            } else {
                item.maozi_panel_state = crate::collectors::MaoziPanelState::Absent;
                log::warn!("[毛子ERP][PDP] 面板未就绪 sku={}", item.sku);
            }
        }
        Ok(matched)
    }

    /// 读取当前 PDP 的毛子面板 JSON，最多重试两次等待插件异步填充。
    async fn read_pdp_panel(&self, driver: &dyn BrowserDriver, sku: i64) -> Value {
        for attempt in 0..2 {
            if attempt > 0 {
                tokio::time::sleep(std::time::Duration::from_millis(400 * attempt as u64)).await;
            }
            if let Ok(raw) = driver.fetch_pdp_panel().await {
                let found = raw
                    .get("widgets_found")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(0);
                let data = raw.get("data").cloned().unwrap_or(Value::Null);
                if found > 0 && data.get(sku.to_string()).is_some() {
                    return data;
                }
            }
        }
        Value::Null
    }

    /// 获取当前 session 的 Cookie。
    pub async fn get_cookies(&self) -> Result<String> {
        let driver: &dyn BrowserDriver = self.driver.as_ref();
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
        log::info!("[Ozon采集] 关闭采集窗口和浏览器实例");
        let driver: &dyn BrowserDriver = self.driver.as_ref();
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

    async fn scroll_once_wheel(&self, delta_y: f64) -> Result<ScrollResult> {
        // 原生鼠标滚轮输入（EgoLite: page.cdp mouseWheel；Electron: sendInputEvent），
        // 不再是降级为 JS 直接设置 scrollTop 的假 wheel。
        let driver: &dyn BrowserDriver = self.driver.as_ref();
        let result = driver.scroll_wheel(delta_y).await?;
        let parsed = Self::parse_scroll_result(&result);
        self.record_scroll_top(&result, &parsed);
        Ok(parsed)
    }

    async fn run_probe(&self, js: &str) -> Result<serde_json::Value> {
        let driver: &dyn BrowserDriver = self.driver.as_ref();
        driver.evaluate(js).await
    }

    async fn navigate(&self, url: &str, _cookie: &str) -> Result<()> {
        ElectronCollector::navigate(self, url).await
    }

    async fn collect_api_page(&self, path: &str) -> Result<(Vec<RawOzonItem>, Option<String>)> {
        ElectronCollector::collect_api_page(self, path).await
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
        if let Ok(mut guard) = self.last_enrich_error.lock() {
            *guard = None;
        }
        if let Err(e) = self.enrich_maozi_panel(items).await {
            let msg = e.to_string();
            log::warn!("[Ozon采集] enrich_maozi_panel 失败: {}", msg);
            if let Ok(mut guard) = self.last_enrich_error.lock() {
                *guard = Some(msg);
            }
        }
    }

    async fn enrich_maozi_panel_pdp(&self, items: &mut [RawOzonItem]) -> Result<usize> {
        ElectronCollector::enrich_maozi_panel_pdp(self, items).await
    }

    fn take_last_enrich_error(&self) -> Option<String> {
        self.last_enrich_error
            .lock()
            .ok()
            .and_then(|mut g| g.take())
    }

    fn set_follow_offers_enabled(&self, enabled: bool) {
        self.follow_offers_enabled.store(enabled, Ordering::Relaxed);
    }

    async fn enrich_follow(&self, _item: &mut RawOzonItem) {
        // Electron 方案暂不支持跟卖数补全
        log::warn!("[Ozon采集] enrich_follow 暂未实现");
    }

    async fn enrich_sku3(&self, _item: &mut RawOzonItem) {
        // Electron 方案暂不支持 sku3 API 补全
        log::warn!("[Ozon采集] enrich_sku3 暂未实现");
    }

    async fn enrich_detail(&self, _item: &mut RawOzonItem) {
        // Electron 方案暂不支持详情页补全
        log::warn!("[Ozon采集] enrich_detail 暂未实现");
    }

    async fn enrich_size_weight(&self, _item: &mut RawOzonItem) {
        // Electron 方案暂不支持尺寸/重量补全
        log::warn!("[Ozon采集] enrich_size_weight 暂未实现");
    }
}

/// 为 ElectronCollector 实现 OverlayNotifier 端口（页面状态浮层）。
#[async_trait::async_trait]
impl OverlayNotifier for ElectronCollector {
    async fn set_visible(&self, _enabled: bool) {
        // Electron 方案暂不支持页面状态浮层
        log::warn!("[Ozon采集] set_visible 暂未实现");
    }

    async fn update(&self, _step: &str) {
        // Electron 方案暂不支持页面状态浮层
        log::warn!("[Ozon采集] update 暂未实现");
    }
}

#[cfg(test)]
#[path = "tests_electron_collector.rs"]
mod tests_electron_collector;
