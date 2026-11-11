//! 物流商计价。
//!
//! 重要说明（真实性与数据来源）：
//! - 第三方跨境物流商的费率属于商业合约价，**没有任何公开 API 可实时获取**，
//!   各物流公司仅有各自内部的报价系统。因此费率不能写死在代码里当“真实值”用。
//! - 费率改为从 `data/logistics.json` 加载，由用户按自己拿到的真实报价填写/维护。
//!   本文件内置一份「占位示例」仅用于演示计算公式，正式使用前请替换为真实合约价。
//! - 运费公式与 Ozon 官方文档一致（体积重量，系数默认 12000）：
//!     体积重量(kg) = 长(cm) × 宽(cm) × 高(cm) / 系数
//!     计费重量(kg) = max(实际重量, 体积重量)
//!     运费(¥)      = 固定费 + 计费重量(kg) × 每公斤费率
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

#[derive(Debug, Clone)]
pub struct ShippingMethod {
    pub id: String,
    pub name: String,
    pub fixed_fee_rmb: f64,
    pub per_kg_rate_rmb: f64,
    pub volumetric_coeff: f64,
}

#[derive(Debug, Clone)]
pub struct LogisticsProvider {
    pub id: String,
    pub name: String,
    pub methods: Vec<ShippingMethod>,
}

/// 进程内缓存，避免每次计算都读盘。
static CACHE: Mutex<Option<Value>> = Mutex::new(None);

fn config_path() -> PathBuf {
    // 与 db.rs 的数据目录保持一致：server/data
    crate::db::data_dir().join("logistics.json")
}

/// 内置占位示例（非真实报价，仅供公式演示）。正式使用请改 data/logistics.json。
fn default_config() -> Value {
    json!({
            "note": "Ozon 跨境仅支持 OGL（Ozon Global Logistics）。费率来自 Ozon 官方 OGL 费率表（OGL_ENG_CN_24_08_26_added_Pick-up，Pick-up 上门取件 / Self-Drop 卖家自送费率一致）。运费=固定费(一票)+计费重量(kg)×每公斤费率；Extra Small/Budget/Small/Premium Small 按实际重量，Big/Premium Big 按 max(实重,长×宽×高cm÷12000)。OGL 评分组按货值×重量分档（Budget≤1500₽/Standard 1501–7000₽/Premium 7001–250000₽），各档已声明 max_value_rub / min_value_rub / max_weight_kg，运输方式选「自动匹配」即按商品货值(采集价₽)×重量选档；货值未知时只允许无货值上限的高端档，保守计费。",
            "volumetric_coeff": 12000,
            "tiers": {
                "note": "运输方式选「自动匹配」时使用的档位准入规则（max_side_cm=最长边上限，max_weight_kg=实重上限，null/缺省=不限）。请按物流商真实合约档位修改。",
                "extra_small": {"max_side_cm": 22.0, "max_weight_kg": 1.5},
                "small": {"max_side_cm": 40.0, "max_weight_kg": 10.0},
                "big": {"max_side_cm": null, "max_weight_kg": null}
            },
            "carriers": [
                {
                    "id": "ogl", "name": "OGL（Ozon Global Logistics）", "auto_match": true,
                    "methods": [
                        {"id":"ogl_extra_small","name":"OGL 特小件 · ≤500g · 货值≤1500₽ · 按实重","fixed_fee_rmb":2.9,"per_kg_rate_rmb":24.7,"volumetric_coeff":12000,"weight_basis":"physical","max_weight_kg":0.5,"max_value_rub":1500},
                        {"id":"ogl_budget","name":"OGL 经济 · 0.5–35kg · 货值≤1500₽ · 按实重","fixed_fee_rmb":22.25,"per_kg_rate_rmb":16.4,"volumetric_coeff":12000,"weight_basis":"physical","max_weight_kg":35,"max_value_rub":1500},
                        {"id":"ogl_small","name":"OGL 标准小件 · ≤2kg · 货值1501–7000₽ · 按实重","fixed_fee_rmb":15.48,"per_kg_rate_rmb":24.2,"volumetric_coeff":12000,"weight_basis":"physical","max_weight_kg":2,"min_value_rub":1500,"max_value_rub":7000},
                        {"id":"ogl_big","name":"OGL 标准大件 · 2–35kg · 货值1501–7000₽ · 实重/体积取大","fixed_fee_rmb":34.82,"per_kg_rate_rmb":16.4,"volumetric_coeff":12000,"weight_basis":"max","max_weight_kg":35,"min_value_rub":1500,"max_value_rub":7000},
                        {"id":"ogl_premium_small","name":"OGL 高端小件 · ≤5kg · 货值>7000₽ · 按实重","fixed_fee_rmb":21.28,"per_kg_rate_rmb":24.2,"volumetric_coeff":12000,"weight_basis":"physical","max_weight_kg":5,"min_value_rub":7000},
                        {"id":"ogl_premium_big","name":"OGL 高端大件 · 5–35kg · 货值>7000₽ · 实重/体积取大","fixed_fee_rmb":59.97,"per_kg_rate_rmb":22.2,"volumetric_coeff":12000,"weight_basis":"max","max_weight_kg":35,"min_value_rub":7000}
                    ],
                    "drop_off_points": []
                }
            ],
        "tail": {
            "note": "尾程（俄罗斯境内末端配送，如 CDEK/邮政/自提点）费率，请按你的真实合约价填写。结构：regions 为 区域名 -> (fixed_fee_rmb, per_kg_rate_rmb, volumetric_coeff)；default_region 为未指定区域时的兜底。",
            "default_region": "Москва",
            "regions": {}
        }
    })
}

/// 计算尾程运费（俄罗斯境内末端配送：CDEK/邮政/自提点等）。
/// 按目的地区域配置费率（用户真实合约价），公式同国际物流：计费重量=max(实际,体积)；运费=固定+每公斤×计费重量。
/// 未配置任何区域费率时返回 configured:false（如实显示，不伪造）。
pub fn calculate_tail(
    weight_kg: f64,
    length_cm: f64,
    width_cm: f64,
    height_cm: f64,
    region: &str,
) -> Value {
    let cfg = load_config();
    log::info!(
        "[尾程运费] 开始计算: 重量={}kg, 尺寸={}x{}x{}cm, 区域='{}'",
        weight_kg,
        length_cm,
        width_cm,
        height_cm,
        region
    );
    let tail = cfg.get("tail");
    let regions = tail
        .and_then(|t| t.get("regions"))
        .and_then(|r| r.as_object());
    let default_region = tail
        .and_then(|t| t.get("default_region"))
        .and_then(|v| v.as_str())
        .unwrap_or("");
    log::info!(
        "[尾程运费] 默认区域='{}', 已配置区域数={}",
        default_region,
        regions.map(|r| r.len()).unwrap_or(0)
    );
    let region_cfg = regions
        .and_then(|r| r.get(region))
        .or_else(|| regions.and_then(|r| r.get(default_region)));
    let rc = match region_cfg {
        Some(c) => c,
        None => {
            log::warn!(
                "[尾程运费] 未找到区域配置: 请求区域='{}', 默认区域='{}'。请检查 logistics.json 中的 tail.regions",
                region, default_region
            );
            return json!({
                "ok": false,
                "configured": false,
                "error": "未配置尾程运费区域费率，请到「物流配置」页填写目的地区域的真实合约价。"
            });
        }
    };
    let fixed = rc
        .get("fixed_fee_rmb")
        .and_then(|v| v.as_f64())
        .unwrap_or(0.0);
    let per_kg = rc
        .get("per_kg_rate_rmb")
        .and_then(|v| v.as_f64())
        .unwrap_or(0.0);
    let coeff_default = rc
        .get("volumetric_coeff")
        .and_then(|v| v.as_f64())
        .filter(|v| *v > 0.0)
        .unwrap_or(
            cfg.get("volumetric_coeff")
                .and_then(|v| v.as_f64())
                .unwrap_or(12000.0),
        );
    log::info!(
        "[尾程运费] 命中区域配置: 固定费={}元, 每公斤费率={}元, 体积系数={}",
        fixed,
        per_kg,
        coeff_default
    );
    let actual = weight_kg.max(0.0);
    let mut chargeable = actual;
    let mut used_volumetric = false;
    if length_cm > 0.0 && width_cm > 0.0 && height_cm > 0.0 {
        let vol = (length_cm * width_cm * height_cm) / coeff_default;
        log::info!("[尾程运费] 体积重量={}kg, 实际重量={}kg", vol, actual);
        if vol > actual {
            chargeable = vol;
            used_volumetric = true;
        }
    } else {
        log::info!("[尾程运费] 未提供完整尺寸，按实际重量计费");
    }
    let freight = fixed + chargeable * per_kg;
    log::info!(
        "[尾程运费] 计算完成: 计费重量={}kg, 使用体积重量={}, 运费={}元",
        chargeable,
        used_volumetric,
        round2(freight)
    );
    json!({
        "ok": true,
        "configured": true,
        "freight": round2(freight),
        "chargeable_weight_kg": round3(chargeable),
        "used_volumetric": used_volumetric
    })
}

fn round2(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}
fn round3(v: f64) -> f64 {
    (v * 1000.0).round() / 1000.0
}

/// 读取配置：优先 data/logistics.json；不存在则用内置占位示例并写盘。
pub fn load_config() -> Value {
    if let Ok(g) = CACHE.lock() {
        if let Some(c) = g.as_ref() {
            return c.clone();
        }
    }
    let path = config_path();
    let cfg = if path.exists() {
        match std::fs::read_to_string(&path) {
            Ok(s) => serde_json::from_str(&s).unwrap_or_else(|_| default_config()),
            Err(_) => default_config(),
        }
    } else {
        let d = default_config();
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let _ = std::fs::write(&path, serde_json::to_string_pretty(&d).unwrap_or_default());
        d
    };
    if let Ok(mut g) = CACHE.lock() {
        *g = Some(cfg.clone());
    }
    cfg
}

/// 覆盖保存配置（供 UI 编辑后回写）。
pub fn save_config(cfg: &Value) -> bool {
    let path = config_path();
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let ok = std::fs::write(&path, serde_json::to_string_pretty(cfg).unwrap_or_default()).is_ok();
    if ok {
        if let Ok(mut g) = CACHE.lock() {
            *g = Some(cfg.clone());
        }
    }
    ok
}

pub fn list_providers() -> Value {
    let cfg = load_config();
    let carriers = cfg
        .get("carriers")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    json!(carriers)
}

/// 根据速率表 + 实际重量 + 尺寸计算国际运费（货值未知的兼容入口）。
/// weight_kg：实际重量(kg)；length/width/height_cm：商品三边(cm)，未知传 0。
/// 返回 freight（¥）、计费重量(kg)、是否使用体积重量、备注。
pub fn calculate(
    provider_id: &str,
    method_id: &str,
    weight_kg: f64,
    length_cm: f64,
    width_cm: f64,
    height_cm: f64,
) -> Value {
    calculate_with_value(
        provider_id, method_id, weight_kg, length_cm, width_cm, height_cm, 0.0,
    )
}

/// 同上，但带上商品货值（采集价，卢布）。OGL 等按【货值 × 重量】分档的物流商
/// 必须用这个入口，否则自动选档拿不到货值、只能按最高货值档保守计费。
pub fn calculate_with_value(
    provider_id: &str,
    method_id: &str,
    weight_kg: f64,
    length_cm: f64,
    width_cm: f64,
    height_cm: f64,
    value_rub: f64,
) -> Value {
    // 自动匹配：运输方式填 "auto" 时，按本商品的货值/尺寸/重量在物流商方法集里挑最便宜的合规档位。
    // 显式指定 method 的行为完全不变（旧任务不受影响）。
    if method_id == crate::logistics_auto::AUTO_METHOD_ID {
        return crate::logistics_auto::calculate_best(
            provider_id, weight_kg, length_cm, width_cm, height_cm, value_rub,
        );
    }
    log::info!(
        "[国际运费] 开始计算: provider='{}', method='{}', 重量={}kg, 尺寸={}x{}x{}cm",
        provider_id,
        method_id,
        weight_kg,
        length_cm,
        width_cm,
        height_cm
    );
    let cfg = load_config();
    let coeff_default = cfg
        .get("volumetric_coeff")
        .and_then(|v| v.as_f64())
        .unwrap_or(12000.0);
    let carriers = cfg
        .get("carriers")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let mut found_method: Option<Value> = None;
    let mut found_provider_name: Option<String> = None;
    for c in carriers {
        if c.get("id").and_then(|v| v.as_str()) != Some(provider_id) {
            continue;
        }
        found_provider_name = c
            .get("name")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string());
        let methods = c
            .get("methods")
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default();
        for m in methods {
            if m.get("id").and_then(|v| v.as_str()) == Some(method_id) {
                found_method = Some(m.clone());
                break;
            }
        }
    }
    let m = match found_method {
        Some(m) => m,
        None => {
            log::warn!(
                "[国际运费] 未找到物流商或运输方式: provider='{}'({}), method='{}'。请检查 logistics.json 配置",
                provider_id,
                found_provider_name.as_deref().unwrap_or("未知"),
                method_id
            );
            return json!({ "ok": false, "error": "未找到该物流商或运输方式" });
        }
    };
    let fixed = m
        .get("fixed_fee_rmb")
        .and_then(|v| v.as_f64())
        .unwrap_or(0.0);
    let per_kg = m
        .get("per_kg_rate_rmb")
        .and_then(|v| v.as_f64())
        .unwrap_or(0.0);
    let coeff = m
        .get("volumetric_coeff")
        .and_then(|v| v.as_f64())
        .filter(|v| *v > 0.0)
        .unwrap_or(coeff_default);
    log::info!(
        "[国际运费] 命中费率: provider='{}'({}), method='{}'({}), 固定费={}元, 每公斤费率={}元, 体积系数={}",
        provider_id,
        found_provider_name.as_deref().unwrap_or("未知"),
        method_id,
        m.get("name").and_then(|v| v.as_str()).unwrap_or("未知"),
        fixed,
        per_kg,
        coeff
    );

    let actual = weight_kg.max(0.0);
    let mut used_volumetric = false;
    let mut chargeable = actual;
    let mut note = String::new();
    // OGL 等按「实际重量」计费的评分组：不取体积重（官方口径）。缺省按 max(实重, 体积重)。
    let weight_basis = m
        .get("weight_basis")
        .and_then(|v| v.as_str())
        .unwrap_or("max");
    let has_dims = length_cm > 0.0 && width_cm > 0.0 && height_cm > 0.0;
    if weight_basis == "physical" {
        note = "该评分组按实际重量计费（OGL 官方，不取体积重）".to_string();
        log::info!(
            "[国际运费] weight_basis=physical，按实际重量 {}kg 计费（不取体积重）",
            actual
        );
    } else if has_dims {
        let vol = (length_cm * width_cm * height_cm) / coeff; // kg
        log::info!(
            "[国际运费] 体积重量={}kg, 实际重量={}kg, 系数={}",
            vol,
            actual,
            coeff
        );
        if vol > actual {
            chargeable = vol;
            used_volumetric = true;
        }
    } else {
        note = "未提供商品尺寸，按实际重量计费（体积重量未参与）".to_string();
        log::info!("[国际运费] 未提供完整尺寸，按实际重量计费");
    }
    let freight = fixed + chargeable * per_kg;
    log::info!(
        "[国际运费] 计算完成: 计费重量={}kg, 使用体积重量={}, 运费={}元, 备注='{}'",
        chargeable,
        used_volumetric,
        round2(freight),
        note
    );
    json!({
        "ok": true,
        "freight": round2(freight),
        "chargeable_weight_kg": round3(chargeable),
        "actual_weight_kg": round3(actual),
        "used_volumetric": used_volumetric,
        "note": note
    })
}

// ─────────────────────────── 物流数据同步 ───────────────────────────

/// 一次同步的合并统计（用于 UI 反馈）。
struct MergeStats {
    carriers_added: usize,
    methods_added: usize,
    rates_kept: usize,
}

/// 随包物流数据源文件。
///
/// 打包后 Tauri 把 bundle 的 `data/` 作为种子（`CATEGORY_SEED_DB` 指向其中的
/// `app.db`），同目录的 `logistics.json` 即最新结构数据；开发态回退到仓库内的
/// `data/logistics.json` / `server/data/logistics.json`。
fn seed_source_path() -> Option<PathBuf> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Ok(p) = std::env::var("LOGISTICS_SEED_JSON") {
        if !p.trim().is_empty() {
            candidates.push(PathBuf::from(p));
        }
    }
    if let Ok(db) = std::env::var("CATEGORY_SEED_DB") {
        if let Some(dir) = PathBuf::from(db.trim()).parent() {
            candidates.push(dir.join("logistics.json"));
        }
    }
    candidates.push(PathBuf::from("data/logistics.json"));
    candidates.push(PathBuf::from("server/data/logistics.json"));
    let current = config_path();
    candidates
        .into_iter()
        .find(|p| p.exists() && p.as_path() != current.as_path())
}

/// 合并 method 列表：以源为骨架，用户已填的费率（>0）优先保留。
fn merge_methods(current: &[Value], source: &[Value], stats: &mut MergeStats) -> Vec<Value> {
    let mut out = source.to_vec();
    for m in &mut out {
        let id = m.get("id").and_then(|v| v.as_str()).unwrap_or("");
        let Some(cur) = current
            .iter()
            .find(|c| c.get("id").and_then(|v| v.as_str()) == Some(id))
        else {
            stats.methods_added += 1;
            continue;
        };
        let Some(obj) = m.as_object_mut() else {
            continue;
        };
        for fee in ["fixed_fee_rmb", "per_kg_rate_rmb"] {
            let user = cur.get(fee).and_then(|v| v.as_f64()).unwrap_or(0.0);
            if user > 0.0 {
                obj.insert(fee.to_string(), json!(user));
                stats.rates_kept += 1;
            }
        }
    }
    // 用户自建、源里没有的方法保留。
    for cur in current {
        if !source.iter().any(|s| s.get("id") == cur.get("id")) {
            out.push(cur.clone());
        }
    }
    out
}

/// 合并 carrier 列表：按 id 对齐，源数据刷新结构与揽收点，费率沿用用户值。
fn merge_carriers(current: &[Value], source: &[Value], stats: &mut MergeStats) -> Vec<Value> {
    let mut out = Vec::new();
    for s in source {
        let id = s.get("id").and_then(|v| v.as_str()).unwrap_or("");
        let cur = current
            .iter()
            .find(|c| c.get("id").and_then(|v| v.as_str()) == Some(id));
        let mut carrier = s.clone();
        match cur {
            Some(cur) => {
                let cur_methods = cur
                    .get("methods")
                    .and_then(|v| v.as_array())
                    .cloned()
                    .unwrap_or_default();
                let src_methods = s
                    .get("methods")
                    .and_then(|v| v.as_array())
                    .cloned()
                    .unwrap_or_default();
                let methods = merge_methods(&cur_methods, &src_methods, stats);
                if let Some(obj) = carrier.as_object_mut() {
                    obj.insert("methods".to_string(), json!(methods));
                }
            }
            None => stats.carriers_added += 1,
        }
        out.push(carrier);
    }
    // 用户自建的物流商保留。
    for cur in current {
        if !source.iter().any(|s| s.get("id") == cur.get("id")) {
            out.push(cur.clone());
        }
    }
    out
}

/// 用指定源文件合并当前配置并落盘。
///
/// 合并口径：新增物流商/档位/揽收点直接进；同名档位的 `fixed_fee_rmb` /
/// `per_kg_rate_rmb` 只在该值缺失或为 0 时用源数据补，**不覆盖用户已填报价**。
pub fn sync_from_source(src: &Path) -> Value {
    let text = match std::fs::read_to_string(src) {
        Ok(t) => t,
        Err(e) => {
            return json!({ "ok": false, "error": format!("读取 {} 失败: {}", src.display(), e) })
        }
    };
    let source: Value = match serde_json::from_str(&text) {
        Ok(v) => v,
        Err(e) => {
            return json!({ "ok": false, "error": format!("解析 {} 失败: {}", src.display(), e) })
        }
    };
    let source_carriers = source
        .get("carriers")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    if source_carriers.is_empty() {
        return json!({ "ok": false, "error": "源文件没有 carriers，拒绝用空数据覆盖" });
    }

    let current = load_config();
    let current_carriers = current
        .get("carriers")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let mut stats = MergeStats {
        carriers_added: 0,
        methods_added: 0,
        rates_kept: 0,
    };
    let carriers = merge_carriers(&current_carriers, &source_carriers, &mut stats);

    let mut merged = current.clone();
    if let Some(obj) = merged.as_object_mut() {
        obj.insert("carriers".to_string(), json!(carriers));
        for k in ["volumetric_coeff", "tiers", "note"] {
            if let Some(v) = source.get(k) {
                obj.insert(k.to_string(), v.clone());
            }
        }
    }
    if !save_config(&merged) {
        return json!({ "ok": false, "error": "写入 logistics.json 失败" });
    }

    let total = merged
        .get("carriers")
        .and_then(|v| v.as_array())
        .map(|a| a.len())
        .unwrap_or(0);
    log::info!(
        "[logistics_sync] 同步完成 | 源={} 新增物流商={} 新增档位={} 保留费率={} 总计={}",
        src.display(),
        stats.carriers_added,
        stats.methods_added,
        stats.rates_kept,
        total
    );
    json!({
        "ok": true,
        "source": src.display().to_string(),
        "carriers_added": stats.carriers_added,
        "methods_added": stats.methods_added,
        "rates_kept": stats.rates_kept,
        "carriers_total": total,
    })
}

/// 同步入口：找到随包源文件后合并进当前可写目录。
pub fn sync_data() -> Value {
    match seed_source_path() {
        Some(p) => sync_from_source(&p),
        None => json!({ "ok": false, "error": "未找到随包物流数据文件（data/logistics.json）" }),
    }
}

#[cfg(test)]
#[path = "tests_logistics_sync.rs"]
mod tests_logistics_sync;
