//! 本地配置（LLM / Ozon）读写。
//!
//! 运行时**唯一数据源为 `app_config` 表**；`data/config.json` 仅作为一次性迁移种子，
//! 迁移后不再读盘（文件保留不删）。所有访问器（`load`/`save`/`xxx()`）签名保持同步、
//! 无 `.await`，约 20 处调用点零改动。
use serde_json::{json, Value};

/// 毛子 ERP 插件目录名（含版本号）。作为默认候选在多个相对位置探测：
/// - `./{DIR}`：打包后服务端 cwd=Resources/resources（或开发态 cwd=项目根）；
/// - `../{DIR}`：开发态 cwd=server/ 时回退到项目根。
/// 二者并用可覆盖 dev / tauri dev / tauri build 三种启动工作目录。
/// 另见 [`maozi_plugin_candidates`] 的 glob 兜底（版本漂移安全）。
const MAOZI_PLUGIN_DIR: &str = "maozi-plugin-3.0.9";

fn default_cfg() -> Value {
    json!({
        "llm": {
            "provider": "deepseek",
            "api_key": "",
            "base_url": "https://api.deepseek.com/v1",
            "model": "deepseek-chat"
        },
        "ozon": {
            "api_base": "https://api-seller.ozon.ru",
            "session_cookie": "",
            "client_id": "",
            "api_key": "",
            "a1688_cookie": "",
            "pdd_cookie": "",
            "maozi_plugin_path": "",
            "proxy_url": ""
        },
        "pricing": {
            "withdrawal_fee_rate": 0,
            "payment_processing_fee_rate": 0,
            "default_domestic_logistics": 0.0,
            "default_agent_fee": 0.0,
            "default_other_fee": 0.0,
            "default_packaging_fee": 0.0,
            "default_ad_fee_rate": 0.05,
            "default_return_reserve_rate": 0.0,
            "default_fx_buffer_rate": 0.0,
            "default_logistics_provider": "",
            "default_shipping_method": "",
            "default_target_margin": 0.20,
            "vat_rate": 0.1667
        },
        "source": {
            "top_x": 1,
            "pdd_enabled": false,
            "pdd_top_x": 1,
            "maozi_wait_all": true,
            "maozi_wait_all_timeout_ms": 3000,
            "maozi_wait_all_interval_ms": 500,
            "scroll_rounds_per_page": 150,
            "use_api_cursor": true,
            "pdp_panel_concurrency": 1
        },
        "browser": {
            "driver": "electron",
            "egolite_profile_id": "",
            "egolite_space_name": "ai-product-tool-collect",
            "egolite_timeout_ms": 120000,
            "egolite_keep_pages": false,
            "egolite_handoff_wait_secs": 300
        },
        "export": {
            "xlsx_template_path": ""
        },
        "selection": {
            "blue_ocean_weights": {
                "demand": 25,
                "price_space": 30,
                "competition": 25,
                "fulfillment": 10,
                "risk_health": 10
            }
        },
        "ui": {
            "show_page_overlay": true
        }
    })
}

/// 读取运行时全部配置：同步读 `app_config` 全段拼成 `db_cfg`，再与 `default_cfg()`
/// 深合并（DB 值覆盖默认，缺失段/字段落默认）。程序化写入的顶层 key（如
/// `image_provider`/`image_host`）一并保留，无害。
pub fn load() -> Value {
    let rows = crate::persistence::repositories::app_config_repository::RusqliteAppConfigRepository::list_all_blocking();
    let mut db_cfg = json!({});
    if let Some(map) = db_cfg.as_object_mut() {
        for row in rows {
            if let (Some(key), Some(val)) =
                (row.get("key").and_then(|k| k.as_str()), row.get("value"))
            {
                map.insert(key.to_string(), val.clone());
            }
        }
    }
    deep_merge(default_cfg(), db_cfg)
}

/// 持久化配置：对 `v` 的**每个顶层段**执行 upsert 到 `app_config`
/// （含程序化 key 亦原样回写，round-trip 安全）。`is_encrypted` 按段判定。
pub fn save(v: &Value) {
    if let Some(obj) = v.as_object() {
        for (key, val) in obj {
            let is_enc = crate::persistence::repositories::app_config_repository::RusqliteAppConfigRepository::is_encrypted_for(key);
            crate::persistence::repositories::app_config_repository::RusqliteAppConfigRepository::upsert_blocking(key, val, is_enc);
        }
    }
}

/// 读取 `data/config.json`（一次性迁移种子用）。
/// 文件缺失或解析失败返回 `None`（不 panic、不回退空默认吞数据）。
pub fn read_file() -> Option<Value> {
    let p = crate::db::data_dir().join("config.json");
    let s = std::fs::read_to_string(&p).ok()?;
    serde_json::from_str::<Value>(&s).ok()
}

/// 纯 serde_json 递归深合并：以 `base` 为基底，`over` 覆盖同名字段，缺失落 `base`。
/// 叶节点（标量）直接被 `over` 取代；对象则逐字段递归。
fn deep_merge(base: Value, over: Value) -> Value {
    match (base, over) {
        (Value::Object(mut base_map), Value::Object(over_map)) => {
            for (k, v) in over_map {
                let merged = if base_map.contains_key(&k) {
                    deep_merge(base_map[&k].clone(), v)
                } else {
                    v
                };
                base_map.insert(k, merged);
            }
            Value::Object(base_map)
        }
        (_, over) => over,
    }
}

/// 读取三路 AI 配置（text / vision / image + feature flags）。
///
/// **向后兼容**：`default_cfg()` 刻意不预置 `ai` 段，因此存量用户（只配了 `llm` /
/// `image_provider` 两段）读到的 `ai` 为缺失，[`crate::ai::config::AiConfig::from_runtime`]
/// 会逐通道回退到旧段——`llm` → `text`（兼作 `vision` 兜底）、`image_provider` → `image`，
/// 用户无需改任何配置即可继续工作。
///
/// 新用户可在 `app_config` 写入 `ai` 段获得三路独立配置：
///
/// ```json
/// { "ai": {
///     "text":   { "provider": "deepseek", "model": "deepseek-chat", "timeout_secs": 60 },
///     "vision": { "provider": "openai",   "model": "gpt-4o",        "timeout_secs": 90 },
///     "image":  { "provider": "openai",   "model": "gpt-image-1",   "timeout_secs": 120 },
///     "flags":  { "vision_enabled": true }
/// } }
/// ```
///
/// 本函数为同步访问器（复用 `load()`，与 `withdrawal_fee_rate()` 等保持一致的调用风格）。
/// **async 上下文请改用 [`crate::ai::config::AiConfig::load`]**，避免同步阻塞读 SQLite。
pub fn ai_config() -> crate::ai::config::AiConfig {
    crate::ai::config::AiConfig::from_runtime(&load())
}

/// 读取利润计算的提现手续费率（小数，例如 0.01 表示 1%）。
///
/// 读取路径：`app_config` 的 `pricing.withdrawal_fee_rate`。
/// 未配置时返回 `0.0`（不扣减）。
pub fn withdrawal_fee_rate() -> f64 {
    load()
        .get("pricing")
        .and_then(|v| v.get("withdrawal_fee_rate"))
        .and_then(|v| v.as_f64())
        .unwrap_or(0.0)
}

/// 读取利润计算的支付处理费率（小数，例如 0.025 表示 2.5%）。
///
/// 即 Ozon 的「эквайринг / 电子支付服务费」：买家付款时平台扣除的手续费。
/// 读取路径：`app_config` 的 `pricing.payment_processing_fee_rate`。
/// 未配置时返回 `0.0`（不扣减）。
pub fn payment_processing_fee_rate() -> f64 {
    load()
        .get("pricing")
        .and_then(|v| v.get("payment_processing_fee_rate"))
        .and_then(|v| v.as_f64())
        .unwrap_or(0.0)
}

/// 读取增值税率（俄罗斯 NDS 20% → 售价扣减 0.1667）。
///
/// 读取路径：`app_config` 的 `pricing.vat_rate`。
/// 未配置时返回 `0.1667`（对应 20% NDS）。
pub fn vat_rate() -> f64 {
    load()
        .get("pricing")
        .and_then(|v| v.get("vat_rate"))
        .and_then(|v| v.as_f64())
        .unwrap_or(0.1667)
}

/// 读取默认目标利润率（仅作准入线判定，不参与定价计算）。
///
/// 读取路径：`app_config` 的 `pricing.default_target_margin`。
/// 未配置时返回 `0.20`（20%）。
pub fn default_target_margin() -> f64 {
    load()
        .get("pricing")
        .and_then(|v| v.get("default_target_margin"))
        .and_then(|v| v.as_f64())
        .unwrap_or(0.20)
}

/// 读取默认国内物流费（元）。
pub fn default_domestic_logistics() -> f64 {
    load()
        .get("pricing")
        .and_then(|v| v.get("default_domestic_logistics"))
        .and_then(|v| v.as_f64())
        .unwrap_or(0.0)
}

/// 读取默认货代费（元）。
pub fn default_agent_fee() -> f64 {
    load()
        .get("pricing")
        .and_then(|v| v.get("default_agent_fee"))
        .and_then(|v| v.as_f64())
        .unwrap_or(0.0)
}

/// 读取默认其他杂费（元）。
pub fn default_other_fee() -> f64 {
    load()
        .get("pricing")
        .and_then(|v| v.get("default_other_fee"))
        .and_then(|v| v.as_f64())
        .unwrap_or(0.0)
}

/// 读取默认包材费（元）。
pub fn default_packaging_fee() -> f64 {
    load()
        .get("pricing")
        .and_then(|v| v.get("default_packaging_fee"))
        .and_then(|v| v.as_f64())
        .unwrap_or(0.0)
}

/// 读取默认广告费率（小数，如 0.05 表示 5%）。
pub fn default_ad_fee_rate() -> f64 {
    load()
        .get("pricing")
        .and_then(|v| v.get("default_ad_fee_rate"))
        .and_then(|v| v.as_f64())
        .unwrap_or(0.05)
}

/// 读取默认退货准备金率（小数，如 0.03 表示 3%）。
pub fn default_return_reserve_rate() -> f64 {
    load()
        .get("pricing")
        .and_then(|v| v.get("default_return_reserve_rate"))
        .and_then(|v| v.as_f64())
        .unwrap_or(0.0)
}

/// 读取默认汇损缓冲率（小数，如 0.02 表示 2%）。
pub fn default_fx_buffer_rate() -> f64 {
    load()
        .get("pricing")
        .and_then(|v| v.get("default_fx_buffer_rate"))
        .and_then(|v| v.as_f64())
        .unwrap_or(0.0)
}

/// 读取默认物流商（如 "cainiao", "51tracking"）。
pub fn default_logistics_provider() -> String {
    load()
        .get("pricing")
        .and_then(|v| v.get("default_logistics_provider"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string()
}

/// 读取默认运输方式（如 "air", "sea", "land"）。
pub fn default_shipping_method() -> String {
    load()
        .get("pricing")
        .and_then(|v| v.get("default_shipping_method"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string()
}

/// 读取选品蓝海 5 维默认权重。
pub fn selection_blue_ocean_weights() -> Value {
    let def = default_cfg()["selection"]["blue_ocean_weights"].clone();
    let cfg = load();
    let stored = cfg
        .get("selection")
        .and_then(|s| s.get("blue_ocean_weights"));
    let Some(obj) = stored.and_then(|v| v.as_object()) else {
        return def;
    };
    let mut merged = def;
    if let Some(m) = merged.as_object_mut() {
        for key in [
            "demand",
            "price_space",
            "competition",
            "fulfillment",
            "risk_health",
        ] {
            if let Some(n) = obj.get(key).and_then(|v| v.as_u64()) {
                m.insert(key.to_string(), json!(n));
            }
        }
    }
    merged
}

/// 读取统一浏览器驱动配置（`app_config.browser`）。
///
/// 环境变量 `BROWSER_DRIVER=egolite` 可临时覆盖配置中的 `driver`（便于秒级回退 Electron）。
/// 默认值见 `BrowserDriverConfig::default()`；`electron_app_path` 仍由 `ozon.maozi_plugin_path`
/// 旁的 Electron 路径读取兼容位提供，此处保留空串由调用方按既有逻辑解析。
/// 读取用户配置的自定义 Ozon 官方 xlsx 模板路径（位于 data 目录下）。
/// 空串表示使用随包内嵌的默认 22 家居类目模板。
pub fn xlsx_template_path() -> String {
    load()
        .get("export")
        .and_then(|v| v.get("xlsx_template_path"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string()
}

pub fn browser_driver_config() -> crate::browser_driver::BrowserDriverConfig {
    use crate::browser_driver::{BrowserDriverConfig, BrowserDriverKind};
    let cfg = load();
    let section = cfg.get("browser").cloned().unwrap_or_else(|| json!({}));
    let driver_str = std::env::var("BROWSER_DRIVER")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| {
            section
                .get("driver")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string())
        })
        .unwrap_or_else(|| "electron".to_string());
    let kind = BrowserDriverKind::from_str_lossy(&driver_str).unwrap_or_default();
    let get_str = |k: &str| -> String {
        section
            .get(k)
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string()
    };
    let get_u64 = |k: &str, default: u64| -> u64 {
        section.get(k).and_then(|v| v.as_u64()).unwrap_or(default)
    };
    BrowserDriverConfig {
        kind,
        electron_app_path: cfg
            .get("ozon")
            .and_then(|v| v.get("electron_app_path"))
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string(),
        stdio_mode: true,
        egolite_profile_id: get_str("egolite_profile_id"),
        egolite_space_name: {
            let n = get_str("egolite_space_name");
            if n.is_empty() {
                "ai-product-tool-collect".to_string()
            } else {
                n
            }
        },
        egolite_timeout_ms: get_u64("egolite_timeout_ms", 120_000),
        egolite_keep_pages: section
            .get("egolite_keep_pages")
            .and_then(|v| v.as_bool())
            .unwrap_or(false),
        egolite_handoff_wait_secs: get_u64("egolite_handoff_wait_secs", 300),
    }
}

/// 读取 1688 货源采集条数（Top X）：按图片搜索相似度取前 X 条货源。
///
/// 读取路径：`app_config` 的 `source.top_x`。
/// 未配置或值 < 1 时返回 `1`（即仅取最相关的一条，沿用原行为）。
pub fn source_top_x() -> usize {
    load()
        .get("source")
        .and_then(|v| v.get("top_x"))
        .and_then(|v| v.as_u64())
        .map(|n| if n < 1 { 1 } else { n as usize })
        .unwrap_or(1)
}

/// 相关性闸门的召回候选倍率：实际抓取 `top_x × 倍率` 条详情，过滤后取前 `top_x` 条入库。
///
/// `top_x` 的语义是「最终入库的合格货源条数」，不是结果页取几条链接。
/// 倍率越大召回越全，但详情页抓取耗时也线性上升，默认 3，上限 10。
pub fn source_candidate_multiplier() -> usize {
    load()
        .get("source")
        .and_then(|v| v.get("candidate_multiplier"))
        .and_then(|v| v.as_u64())
        .map(|n| n.clamp(1, 10) as usize)
        .unwrap_or(3)
}

/// 连续全拒早停阈值：候选详情页连续 N 条被相关性闸门拒绝时，判定剩余候选
/// 整体不相关，提前结束本轮详情抓取。已攒到的合格货源照常返回，不会丢失。
///
/// 默认 10（等于默认 top_x），设 0 关闭。仅在闸门启用时生效；出现合格货源、
/// 页面异常或抽取失败时连续计数清零，避免把技术故障误判成召回不相关。
/// 该值直接决定「漏掉后段合格条目」的风险，调大更保守、调小更快。
pub fn source_early_stop_rejects() -> usize {
    load()
        .get("source")
        .and_then(|v| v.get("early_stop_rejects"))
        .and_then(|v| v.as_u64())
        .map(|n| n.clamp(0, 30) as usize)
        .unwrap_or(10)
}

/// 滚动采集「连续 N 轮无新增唯一 SKU」即停止的阈值。
///
/// 默认 15（旧值硬编码 5）。Ozon 列表页接近底部时懒加载会停顿几轮才冒出新卡片，
/// 实测任务 10 多次出现「连续 1~4 轮 0 新增后又新增 8 个」；5 轮太激进，会在
/// 还没到底时提前停。调大给懒加载更多时间；上限 50 防止极端空转。
pub fn source_scroll_no_new_limit() -> usize {
    load()
        .get("source")
        .and_then(|v| v.get("scroll_no_new_limit"))
        .and_then(|v| v.as_u64())
        .map(|n| n.clamp(1, 50) as usize)
        .unwrap_or(15)
}

/// 是否启用游标接口采集（A1 列表 JSON + A2' PDP 面板补全）作为主链路。
///
/// 默认 `true`；设为 `false` 回退旧 wheel 滚动链路（Ozon 接口改版时的兜底）。
/// 读取 `app_config` 的 `source.use_api_cursor`，与 `source` 段其它配置一样经 `/api/config` 白名单保存。
pub fn source_use_api_cursor() -> bool {
    load()
        .get("source")
        .and_then(|v| v.get("use_api_cursor"))
        .and_then(|v| v.as_bool())
        .unwrap_or(true)
}

/// PDP 毛子面板补全的有界并发数（单 session/单 space 内复用 pdp_0..pdp_2 并行）。
///
/// 默认 2，范围 1..=3。并发 3 在 Ozon 限流期会引发 EgoLite task-space 锁争抢与
/// `page.goto` 20s 超时（导航从未发送），故默认降为 2；上限 3 受 EgoLite 8/8 page budget
/// 与 nodejs 单脚本 60s 截止约束。
/// 读取 `app_config` 的 `source.pdp_panel_concurrency`，经 `/api/config` 白名单保存。
pub fn source_pdp_panel_concurrency() -> usize {
    load()
        .get("source")
        .and_then(|v| v.get("pdp_panel_concurrency"))
        .and_then(|v| v.as_u64())
        .map(|n| n.clamp(1, 5) as usize)
        .unwrap_or(3)
}

/// 单个 Ozon 分页最多滚动轮数的硬上限兜底（每轮约 840px）。
///
/// 自然停止判定（连续无新增、内容未变化、触底空转）优先于本上限；
/// 只有页面持续产出新卡片时才由本上限截断，防止单页滚到渲染进程假死。
/// 读取 `app_config` 的 `source.scroll_rounds_per_page`，默认 150
/// （约 126,000px；2026-12-24 实测 page=1 滚满 150 轮仍每 3~4 轮新增 8 个 SKU、
/// 共 392 个唯一 SKU 且无重复，远低于历史 ~347,000px 假死点），范围 1..200。
pub fn source_scroll_rounds_per_page() -> usize {
    load()
        .get("source")
        .and_then(|v| v.get("scroll_rounds_per_page"))
        .and_then(|v| v.as_u64())
        .map(|n| n.clamp(1, 200) as usize)
        .unwrap_or(150)
}

/// 毛子面板「widget 已渲染但数据仍为占位符」时的短轮询参数。
/// 插件懒加载：卡片进视口后异步填数据，通常几百 ms 内就绪。这里在原轮次内
/// 做少量短等待兜住快速填充场景，避免整轮白等；真正慢的情况交给跨轮 defer。
/// 默认 0ms 轮询（即不额外等，完全靠跨轮 defer）——设 >0 开启，上限 5 次 × 2000ms。
/// 每屏「等毛子面板全部就绪」策略。
///
/// 返回 `(是否启用, 单屏超时毫秒, 轮询间隔毫秒)`。默认启用：每屏卡片必须全部拿到
/// 有效面板数据才进入三态判定；超时后未就绪的仍按 `DeferNotLoaded` 下轮重采，
/// 不丢弃、不按未知放行。超时上限 60s，间隔 100~5000ms。
pub fn source_maozi_wait_all() -> (bool, u64, u64) {
    let root = load();
    let src = root.get("source");
    clamp_maozi_wait(
        src.and_then(|v| v.get("maozi_wait_all"))
            .and_then(|v| v.as_bool())
            .unwrap_or(true),
        src.and_then(|v| v.get("maozi_wait_all_timeout_ms"))
            .and_then(|v| v.as_u64())
            .unwrap_or(3000),
        src.and_then(|v| v.get("maozi_wait_all_interval_ms"))
            .and_then(|v| v.as_u64())
            .unwrap_or(500),
    )
}

/// 纯收敛函数（便于单测、不触碰全局配置库）。
fn clamp_maozi_wait(enabled: bool, timeout_ms: u64, interval_ms: u64) -> (bool, u64, u64) {
    let timeout_ms = timeout_ms.clamp(1000, 60000);
    let interval_ms = interval_ms.clamp(100, 5000).min(timeout_ms);
    (enabled, timeout_ms, interval_ms)
}

pub fn source_maozi_fill_poll() -> (u64, u32) {
    let root = load();
    let src = root.get("source");
    let delay_ms = src
        .and_then(|v| v.get("maozi_fill_poll_ms"))
        .and_then(|v| v.as_u64())
        .map(|n| n.min(2000))
        .unwrap_or(0);
    let max = src
        .and_then(|v| v.get("maozi_fill_poll_max"))
        .and_then(|v| v.as_u64())
        .map(|n| n.clamp(0, 5) as u32)
        .unwrap_or(0);
    (delay_ms, max)
}

/// 1688 相邻两条详情请求起点之间的目标间隔下界（毫秒），实际再叠加 0~3s 抖动。
///
/// 默认 6500：与旧版「先 sleep 3~7s 再花 2~4s 导航/抽取」的均值相当，只削长尾、
/// 不提高请求密度。调小可提速，但会显著提高阿里「访问被拒绝」风控概率
/// （2026-11-12 实测提速约 3.8× 后约 20 分钟被封）；调大更安全。
pub fn source_detail_interval_ms() -> u64 {
    load()
        .get("source")
        .and_then(|v| v.get("detail_interval_ms"))
        .and_then(|v| v.as_u64())
        .map(|n| n.min(30_000))
        .unwrap_or(6_500)
}

/// 相关性判定阈值。全部落在 `source.relevance` 段，未配置时取 `RelevanceConfig::default()`。
pub fn relevance_config() -> crate::domain::relevance::RelevanceConfig {
    use crate::domain::relevance::{AiSignalFlags, RelevanceConfig};
    let defaults = RelevanceConfig::default();
    let section = load()
        .get("source")
        .and_then(|v| v.get("relevance"))
        .cloned()
        .unwrap_or_else(|| serde_json::json!({}));
    let f64_or = |k: &str, d: f64| -> f64 { section.get(k).and_then(|v| v.as_f64()).unwrap_or(d) };
    let flags = section.get("ai_signals");
    let flag_or = |k: &str, d: bool| -> bool {
        flags
            .and_then(|v| v.get(k))
            .and_then(|v| v.as_bool())
            .unwrap_or(d)
    };
    let f = defaults.ai_signals;
    RelevanceConfig {
        enabled: section
            .get("enabled")
            .and_then(|v| v.as_bool())
            .unwrap_or(defaults.enabled),
        price_ratio_limit: f64_or("price_ratio_limit", defaults.price_ratio_limit),
        weight_ratio_limit: f64_or("weight_ratio_limit", defaults.weight_ratio_limit),
        size_ratio_limit: f64_or("size_ratio_limit", defaults.size_ratio_limit),
        embedding_min_cosine: f64_or("embedding_min_cosine", defaults.embedding_min_cosine),
        ai_vote_reject_threshold: section
            .get("ai_vote_reject_threshold")
            .and_then(|v| v.as_u64())
            .map(|n| n as usize)
            .unwrap_or(defaults.ai_vote_reject_threshold)
            .clamp(1, 3),
        ai_signals: AiSignalFlags {
            fingerprint: flag_or("fingerprint", f.fingerprint),
            llm_direct: flag_or("llm_direct", f.llm_direct),
            embedding: flag_or("embedding", f.embedding),
            anchor: flag_or("anchor", f.anchor),
            vision: flag_or("vision", f.vision),
            sku_select: flag_or("sku_select", f.sku_select),
            experimental: flag_or("experimental", f.experimental),
        },
    }
}

/// 相关性「多语嵌入」信号用的嵌入模型名（`source.relevance.embedding_model`）。
/// 文本通道默认配的是 chat 模型，不能直接当嵌入模型，单独配置。
pub fn relevance_embedding_model() -> String {
    load()
        .get("source")
        .and_then(|v| v.get("relevance"))
        .and_then(|v| v.get("embedding_model"))
        .and_then(|v| v.as_str())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or("text-embedding-3-small")
        .to_string()
}

/// 拼多多货源采集开关（默认关）。
pub fn source_pdd_enabled() -> bool {
    load()
        .get("source")
        .and_then(|v| v.get("pdd_enabled"))
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
}

/// 拼多多货源采集条数（独立于 1688 的 top_x）。
pub fn source_pdd_top_x() -> usize {
    load()
        .get("source")
        .and_then(|v| v.get("pdd_top_x"))
        .and_then(|v| v.as_u64())
        .map(|n| if n < 1 { 1 } else { n as usize })
        .unwrap_or(1)
}

/// 拼多多登录态 Cookie（结果页需登录，未登录会被 SSO 跳转拦截）。
pub fn source_pdd_cookie() -> String {
    load()
        .get("ozon")
        .and_then(|v| v.get("pdd_cookie"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string()
}

/// 解析毛子 ERP 插件路径（用于启动 Chrome 时 --load-extension）。
///
/// 优先级（设计文档 §1.1 / §7.7）：
/// 1. 环境变量 `MAOZI_PLUGIN_PATH`（最高优先）；
/// 2. `app_config` 的 `ozon.maozi_plugin_path`；
/// 3. 默认硬编码路径（本轮给定插件目录，生产可由 env/config 覆盖）。
///
/// 由于业务要求加载毛子 ERP 插件（现经 Electron 驱动），本函数不再返回
/// `Option`。若解析出的路径不存在或缺少 `manifest.json`，直接返回错误，阻止
/// 浏览器启动，避免「未加载插件」导致的尺寸/重量兜底缺失。
/// 默认候选路径：覆盖三种启动工作目录（dev / tauri dev / tauri build）。
/// `./{DIR}` 适配「cwd 已是插件所在目录」的场景；`../{DIR}` 适配「cwd=server/」的
/// 开发态。两者并用后，无论打包还是开发，默认路径都能命中真实插件目录。
fn maozi_plugin_default_candidates() -> Vec<String> {
    vec![
        format!("./{MAOZI_PLUGIN_DIR}"),
        format!("../{MAOZI_PLUGIN_DIR}"),
    ]
}

/// 兜底候选：在 cwd 与其父目录中扫描 `maozi-plugin-*` 目录（含 manifest.json）。
/// 防止插件升版本（3.0.9 → 3.0.10 等）时硬编码版本号失配导致再次解析失败。
fn maozi_plugin_glob_candidates() -> Vec<String> {
    let mut out = Vec::new();
    let roots: Vec<std::path::PathBuf> = match std::env::current_dir() {
        Ok(cwd) => {
            let parent = cwd
                .parent()
                .map(|p| p.to_path_buf())
                .unwrap_or_else(|| cwd.clone());
            vec![cwd, parent]
        }
        Err(_) => return out,
    };
    for root in roots {
        if let Ok(entries) = std::fs::read_dir(&root) {
            for e in entries.flatten() {
                let name = e.file_name();
                if let Some(n) = name.to_str() {
                    if n.starts_with("maozi-plugin-") && e.path().is_dir() {
                        out.push(e.path().to_string_lossy().to_string());
                    }
                }
            }
        }
    }
    out
}

pub fn maozi_plugin_path() -> Result<String, String> {
    // 按优先级收集候选路径（env > config > 默认相对路径 > glob 兜底）
    let mut candidates: Vec<String> = Vec::new();
    let push_unique = |v: &mut Vec<String>, p: String| {
        if !p.is_empty() && !v.contains(&p) {
            v.push(p);
        }
    };
    // 1) 环境变量最高优先
    if let Ok(p) = std::env::var("MAOZI_PLUGIN_PATH") {
        push_unique(&mut candidates, p);
    }
    // 2) app_config 的 ozon.maozi_plugin_path
    let cfg = load();
    if let Some(p) = cfg
        .get("ozon")
        .and_then(|o| o.get("maozi_plugin_path"))
        .and_then(|x| x.as_str())
    {
        push_unique(&mut candidates, p.to_string());
    }
    // 3) 默认相对路径（./ 与 ../ 两种工作目录）
    for d in maozi_plugin_default_candidates() {
        push_unique(&mut candidates, d);
    }
    // 4) glob 兜底（版本漂移安全）
    for g in maozi_plugin_glob_candidates() {
        push_unique(&mut candidates, g);
    }

    for p in &candidates {
        let path = std::path::Path::new(p);
        if !path.exists() {
            continue;
        }
        if !path.is_dir() {
            continue;
        }
        let manifest = path.join("manifest.json");
        if manifest.exists() && manifest.is_file() {
            return Ok(p.clone());
        }
    }

    let cwd = std::env::current_dir()
        .map(|d| d.to_string_lossy().to_string())
        .unwrap_or_default();
    Err(format!(
        "未找到有效的毛子 ERP 插件目录（需包含 manifest.json）。请检查：\n\
         1) 环境变量 MAOZI_PLUGIN_PATH；\n\
         2) 应用配置 ozon.maozi_plugin_path；\n\
         3) 默认路径 ./{dir} 或 ../{dir}（当前工作目录：{cwd}）。",
        dir = MAOZI_PLUGIN_DIR,
        cwd = cwd
    ))
}

/// 从 `app_config` 读取毛子 ERP 登录凭据。
///
/// 读取路径：`ozon.maozi_phone` / `ozon.maozi_password`。
/// 任一空值均视为未配置。
pub fn maozi_credentials_from_config() -> Option<(String, String)> {
    let cfg = load();
    let ozon = cfg.get("ozon")?;
    let phone = ozon.get("maozi_phone")?.as_str()?.to_string();
    let password = ozon.get("maozi_password")?.as_str()?.to_string();
    if phone.trim().is_empty() || password.trim().is_empty() {
        return None;
    }
    Some((phone.trim().to_string(), password))
}

/// **默认关闭的显式回滚开关**：仅在需要临时恢复代理时设置。
///
/// 优先级：1. 环境变量 `OZON_PROXY_URL`；2. `app_config.ozon.proxy_url`。
///
/// 2026-11-11 起项目默认全链路直连、绝不自动探测系统代理。返回 `Some(url)` 时，
/// `electron_driver::launch::apply_proxy_args` 给 Chromium 注入 `--proxy-server=<url>`，
/// composer / 属性字典链路也会走该代理；返回 `None`（默认）时注入
/// `--no-proxy-server`。
///
/// 用途：直连下 Ozon 网页 / 毛子 ERP 出现白屏时，无需改代码即可回滚。
/// 注意这不是应用运行时的代理策略——Rust 侧出站由 `crate::egress` 保证直连，
/// 代理环境变量已在进程入口清除。未设置时该函数返回 `None`。
pub fn proxy_url() -> Option<String> {
    if let Ok(p) = std::env::var("OZON_PROXY_URL") {
        if !p.trim().is_empty() {
            return Some(p.trim().to_string());
        }
    }
    let cfg = load();
    cfg.get("ozon")
        .and_then(|o| o.get("proxy_url"))
        .and_then(|x| x.as_str())
        .filter(|s| !s.trim().is_empty())
        .map(|s| s.trim().to_string())
}

/// 读取毛子 ERP 网页登录凭据（优先 `app_config`，其次环境变量）。
///
/// 返回值：`Some((phone, password))` 或 `None`（未配置时跳过自动登录）。
pub fn maozi_credentials() -> Option<(String, String)> {
    maozi_credentials_from_config().or_else(|| {
        let phone = std::env::var("MAOZI_PHONE").ok()?;
        let password = std::env::var("MAOZI_PASSWORD").ok()?;
        if phone.trim().is_empty() || password.trim().is_empty() {
            None
        } else {
            Some((phone.trim().to_string(), password))
        }
    })
}

/// 读取 Electron 应用路径配置。
///
/// 读取路径：`app_config` 的 `browser.electron_app_path`。

pub fn electron_app_path() -> Option<String> {
    let cfg = load();
    cfg.get("browser")
        .and_then(|b| b.get("electron_app_path"))
        .and_then(|x| x.as_str())
        .and_then(|s| {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                Some(
                    "/Users/marvin/Documents/ozon/ai-product-tool/archived/electron-app"
                        .to_string(),
                )
            } else {
                Some(trimmed.to_string())
            }
        })
}

#[cfg(test)]
#[path = "tests_config.rs"]
mod tests_config;
