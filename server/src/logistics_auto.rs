//! 国际运费「自动匹配档位」：按单个商品的尺寸/重量，在物流商的方法集里挑最便宜的合规档位。
//!
//! 背景（线上真实成本事故）：任务里只能选一个固定运输方式。若选 ATC 的
//! `all_methods`（固定费 ¥27.33 + ¥33.69/kg），一个 120g 的小饰品会被算到 ¥34.74，
//! 而同一物流商的 `atc_economy_extra_small`（固定费 ¥3.37 + ¥28.1/kg）只要 ¥9.55。
//! 固定费吃掉了 79% 的成本，档位选错直接决定这个品「能不能做」。
//!
//! 本模块把选择权从「任务级一刀切」下沉到「商品级」：
//!   1) 从方法 id/name 推断档位（extra_small / small / big），或用方法上的 `tier` 字段显式指定；
//!   2) 用 `logistics.json` 的 `tiers` 规则判定准入（max_side_cm / max_weight_kg），
//!      未配置时用本文件内置的保守默认值；
//!   3) 对全部合规候选算一遍运费，取最便宜的那个，再把结果交给 `logistics::calculate`
//!      生成与显式选择完全同构的返回值（调用方无感）。
//!
//! 缺尺寸/缺重量时不猜：档位准入无法确认即视为不合格，只有「无上限档位」参与，
//! 也就是退化成最保守（通常最贵）的选择，绝不因为数据缺失而少算运费。

use serde_json::{json, Value};

/// `tasks.shipping_method` 里代表「自动匹配」的保留值。
pub const AUTO_METHOD_ID: &str = "auto";

/// 包裹档位。顺序即从小到大，用于日志与兜底判断。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tier {
    ExtraSmall,
    Small,
    Big,
}

impl Tier {
    /// 在 `logistics.json` 的 `tiers` / 方法的 `tier` 字段里使用的键。
    pub fn key(self) -> &'static str {
        match self {
            Tier::ExtraSmall => "extra_small",
            Tier::Small => "small",
            Tier::Big => "big",
        }
    }

    fn from_key(s: &str) -> Option<Tier> {
        match s.trim().to_lowercase().as_str() {
            "extra_small" | "extrasmall" | "very_small" => Some(Tier::ExtraSmall),
            "small" => Some(Tier::Small),
            "big" | "large" | "oversize" => Some(Tier::Big),
            _ => None,
        }
    }
}

/// 档位准入规则。`None` 表示该维度不限。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TierRule {
    pub max_side_cm: Option<f64>,
    pub max_weight_kg: Option<f64>,
}

/// 内置默认规则：仅在 `logistics.json` 未给出 `tiers` 时使用。
/// 数值是保守估计——宁可把小件判成大件（多算运费），也不能反过来少算成本。
/// 真实合约档位请写进 `logistics.json` 的 `tiers` 段覆盖。
pub fn default_rule(tier: Tier) -> TierRule {
    match tier {
        Tier::ExtraSmall => TierRule {
            max_side_cm: Some(22.0),
            max_weight_kg: Some(1.5),
        },
        Tier::Small => TierRule {
            max_side_cm: Some(40.0),
            max_weight_kg: Some(10.0),
        },
        Tier::Big => TierRule {
            max_side_cm: None,
            max_weight_kg: None,
        },
    }
}

/// 从方法 id/name 推断档位；判不出来返回 `None`（该方式不参与自动匹配）。
/// 顺序敏感：`extra_small` 必须优先于 `small` 判断。
pub fn parse_tier(method_id: &str, method_name: &str) -> Option<Tier> {
    let s = format!("{} {}", method_id, method_name).to_lowercase();
    let s = s.replace('-', "_");
    if s.contains("extra_small") || s.contains("extra small") {
        Some(Tier::ExtraSmall)
    } else if s.contains("small") {
        Some(Tier::Small)
    } else if s.contains("big") || s.contains("large") {
        Some(Tier::Big)
    } else {
        None
    }
}

/// 取某档位的生效规则：配置优先，缺项回落到默认值。
pub fn rule_for(cfg: &Value, tier: Tier) -> TierRule {
    let d = default_rule(tier);
    let node = cfg.get("tiers").and_then(|t| t.get(tier.key()));
    let pick = |field: &str| {
        node.and_then(|n| n.get(field))
            .and_then(|v| v.as_f64())
            .filter(|v| *v > 0.0)
    };
    TierRule {
        max_side_cm: pick("max_side_cm").or(d.max_side_cm),
        max_weight_kg: pick("max_weight_kg").or(d.max_weight_kg),
    }
}

/// 准入判定。缺尺寸/缺重量时，凡是有该维度上限的档位一律不合格。
pub fn is_eligible(rule: &TierRule, weight_kg: f64, l: f64, w: f64, h: f64) -> bool {
    if let Some(max_side) = rule.max_side_cm {
        if !(l > 0.0 && w > 0.0 && h > 0.0) {
            return false;
        }
        if l.max(w).max(h) > max_side {
            return false;
        }
    }
    if let Some(max_w) = rule.max_weight_kg {
        if !(weight_kg > 0.0) {
            return false;
        }
        if weight_kg > max_w {
            return false;
        }
    }
    true
}

/// 显式分档（按货值 × 重量）：OGL 六档用这套规则，优先级高于尺寸档位推断。
#[derive(Debug, Clone, Default)]
pub struct Limits {
    /// 该档位的重量上限（kg，含边界）；None = 不限。
    pub max_weight: Option<f64>,
    /// 该档位的货值上限（₽，含边界）；None = 不限。
    pub max_value_rub: Option<f64>,
    /// 该档位的货值下限（₽，含边界）；None = 不限。
    pub min_value_rub: Option<f64>,
    /// 该档位按实际重量计费（不取体积重）；OGL 小件档为 true。
    pub physical_only: bool,
}

impl Limits {
    /// 是否声明了「按货值/重量」的显式分档（声明后不再走尺寸档位推断）。
    pub fn is_declared(&self) -> bool {
        self.max_weight.is_some() || self.max_value_rub.is_some() || self.min_value_rub.is_some()
    }
}

/// 一个可参与自动匹配的候选运输方式。
#[derive(Debug, Clone)]
pub struct Candidate {
    pub id: String,
    pub name: String,
    pub tier: Tier,
    pub fixed_fee: f64,
    pub per_kg: f64,
    pub coeff: f64,
    pub limits: Limits,
}

/// 显式分档的准入判定。
/// 货值未知（<=0）时**只有不设货值上限的档位**参与（保守：按最高货值档计费），
/// 绝不因为缺数据把高货值商品算进低货值档。
pub fn limits_eligible(limits: &Limits, weight_kg: f64, value_rub: f64) -> bool {
    if let Some(max_w) = limits.max_weight {
        if !(weight_kg > 0.0) || weight_kg > max_w {
            return false;
        }
    }
    if let Some(max_v) = limits.max_value_rub {
        if !(value_rub > 0.0) || value_rub > max_v {
            return false;
        }
    }
    if let Some(min_v) = limits.min_value_rub {
        if value_rub > 0.0 && value_rub < min_v {
            return false;
        }
    }
    true
}

/// 收集某物流商下「档位可判定」的方法；判不出档位的（如 all_methods）不参与。
/// 声明了货值/重量上限的方法（OGL 六档）不再依赖尺寸档位推断。
pub fn candidates(cfg: &Value, provider_id: &str) -> Vec<Candidate> {
    let default_coeff = cfg
        .get("volumetric_coeff")
        .and_then(|v| v.as_f64())
        .filter(|v| *v > 0.0)
        .unwrap_or(12000.0);
    let method_list = cfg
        .get("carriers")
        .and_then(|v| v.as_array())
        .and_then(|cs| {
            cs.iter()
                .find(|c| c.get("id").and_then(|v| v.as_str()) == Some(provider_id))
        })
        .and_then(|c| c.get("methods"))
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    method_list
        .iter()
        .filter_map(|m| {
            let id = m.get("id").and_then(|v| v.as_str())?.to_string();
            let name = m
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let num = |k: &str| m.get(k).and_then(|v| v.as_f64()).filter(|v| *v > 0.0);
            let limits = Limits {
                max_weight: num("max_weight_kg"),
                max_value_rub: num("max_value_rub"),
                min_value_rub: num("min_value_rub"),
                physical_only: m.get("weight_basis").and_then(|v| v.as_str()) == Some("physical"),
            };
            let tier = m
                .get("tier")
                .and_then(|v| v.as_str())
                .and_then(Tier::from_key)
                .or_else(|| parse_tier(&id, &name));
            if !limits.is_declared() && tier.is_none() {
                return None;
            }
            Some(Candidate {
                id,
                name,
                tier: tier.unwrap_or(Tier::Big),
                fixed_fee: m
                    .get("fixed_fee_rmb")
                    .and_then(|v| v.as_f64())
                    .unwrap_or(0.0),
                per_kg: m
                    .get("per_kg_rate_rmb")
                    .and_then(|v| v.as_f64())
                    .unwrap_or(0.0),
                coeff: m
                    .get("volumetric_coeff")
                    .and_then(|v| v.as_f64())
                    .filter(|v| *v > 0.0)
                    .unwrap_or(default_coeff),
                limits,
            })
        })
        .collect()
}

/// 单候选运费（与 `logistics::calculate` 同一口径：physical 档只看实重，其余取 max(实重, 体积重)）。
/// 只用于排序比较，最终对外数值仍由 `logistics::calculate` 产出。
pub fn freight_value(c: &Candidate, weight_kg: f64, l: f64, w: f64, h: f64) -> f64 {
    let actual = weight_kg.max(0.0);
    let mut chargeable = actual;
    if !c.limits.physical_only && l > 0.0 && w > 0.0 && h > 0.0 {
        let vol = (l * w * h) / c.coeff;
        if vol > chargeable {
            chargeable = vol;
        }
    }
    c.fixed_fee + chargeable * c.per_kg
}

/// 自动匹配的选择结果。
#[derive(Debug, Clone)]
pub struct Pick {
    pub candidate: Candidate,
    pub freight: f64,
    pub considered: Vec<String>,
    pub rejected: Vec<String>,
}

/// 选出最便宜且准入通过的档位；一个都不合格时返回可读错误（调用方按 0 处理并告警）。
/// `value_rub` 为商品货值（采集价，卢布）：<=0 表示未知，此时只允许无货值上限的档位。
pub fn best_method(
    cfg: &Value,
    provider_id: &str,
    weight_kg: f64,
    l: f64,
    w: f64,
    h: f64,
    value_rub: f64,
) -> Result<Pick, String> {
    let all = candidates(cfg, provider_id);
    if all.is_empty() {
        return Err(format!(
            "物流商 '{}' 没有可识别的档位方法（方法 id/name 需含 extra_small/small/big，或加 tier 字段）",
            provider_id
        ));
    }
    let mut best: Option<(Candidate, f64)> = None;
    let mut considered = Vec::new();
    let mut rejected = Vec::new();
    for c in all {
        let label = if c.limits.is_declared() {
            format!("{}[货值/重量档]", c.id)
        } else {
            format!("{}[{}]", c.id, c.tier.key())
        };
        let eligible = if c.limits.is_declared() {
            limits_eligible(&c.limits, weight_kg, value_rub)
        } else {
            is_eligible(&rule_for(cfg, c.tier), weight_kg, l, w, h)
        };
        if !eligible {
            rejected.push(label);
            continue;
        }
        let freight = freight_value(&c, weight_kg, l, w, h);
        considered.push(format!("{}=¥{:.2}", label, freight));
        if best.as_ref().map(|(_, f)| freight < *f).unwrap_or(true) {
            best = Some((c, freight));
        }
    }
    match best {
        Some((candidate, freight)) => Ok(Pick {
            candidate,
            freight,
            considered,
            rejected,
        }),
        None => Err(format!(
            "没有符合条件的档位：{}×{}×{}cm / {}kg / 货值 {}₽（已排除 {}）",
            l,
            w,
            h,
            weight_kg,
            value_rub,
            rejected.join(", ")
        )),
    }
}

/// 该物流商是否禁用自动匹配（carrier 上 `auto_match: false`）。
/// 仅对「未声明货值/重量分档」的旧物流商有实际意义：那些方法只能按尺寸/重量猜档，
/// 高货值商品会被算进低货值档。OGL 六档已声明 `max_value_rub`，可安全开启自动匹配。
fn auto_match_disabled(cfg: &Value, provider_id: &str) -> bool {
    cfg.get("carriers")
        .and_then(|v| v.as_array())
        .and_then(|cs| {
            cs.iter()
                .find(|c| c.get("id").and_then(|v| v.as_str()) == Some(provider_id))
        })
        .and_then(|c| c.get("auto_match"))
        .and_then(|v| v.as_bool())
        .map(|enabled| !enabled)
        .unwrap_or(false)
}

/// 自动匹配入口：选档 → 用标准口径算出返回值 → 附加本次选择的可追溯信息。
pub fn calculate_best(
    provider_id: &str,
    weight_kg: f64,
    l: f64,
    w: f64,
    h: f64,
    value_rub: f64,
) -> Value {
    let cfg = crate::logistics::load_config();
    if auto_match_disabled(&cfg, provider_id) {
        let msg = format!(
            "物流商 '{}' 的评分组取决于货值与重量，自动匹配已禁用，请手动选择对应档位",
            provider_id
        );
        log::info!("[国际运费][auto] {}", msg);
        return json!({ "ok": false, "auto": true, "error": msg });
    }
    let pick = match best_method(&cfg, provider_id, weight_kg, l, w, h, value_rub) {
        Ok(p) => p,
        Err(e) => {
            log::warn!("[国际运费][auto] 自动匹配失败: {}", e);
            return json!({ "ok": false, "auto": true, "error": e });
        }
    };
    let mut res = crate::logistics::calculate(provider_id, &pick.candidate.id, weight_kg, l, w, h);
    log::info!(
        "[国际运费][auto] 选中 '{}'({}) 档位={} 运费=¥{:.2}；货值={}₽；候选 {:?}；排除 {:?}",
        pick.candidate.id,
        pick.candidate.name,
        pick.candidate.tier.key(),
        pick.freight,
        value_rub,
        pick.considered,
        pick.rejected
    );
    res["auto"] = json!(true);
    res["method"] = json!(pick.candidate.id);
    res["method_name"] = json!(pick.candidate.name);
    res["tier"] = json!(pick.candidate.tier.key());
    res["value_rub"] = json!(value_rub);
    res["considered"] = json!(pick.considered);
    res
}

/// 物流档位压线涨档试算结果（90%～100% 边界触发）。
#[derive(Debug, Clone, PartialEq)]
pub struct NextTierStress {
    pub current_tier: String,
    pub next_tier: String,
    pub current_freight: f64,
    pub next_freight: f64,
    pub trigger_reason: String,
}

/// 探测是否贴近当前档位 90%～100% 上限，并返回越线后的 `[weight_kg, l, w, h]` 与原因。
fn detect_boundary_probe(
    cfg: &Value,
    cand: &Candidate,
    weight_kg: f64,
    l: f64,
    w: f64,
    h: f64,
) -> Option<([f64; 4], String)> {
    if cand.limits.is_declared() {
        let mw = cand.limits.max_weight?;
        if weight_kg >= mw * 0.90 && weight_kg <= mw {
            return Some((
                [mw + 0.01, l, w, h],
                format!(
                    "实重 {weight_kg:.2}kg 贴近 {} 档位上限 {mw:.2}kg",
                    cand.name
                ),
            ));
        }
        return None;
    }
    let rule = rule_for(cfg, cand.tier);
    if let Some(mw) = rule.max_weight_kg {
        if weight_kg >= mw * 0.90 && weight_kg <= mw {
            return Some((
                [mw + 0.01, l, w, h],
                format!("实重 {weight_kg:.2}kg 贴近 {} 上限 {mw:.2}kg", cand.name),
            ));
        }
    }
    if let Some(ms) = rule.max_side_cm {
        let max_side = l.max(w).max(h);
        if max_side >= ms * 0.90 && max_side <= ms {
            let bump = |v: f64| {
                if (v - max_side).abs() < 1e-6 {
                    ms + 0.1
                } else {
                    v
                }
            };
            return Some((
                [weight_kg, bump(l), bump(w), bump(h)],
                format!("最长边 {max_side:.1}cm 贴近 {} 上限 {ms:.1}cm", cand.name),
            ));
        }
    }
    None
}

/// 基于显式配置 JSON 计算物流档位压线涨档影响（纯函数，便于单元测试）。
pub fn next_tier_shipping_stress_with_cfg(
    cfg: &Value,
    provider_id: &str,
    method_id: &str,
    weight_kg: f64,
    dims_cm: [f64; 3],
    value_rub: f64,
) -> Option<NextTierStress> {
    let [l, w, h] = dims_cm;
    if weight_kg <= 0.0 || auto_match_disabled(cfg, provider_id) {
        return None;
    }
    let (current, current_freight) = if method_id == AUTO_METHOD_ID {
        let pick = best_method(cfg, provider_id, weight_kg, l, w, h, value_rub).ok()?;
        (pick.candidate, pick.freight)
    } else {
        let cand = candidates(cfg, provider_id)
            .into_iter()
            .find(|c| c.id == method_id)?;
        let freight = freight_value(&cand, weight_kg, l, w, h);
        (cand, freight)
    };
    let ([pw, pl, ps, ph], reason) = detect_boundary_probe(cfg, &current, weight_kg, l, w, h)?;
    let next = best_method(cfg, provider_id, pw, pl, ps, ph, value_rub).ok()?;
    if next.candidate.id == current.id || next.freight <= current_freight + 0.005 {
        return None;
    }
    Some(NextTierStress {
        current_tier: current.name,
        next_tier: next.candidate.name,
        current_freight,
        next_freight: next.freight,
        trigger_reason: reason,
    })
}

/// 基于运行时 `logistics.json` 计算物流档位压线涨档影响。
pub fn next_tier_shipping_stress(
    provider_id: &str,
    method_id: &str,
    weight_kg: f64,
    l: f64,
    w: f64,
    h: f64,
    value_rub: f64,
) -> Option<NextTierStress> {
    let cfg = crate::logistics::load_config();
    next_tier_shipping_stress_with_cfg(
        &cfg,
        provider_id,
        method_id,
        weight_kg,
        [l, w, h],
        value_rub,
    )
}

#[cfg(test)]
#[path = "tests_logistics_auto.rs"]
mod tests_logistics_auto;
