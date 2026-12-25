//! Ozon 类目佣金率查表。
//!
//! 佣金率真实来源（优先级）：
//! 1. Ozon Seller API `/v2/commission/category/tariff`（需配置 Client-Id + Api-Key），按类目 ID 实时查；
//! 2. 兜底：用户提供的官方费率表 Excel（Tarifs_CN_*.xlsx）预转为 data/ozon_tariffs.json，
//!    按「类目名称 + 售价区间 + 模式(rFBS/FBP)」查表。
//!
//! 仅当 Seller API 不可用（无凭证 / 接口异常）时才回退到 Excel，绝不伪造。
use serde_json::Value;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Mutex;

/// 描述类目树缓存：description_category_id -> 名称(RU)。来自可用的 /v1/description-category/tree。
static CAT_TREE: Mutex<Option<HashMap<i64, String>>> = Mutex::new(None);

fn tariffs_path() -> PathBuf {
    crate::db::data_dir().join("ozon_tariffs.json")
}

/// 读取 Ozon Seller 凭证：优先 config.ozon(client_id/api_key)，回退 shops 表。
fn ozon_creds() -> (String, String) {
    let cfg = crate::config::load();
    let cid = cfg
        .get("ozon")
        .and_then(|v| v.get("client_id"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let key = cfg
        .get("ozon")
        .and_then(|v| v.get("api_key"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    if !cid.is_empty() && !key.is_empty() {
        return (cid, key);
    }
    if let Some(shop) = crate::db::get_one_vals(
        "SELECT * FROM shops WHERE client_id != '' AND api_key != '' ORDER BY id ASC LIMIT 1",
        vec![],
    ) {
        let c = shop
            .get("client_id")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let k = shop
            .get("api_key")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        if !c.is_empty() && !k.is_empty() {
            return (c, k);
        }
    }
    (String::new(), String::new())
}

/// 加载费率表：名称(RU/EN/ZH) -> { rfbs:[3档], fbp:[3档] }
pub fn load_tariffs() -> HashMap<String, Value> {
    let path = tariffs_path();
    if !path.exists() {
        return HashMap::new();
    }
    let s = match std::fs::read_to_string(&path) {
        Ok(s) => s,
        Err(_) => return HashMap::new(),
    };
    serde_json::from_str::<HashMap<String, Value>>(&s).unwrap_or_default()
}

/// 按模式 + 售价选择费率档位（0–1500 / 1500.01–5000 / 5000.01+ RUB）。
pub(crate) fn band_index(price_rub: f64) -> usize {
    if price_rub <= 1500.0 {
        0
    } else if price_rub <= 5000.0 {
        1
    } else {
        2
    }
}

/// 面板给出的 rFBS 三档佣金率按商品当前卢布售价取对应档。
///
/// Ozon 佣金按售价分档，与本地费率表 `rate_for_category` 是同一套档位；
/// 取最大值会把低价商品一律按最高档计，系统性高估佣金、低估利润。
/// 面板只给单值时（插件简版）档位退化为该值；空数组返回 None，不伪造。
pub(crate) fn pick_band_rate(rates: &[f64], price_rub: f64) -> Option<f64> {
    let idx = band_index(price_rub).min(rates.len().checked_sub(1)?);
    Some(rates[idx])
}

/// 根据类目名称（任意语言）查询佣金率（小数，如 0.12 表示 12%）。
/// mode: "rfbs" | "fbp"，默认 rfbs。price_rub 用于选档。
/// 返回 None 表示费率表中未匹配到该类目（不伪造）。
pub fn rate_for_category(name: &str, mode: &str, price_rub: f64) -> Option<f64> {
    let tariffs = load_tariffs();
    if tariffs.is_empty() {
        // 文件缺失/读取失败/解析失败都会走到这里，必须留痕，否则佣金静默变 0。
        log::warn!(
            "[费率表] 本地费率表不可用: {}，佣金无法解析",
            tariffs_path().display()
        );
    }
    let matched = lookup_category_key(&tariffs, name)?;
    let entry = tariffs.get(&matched)?;
    let key = if mode.eq_ignore_ascii_case("fbp") {
        "fbp"
    } else {
        "rfbs"
    };
    let rates = entry.get(key).and_then(|v| v.as_array())?;
    let idx = band_index(price_rub).min(rates.len().saturating_sub(1));
    rates.get(idx).and_then(|v| v.as_f64())
}

/// 面板「类目」常是路径串（如「住宅和花园/沥水篮」），而费率表 key 是单级名称。
/// 规则：整串精确 → 从末级到首段逐级**精确**匹配；禁止子串模糊匹配，避免
/// 「篮」误配「篮球架」这类张冠李戴。返回实际命中的 key 便于日志溯源。
pub(crate) fn lookup_category_key(tariffs: &HashMap<String, Value>, name: &str) -> Option<String> {
    let full = name.trim();
    if full.is_empty() {
        return None;
    }
    if tariffs.contains_key(full) {
        return Some(full.to_string());
    }
    let segments: Vec<&str> = full
        .split(|c| matches!(c, '/' | '>' | '|' | '\\'))
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    for seg in segments.into_iter().rev() {
        if tariffs.contains_key(seg) {
            return Some(seg.to_string());
        }
    }
    None
}

/// 异步拉取并缓存描述类目树，建立 description_category_id -> 名称 映射。
/// 依赖已配置的 Ozon Client-Id / Api-Key（调用可用的 /v1/description-category/tree）。
async fn ensure_cat_tree() -> Option<HashMap<i64, String>> {
    if let Ok(g) = CAT_TREE.lock() {
        if let Some(m) = g.as_ref() {
            return Some(m.clone());
        }
    }
    let (client_id, api_key) = ozon_creds();
    if client_id.is_empty() || api_key.is_empty() {
        return None;
    }
    let base = crate::config::load()
        .get("ozon")
        .and_then(|v| v.get("api_base"))
        .and_then(|v| v.as_str())
        .unwrap_or("https://api-seller.ozon.ru")
        .to_string();
    let client = crate::egress::direct_client();
    let resp = client
        .post(format!("{}/v1/description-category/tree", base))
        .json(&serde_json::json!({ "language": "RU" }))
        .header("Client-Id", client_id)
        .header("Api-Key", api_key)
        .send()
        .await
        .ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let body: Value = resp.json().await.ok()?;
    let mut map: HashMap<i64, String> = HashMap::new();
    if let Some(result) = body.get("result").and_then(|v| v.as_array()) {
        fn walk(arr: &[Value], map: &mut HashMap<i64, String>) {
            for node in arr {
                if let Some(id) = node.get("description_category_id").and_then(|v| v.as_i64()) {
                    if let Some(name) = node.get("category_name").and_then(|v| v.as_str()) {
                        map.entry(id).or_insert_with(|| name.to_string());
                    }
                }
                if let Some(children) = node.get("children").and_then(|v| v.as_array()) {
                    walk(children, map);
                }
            }
        }
        walk(result, &mut map);
    }
    if let Ok(mut g) = CAT_TREE.lock() {
        *g = Some(map.clone());
    }
    Some(map)
}

/// 根据 description_category_id 解析类目名称（用于去费率表查佣金）。
pub async fn category_name_from_id(id: i64) -> Option<String> {
    if id <= 0 {
        return None;
    }
    let map = ensure_cat_tree().await?;
    map.get(&id).cloned()
}

/// 从 Ozon 佣金接口响应里稳健提取佣金率（小数，如 0.15 = 15%）。
/// 兼容多种返回结构：items[0].commission.percentage / .percent、
/// items[0].percent、result.items[0].commission.percentage 等。
/// 数值可能是小数(0.15)或百分比整数(15)，统一归一化到 0~1。
fn extract_commission_rate(v: &Value) -> Option<f64> {
    let items = v
        .get("items")
        .and_then(|x| x.as_array())
        .or_else(|| {
            v.get("result")
                .and_then(|r| r.get("items"))
                .and_then(|x| x.as_array())
        })
        .or_else(|| {
            v.get("result")
                .and_then(|r| r.get("item"))
                .and_then(|x| x.as_array())
        })?;
    if items.is_empty() {
        return None;
    }
    let probe = |node: &Value| -> Option<f64> {
        // 优先取 commission 对象的百分比；也兼容直接 percent 字段
        let mut cand = Vec::new();
        if let Some(c) = node.get("commission").and_then(|x| x.as_object()) {
            for k in ["percentage", "percent", "commission_percent"] {
                if let Some(n) = c.get(k).and_then(|x| x.as_f64()) {
                    cand.push(n);
                }
            }
        }
        for k in ["percentage", "percent", "commission_percent", "commission"] {
            if let Some(n) = node.get(k).and_then(|x| x.as_f64()) {
                cand.push(n);
            }
        }
        for rate in cand {
            if rate > 0.0 && rate < 1.0 {
                return Some(rate);
            }
            if rate >= 1.0 && rate <= 100.0 {
                return Some(rate / 100.0);
            }
        }
        None
    };
    for it in items {
        if let Some(r) = probe(it) {
            return Some(r);
        }
    }
    None
}

/// 通过 Ozon Seller API 按类目 ID 实时查询佣金率（小数，如 0.15 = 15%）。
/// 需配置 Client-Id + Api-Key（设置页或店铺配置 shops 表）。
/// 接口异常 / 无凭证 / 数据中心 IP 被 WAF 拦截（403）时返回 None，由调用方回退 Excel 费率表。
///
/// 正确端点（Ozon Seller API "Get commission rates"）：
///   POST {base}/v2/commission/category/tariff
///   请求体：{ "category_id": <描述类目id>, "last_category_id": <描述类目id> }
///   响应：{ "items": [ { "commission": { "percentage": 0.12 }, ... } ] }
pub async fn seller_commission_rate(category_id: i64, _delivery_type: &str) -> Option<f64> {
    let (client_id, api_key) = ozon_creds();
    if client_id.is_empty() || api_key.is_empty() || category_id <= 0 {
        return None;
    }
    let base = crate::config::load()
        .get("ozon")
        .and_then(|v| v.get("api_base"))
        .and_then(|v| v.as_str())
        .unwrap_or("https://api-seller.ozon.ru")
        .to_string();
    let cli = crate::egress::direct_client();
    let body = serde_json::json!({
        "category_id": category_id,
        "last_category_id": category_id
    });
    // 依次尝试 v2 / v1 路径，兼容不同版本接口。
    for path in [
        "/v2/commission/category/tariff",
        "/v1/commission/category/tariff",
    ] {
        let url = format!("{}{}", base, path);
        let resp = match cli
            .post(&url)
            .json(&body)
            .header("Client-Id", &client_id)
            .header("Api-Key", &api_key)
            .timeout(std::time::Duration::from_secs(15))
            .send()
            .await
        {
            Ok(r) if r.status().is_success() => r,
            _ => continue,
        };
        let v: Value = match resp.json().await {
            Ok(j) => j,
            Err(_) => continue,
        };
        if let Some(rate) = extract_commission_rate(&v) {
            return Some(rate);
        }
    }
    None
}
