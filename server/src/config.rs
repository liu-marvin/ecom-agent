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
            "withdrawal_fee_rate": 0
        },
        "source": {
            "top_x": 1,
            "pdd_enabled": false,
            "pdd_top_x": 1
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

/// 相关性判定阈值。全部落在 `source.relevance` 段，未配置时取 `RelevanceConfig::default()`。
pub fn relevance_config() -> crate::domain::relevance::RelevanceConfig {
    use crate::domain::relevance::{AiSignalFlags, RelevanceConfig};
    let defaults = RelevanceConfig::default();
    let section = load()
        .get("source")
        .and_then(|v| v.get("relevance"))
        .cloned()
        .unwrap_or_else(|| serde_json::json!({}));
    let f64_or = |k: &str, d: f64| -> f64 {
        section.get(k).and_then(|v| v.as_f64()).unwrap_or(d)
    };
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
        ai_signals: AiSignalFlags {
            fingerprint: flag_or("fingerprint", f.fingerprint),
            llm_direct: flag_or("llm_direct", f.llm_direct),
            embedding: flag_or("embedding", f.embedding),
            anchor: flag_or("anchor", f.anchor),
            vision: flag_or("vision", f.vision),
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
            let parent = cwd.parent().map(|p| p.to_path_buf()).unwrap_or_else(|| cwd.clone());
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
