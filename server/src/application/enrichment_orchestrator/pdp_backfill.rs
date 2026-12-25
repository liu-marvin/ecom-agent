//! 存量回填：对已采集商品重跑「PDP 结构化补全」，只补字段、不重采列表与评论。
//!
//! 背景：`ozon_pdp_struct.js` 上线前的历史记录里品牌恒为空、图集只有 1 张、
//! 特性只抓到短表。重新走完整素材增强（含评论、DOM 回退）代价太高，
//! 这里复用同一套探针 + 落库，单商品只做「导航 → 探针 → 回写」。
//!
//! 运行方式见 `src/bin/backfill_pdp_struct.rs`（一次 launch、逐商品导航、商品间节流）。

use anyhow::{anyhow, Result};
use serde_json::{json, Value};
use std::sync::Arc;

use crate::browser_driver::{BrowserDriver, BrowserDriverFactory};
use crate::config;
use crate::enrichment_probes::OZON_PDP_STRUCT_JS;
use crate::persistence::blocking;
use crate::persistence::repositories::enrichment_repository::EnrichmentRepository;

use super::pdp_struct::{parse_pdp_struct, persist_product_pdp};

/// 商品之间节流，规避 Ozon 对密集导航的限流。
const THROTTLE_MS: u64 = 1500;
/// 单商品探针轮询次数（页面 hydrate 慢 / 偶发抖动）。
const PROBE_ATTEMPTS: u32 = 6;
const PROBE_INTERVAL_MS: u64 = 1200;

struct Target {
    id: i64,
    sku: i64,
    url: String,
}

/// 读取待回填商品。`only_missing` 只挑「明显缺字段」的记录，避免无谓重跑。
/// `ids` 非空时按 id 定点重跑（忽略 only_missing），用于失败重试 / 定向修复。
async fn load_targets(limit: usize, only_missing: bool, ids: &[i64]) -> Result<Vec<Target>> {
    // 注意：品牌/条码/类目对白牌货本就为空，不能当「缺数据」信号（否则每次都全量重跑）。
    // 探针是否成功写入，看特性文本长度与图集数量最准。
    let filter = if !ids.is_empty() {
        let marks = ids.iter().map(|_| "?").collect::<Vec<_>>().join(",");
        format!("AND id IN ({})", marks)
    } else if only_missing {
        "AND (length(COALESCE(characteristics,'')) < 60 \
              OR json_array_length(COALESCE(images,'[]')) <= 3)"
            .to_string()
    } else {
        String::new()
    };
    let sql = format!(
        "SELECT id, sku, ozon_url FROM collected_products WHERE ozon_url <> '' {} ORDER BY id DESC LIMIT ?",
        filter
    );
    let mut params: Vec<Value> = ids.iter().map(|id| json!(id)).collect();
    params.push(json!(limit as i64));
    let rows = blocking::query_vals(sql, params).await?;
    Ok(rows
        .into_iter()
        .filter_map(|r| {
            let url = r
                .get("ozon_url")
                .and_then(|x| x.as_str())
                .unwrap_or("")
                .to_string();
            if url.trim().is_empty() {
                return None;
            }
            Some(Target {
                id: r.get("id").and_then(|x| x.as_i64()).unwrap_or(0),
                sku: r.get("sku").and_then(|x| x.as_i64()).unwrap_or(0),
                url,
            })
        })
        .collect())
}

/// 按统一配置启动浏览器驱动并等待健康检查通过（首次启动含二进制自愈，可能较慢）。
pub(crate) async fn launch_driver() -> Result<Arc<dyn BrowserDriver>> {
    let cfg = config::browser_driver_config();
    let driver = BrowserDriverFactory::launch(cfg.kind, &cfg).await?;
    for _ in 0..10 {
        if tokio::time::timeout(std::time::Duration::from_secs(3), driver.ping())
            .await
            .map(|r| r.is_ok())
            .unwrap_or(false)
        {
            return Ok(driver);
        }
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    }
    let _ = driver.kill().await;
    Err(anyhow!("浏览器驱动健康检查连续失败"))
}

/// 单商品：导航 → 轮询探针 → 落库。返回写入的字段数，失败返回原因。
///
/// 轮询按「富内容丰富度」取最好的一轮，而不是第一个 `ok`：
/// `webDescription.richAnnotationJson` 比页面骨架晚到，首轮常是「有图、无富块」，
/// 直接落库会把图文混排商品的正文全部丢掉（实测 sku 4176908568）。
async fn backfill_one(driver: &dyn BrowserDriver, t: &Target) -> Result<usize> {
    driver.open(&t.url, "").await?;
    let mut last = String::from("empty");
    let mut best: Option<super::pdp_struct::PdpStruct> = None;
    for _ in 0..PROBE_ATTEMPTS {
        match driver.evaluate(OZON_PDP_STRUCT_JS).await {
            Ok(v) => {
                if v.get("ok").and_then(|x| x.as_bool()) == Some(true) {
                    let p = parse_pdp_struct(&v);
                    if p.is_empty() {
                        last = "probe ok but all fields empty".to_string();
                    } else {
                        let better = best
                            .as_ref()
                            .map(|b| {
                                super::pdp_struct::rich_score(&p) > super::pdp_struct::rich_score(b)
                            })
                            .unwrap_or(true);
                        if better {
                            best = Some(p);
                        }
                        // 已拿到原生富块就不必再等：纯图形态还会被后续轮次覆盖。
                        if best
                            .as_ref()
                            .map(|b| super::pdp_struct::rich_score(b) >= 1000)
                            .unwrap_or(false)
                        {
                            break;
                        }
                        last = "waiting for richer description".to_string();
                    }
                } else {
                    last = v
                        .get("reason")
                        .and_then(|x| x.as_str())
                        .unwrap_or("no-widget-state")
                        .to_string();
                }
            }
            Err(e) => last = format!("probe error: {}", e),
        }
        tokio::time::sleep(std::time::Duration::from_millis(PROBE_INTERVAL_MS)).await;
    }

    match best {
        Some(p) => {
            let filled = count_filled(&p);
            persist_product_pdp(t.id, &p).await;
            // 特性用 PDP 的权威表覆盖：DOM 扫描会混入页脚菜单等噪音
            // （历史数据里出现过 "Ozon fresh"/"Ozon Банк" 这类键）。
            if !p.characteristics.is_empty() {
                let mapped =
                    super::EnrichmentOrchestrator::map_characteristics(&p.characteristics_map());
                EnrichmentRepository::save_product_characteristics(t.id, &mapped).await;
            }
            Ok(filled)
        }
        None => Err(anyhow!(last)),
    }
}

/// 统计本次实际拿到的字段数，用于汇总输出（不代表全部写入成功）。
fn count_filled(p: &super::pdp_struct::PdpStruct) -> usize {
    [
        !p.brand_name.is_empty(),
        !p.barcode.is_empty(),
        !p.description.is_empty(),
        p.images.len() >= 2,
        p.length_mm.is_some(),
        p.weight_g.is_some(),
        !p.characteristics.is_empty(),
        !p.variants.is_empty(),
    ]
    .iter()
    .filter(|x| **x)
    .count()
}

/// 执行回填。返回 `{total, succeeded, failed:[{product_id, sku, reason}]}`。
pub async fn run(limit: usize, only_missing: bool, ids: &[i64]) -> Result<Value> {
    let targets = load_targets(limit, only_missing, ids).await?;
    if targets.is_empty() {
        return Ok(json!({ "total": 0, "succeeded": 0, "failed": [] }));
    }
    let driver = launch_driver().await?;
    let (mut ok, mut failed) = (0usize, Vec::new());
    for (idx, t) in targets.iter().enumerate() {
        if idx > 0 {
            tokio::time::sleep(std::time::Duration::from_millis(THROTTLE_MS)).await;
        }
        match backfill_one(driver.as_ref(), t).await {
            Ok(filled) => {
                ok += 1;
                log::info!(
                    "[Backfill] 商品 {} (SKU {}) 补全 {} 项字段",
                    t.id,
                    t.sku,
                    filled
                );
            }
            Err(e) => {
                log::warn!("[Backfill] 商品 {} (SKU {}) 失败: {}", t.id, t.sku, e);
                failed.push(json!({ "product_id": t.id, "sku": t.sku, "reason": e.to_string() }));
            }
        }
    }
    let _ = driver.kill().await;
    Ok(json!({ "total": targets.len(), "succeeded": ok, "failed": failed }))
}

/// 按 SKU 直连探针（不依赖库内记录）：`https://www.ozon.ru/product/<sku>/` 会 302 到真实商品页。
///
/// 用途：用户从截图/后台拿到一个 SKU，想立刻验证「这个商品的标签/类目能不能抓到」。
pub async fn dump_skus(skus: &[String]) -> Result<Value> {
    let driver = launch_driver().await?;
    let mut items = Vec::new();
    for (idx, sku) in skus.iter().enumerate() {
        if idx > 0 {
            tokio::time::sleep(std::time::Duration::from_millis(THROTTLE_MS)).await;
        }
        let sku_num = sku
            .trim()
            .trim_start_matches('#')
            .parse::<i64>()
            .unwrap_or(0);
        let t = Target {
            id: 0,
            sku: sku_num,
            url: format!("https://www.ozon.ru/product/{}/", sku.trim()),
        };
        items.push(dump_one(driver.as_ref(), &t).await);
    }
    let _ = driver.kill().await;
    Ok(json!({ "count": items.len(), "items": items }))
}

/// 类目页抽测：打开类目/搜索页 → 收集商品链接 → 随机抽 N 个 → 逐个跑探针诊断。
///
/// 用途：验证探针对新类目/新商品形态的字段覆盖率，不落库（只返回诊断 JSON）。
/// 类目页是 SPA 懒渲染，链接收集要轮询等水合，不能 readyState 一完成就读 DOM。
pub async fn dump_category(category_url: &str, count: usize) -> Result<Value> {
    let driver = launch_driver().await?;
    driver
        .open(category_url, "")
        .await
        .map_err(|e| anyhow!("类目页打开失败: {}", e))?;
    let links = collect_product_links(driver.as_ref()).await;
    if links.is_empty() {
        let _ = driver.kill().await;
        return Err(anyhow!(
            "类目页未收集到商品链接（可能未水合/登录墙/风控页）"
        ));
    }
    let targets = pick_random_targets(links, count.max(1));
    let mut items = Vec::new();
    for (idx, t) in targets.iter().enumerate() {
        if idx > 0 {
            tokio::time::sleep(std::time::Duration::from_millis(THROTTLE_MS)).await;
        }
        items.push(dump_one(driver.as_ref(), t).await);
    }
    let _ = driver.kill().await;
    Ok(json!({ "count": items.len(), "items": items }))
}

/// 轮询收集类目页商品链接（去重、去查询串），最多等 12s 水合。
async fn collect_product_links(driver: &dyn BrowserDriver) -> Vec<String> {
    const JS: &str = r#"(function(){
        var out = [], seen = {};
        var links = document.querySelectorAll('a[href*="/product/"]');
        for (var i = 0; i < links.length; i++) {
            var href = String(links[i].href || '').split('?')[0];
            if (!href || href.indexOf('/product/') < 0 || seen[href]) continue;
            seen[href] = 1; out.push(href);
        }
        return out;
    })()"#;
    for _ in 0..10 {
        if let Ok(v) = driver.evaluate(JS).await {
            if let Some(arr) = v.as_array() {
                let links: Vec<String> = arr
                    .iter()
                    .filter_map(|x| x.as_str().map(|s| s.to_string()))
                    .collect();
                if !links.is_empty() {
                    return links;
                }
            }
        }
        tokio::time::sleep(std::time::Duration::from_millis(PROBE_INTERVAL_MS)).await;
    }
    Vec::new()
}

/// 无依赖 Fisher-Yates 随机抽样（xorshift，种子取系统时间，测试用途足够）。
fn pick_random_targets(links: Vec<String>, count: usize) -> Vec<Target> {
    let mut pool = links;
    let mut seed = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.subsec_nanos() as u64 | 1)
        .unwrap_or(0x9e3779b9);
    let mut next = move || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };
    for i in (1..pool.len()).rev() {
        let j = (next() as usize) % (i + 1);
        pool.swap(i, j);
    }
    pool.truncate(count.min(pool.len()));
    pool.into_iter()
        .map(|url| Target {
            id: 0,
            sku: url
                .trim_end_matches('/')
                .rsplit('-')
                .next()
                .and_then(|s| s.parse::<i64>().ok())
                .unwrap_or(0),
            url,
        })
        .collect()
}

/// 诊断：对前 N 个待回填商品各跑一次探针并返回原始 JSON。
///
/// 用途：Ozon 改版后如果某个字段突然全空，先看 `probe.diag.widgets` ——
/// 能立刻区分「Ozon 不再下发这个 widget」还是「我们解析路径错了」。
pub async fn dump(limit: usize, only_missing: bool, ids: &[i64]) -> Result<Value> {
    let targets = load_targets(limit.max(1), only_missing, ids).await?;
    if targets.is_empty() {
        return Err(anyhow!("没有可诊断的商品"));
    }
    let driver = launch_driver().await?;
    let mut items = Vec::new();
    for (idx, t) in targets.iter().enumerate() {
        if idx > 0 {
            tokio::time::sleep(std::time::Duration::from_millis(THROTTLE_MS)).await;
        }
        items.push(dump_one(driver.as_ref(), t).await);
    }
    let _ = driver.kill().await;
    Ok(json!({ "count": items.len(), "items": items }))
}

/// 单个商品的诊断结果：ok 时带 `probe`，失败带 `error`，两者都带商品标识。
async fn dump_one(driver: &dyn BrowserDriver, t: &Target) -> Value {
    if let Err(e) = driver.open(&t.url, "").await {
        return json!({ "product_id": t.id, "sku": t.sku, "error": e.to_string() });
    }
    // 置位诊断开关，让探针回传 widget 原始样本（正常采集不会带）。
    let script = format!(
        "window.__OZON_PDP_STRUCT_DEBUG__=true;\n{}",
        OZON_PDP_STRUCT_JS
    );
    let mut best: Option<Value> = None;
    for _ in 0..PROBE_ATTEMPTS {
        match driver.evaluate(&script).await {
            Ok(v) => {
                if v.get("ok").and_then(|x| x.as_bool()) == Some(true) {
                    // 与 backfill_one 同口径：等富块水合，别把「有图无正文」的半成品
                    // 当成最终结果返回（否则诊断结论会忽好忽坏）。
                    let score = super::pdp_struct::rich_score(&parse_pdp_struct(&v));
                    if score >= 1000 {
                        return json!({ "product_id": t.id, "sku": t.sku, "probe": v });
                    }
                    if score > 0 {
                        best = Some(v);
                    }
                }
                tokio::time::sleep(std::time::Duration::from_millis(PROBE_INTERVAL_MS)).await;
            }
            Err(e) => {
                return json!({ "product_id": t.id, "sku": t.sku, "error": e.to_string() });
            }
        }
    }
    match best {
        Some(v) => json!({ "product_id": t.id, "sku": t.sku, "probe": v }),
        None => json!({ "product_id": t.id, "sku": t.sku, "error": "探针始终未就位" }),
    }
}
