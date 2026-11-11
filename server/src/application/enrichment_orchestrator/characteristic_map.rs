//! Ozon 原始特性 → ProductEditor「属性参数」字段的映射规则与取值转换。
//!
//! 承载 `CHARACTERISTIC_RULES` 规则表、`map_characteristics`（子串匹配 + 按 kind 转换）
//! 及所有纯解析辅助函数。均为行为不变的搬移。

use serde_json::{json, Value};

use crate::collectors::{kg_capture, parse_grams};

use super::EnrichmentOrchestrator;

/// 判断 key_lower 是否包含 candidates 中任意一个子串（用于俄/英/中特性 key 别名匹配）。
/// Ozon 特性 key → ProductEditor 字段的映射规则。
///
/// `keys` 用**子串**匹配（见 `matches_key`），因此数组顺序即优先级：
/// 例如 `"уф"` 极短，必须排在更具体的 key 之后。
pub(crate) struct CharRule {
    /// 命中的目标字段名；`AgeRange` 例外，固定写 `child_min_age` / `child_max_age`。
    pub(crate) target: &'static str,
    pub(crate) keys: &'static [&'static str],
    kind: CharKind,
}

/// 命中规则后的取值转换方式。
#[derive(Clone, Copy)]
pub(crate) enum CharKind {
    /// 直接写入原始字符串。
    Text,
    /// 保质期：解析为天数，解析失败回落原始字符串。
    ShelfLifeDays,
    /// 重量：克解析 → 千克换算 → 回落原始字符串。
    WeightGrams,
    /// 整数优先，否则原始字符串。
    IntOrString,
    /// 布尔归一化为「是 / 否」。
    BoolRu,
    /// 年龄区间：解析成功写 min/max 两个字段，失败只写 min 原始字符串。
    AgeRange,
}

/// 按顺序匹配，第一条命中即生效。
pub(crate) const CHARACTERISTIC_RULES: &[CharRule] = &[
    CharRule {
        target: "warranty_period",
        keys: &["гарантия", "warranty", "保修期", "保修期限"],
        kind: CharKind::Text,
    },
    CharRule {
        target: "country_of_origin",
        keys: &[
            "страна-изготовитель",
            "страна производства",
            "country of origin",
            "制造国",
            "产地",
        ],
        kind: CharKind::Text,
    },
    CharRule {
        target: "target_audience",
        keys: &[
            "целевая аудитория",
            "для кого",
            "target audience",
            "适用人群",
            "目标受众",
        ],
        kind: CharKind::Text,
    },
    CharRule {
        target: "shelf_life_days",
        keys: &["срок годности", "shelf life", "保质期", "保质期限"],
        kind: CharKind::ShelfLifeDays,
    },
    CharRule {
        target: "configuration",
        keys: &["комплектация", "комплект", "configuration", "配置", "套装"],
        kind: CharKind::Text,
    },
    CharRule {
        target: "ozon_video",
        keys: &["видео", "video", "ozon video", "ozon 视频"],
        kind: CharKind::Text,
    },
    CharRule {
        target: "pdf_file_name",
        keys: &["pdf название", "pdf name", "pdf 名称"],
        kind: CharKind::Text,
    },
    CharRule {
        target: "pdf_file",
        keys: &["pdf url", "pdf file", "pdf 文件", "pdf ссылка"],
        kind: CharKind::Text,
    },
    CharRule {
        target: "tnved_code",
        keys: &["тн вэд", "tn ved", "tnved", "欧亚经济联盟", "商品命名代码"],
        kind: CharKind::Text,
    },
    CharRule {
        target: "product_weight_g",
        keys: &["вес", "вес брутто", "weight", "重量"],
        kind: CharKind::WeightGrams,
    },
    CharRule {
        target: "items_per_package",
        keys: &[
            "количество в упаковке",
            "количество штук",
            "items per package",
            "单包数量",
            "单包商品数量",
        ],
        kind: CharKind::IntOrString,
    },
    CharRule {
        target: "original_factory_quantity",
        keys: &[
            "количество в заводской упаковке",
            "original factory quantity",
            "原厂包装数量",
        ],
        kind: CharKind::IntOrString,
    },
    CharRule {
        target: "uei_quantity",
        keys: &["количество в еи", "uei quantity", "产品在 uei 中的数量"],
        kind: CharKind::IntOrString,
    },
    CharRule {
        target: "group_name",
        keys: &["группа", "group", "分组名称"],
        kind: CharKind::Text,
    },
    CharRule {
        target: "material",
        keys: &["материал", "material", "材料"],
        kind: CharKind::Text,
    },
    CharRule {
        target: "uv_feature",
        keys: &["уф", "ультрафиолет", "uv", "紫外线"],
        kind: CharKind::BoolRu,
    },
    CharRule {
        target: "child_min_age",
        keys: &["возраст", "age", "年龄", "儿童年龄"],
        kind: CharKind::AgeRange,
    },
    CharRule {
        target: "dangerous_goods_class",
        keys: &[
            "опасный груз",
            "класс опасности",
            "dangerous goods",
            "危险等级",
            "危险货物",
        ],
        kind: CharKind::Text,
    },
];

impl EnrichmentOrchestrator {
    /// 将 Ozon 原始特性 key（俄/英/中）映射为 ProductEditor「属性参数」字段。
    ///
    /// 规则表见模块级 `CHARACTERISTIC_RULES`；`matches_key` 是**子串**匹配，
    /// 故规则顺序有意义——按表顺序取第一条命中，与原先的 if-else 链等价。
    /// 未识别的 key 原样收进 `raw` 子对象，供前端展示或后续扩展。
    pub(crate) fn map_characteristics(raw: &Value) -> Value {
        let raw_map = raw.as_object().cloned().unwrap_or_default();
        let mut mapped = serde_json::Map::new();
        let mut raw_kept = serde_json::Map::new();

        for (k, v) in &raw_map {
            let key_lower = k.to_lowercase();
            let val_str = v.as_str().unwrap_or("").trim();
            match CHARACTERISTIC_RULES
                .iter()
                .find(|rule| matches_key(&key_lower, rule.keys))
            {
                Some(rule) => apply_characteristic_rule(rule, val_str, &mut mapped),
                None => {
                    raw_kept.insert(k.clone(), v.clone());
                }
            }
        }

        if !raw_kept.is_empty() {
            mapped.insert("raw".to_string(), Value::Object(raw_kept));
        }
        Value::Object(mapped)
    }
}

/// 按规则把一条原始特性写入目标字段。
fn apply_characteristic_rule(
    rule: &CharRule,
    val_str: &str,
    mapped: &mut serde_json::Map<String, Value>,
) {
    match rule.kind {
        CharKind::Text => {
            insert_str(mapped, rule.target, val_str);
        }
        CharKind::ShelfLifeDays => match parse_shelf_life_days(val_str) {
            Some(days) => {
                mapped.insert(rule.target.to_string(), Value::Number(days.into()));
            }
            None => insert_str(mapped, rule.target, val_str),
        },
        CharKind::WeightGrams => {
            if let Some(g) = parse_grams(val_str) {
                mapped.insert(rule.target.to_string(), json!(g));
            } else if let Some(kg) = kg_capture(val_str) {
                mapped.insert(rule.target.to_string(), json!(kg * 1000.0));
            } else {
                insert_str(mapped, rule.target, val_str);
            }
        }
        CharKind::IntOrString => {
            mapped.insert(rule.target.to_string(), parse_int_or_string(val_str));
        }
        CharKind::BoolRu => {
            insert_str(mapped, rule.target, normalize_bool_ru(val_str));
        }
        CharKind::AgeRange => match parse_age_range(val_str) {
            Some((min, max)) => {
                mapped.insert("child_min_age".to_string(), Value::Number(min.into()));
                mapped.insert("child_max_age".to_string(), Value::Number(max.into()));
            }
            None => insert_str(mapped, "child_min_age", val_str),
        },
    }
}

fn insert_str(mapped: &mut serde_json::Map<String, Value>, target: &str, val: &str) {
    mapped.insert(target.to_string(), Value::String(val.to_string()));
}

/// 把俄/英/中的布尔表述归一化为「是 / 否」，无法判定时保留原文。
fn normalize_bool_ru(val_str: &str) -> &str {
    let lower = val_str.to_lowercase();
    if lower.contains("да")
        || lower.contains("есть")
        || val_str.contains("是")
        || lower.contains("yes")
    {
        "是"
    } else if lower.contains("нет") || val_str.contains("否") || lower.contains("no") {
        "否"
    } else {
        val_str
    }
}

fn matches_key(key_lower: &str, candidates: &[&str]) -> bool {
    candidates.iter().any(|c| key_lower.contains(c))
}

/// 从保质期文案解析天数。支持「12 个月」「1 年」「365 天」等。
fn parse_shelf_life_days(s: &str) -> Option<i64> {
    let lower = s.to_lowercase();
    // 尝试直接提取数字 + 单位
    let nums: Vec<f64> = lower
        .split(|c: char| !c.is_ascii_digit() && c != '.' && c != ',')
        .filter(|p| !p.is_empty())
        .filter_map(|p| p.replace(',', ".").parse::<f64>().ok())
        .collect();
    let first = nums.first()?;
    if lower.contains("год") || lower.contains("year") || lower.contains("年") {
        Some((*first * 365.0) as i64)
    } else if lower.contains("мес")
        || lower.contains("month")
        || lower.contains("个月")
        || lower.contains("月")
    {
        Some((*first * 30.0) as i64)
    } else if lower.contains("недел") || lower.contains("week") || lower.contains("周") {
        Some((*first * 7.0) as i64)
    } else if lower.contains("ден") || lower.contains("day") || lower.contains("天") {
        Some(*first as i64)
    } else {
        // 无单位：默认按天
        Some(*first as i64)
    }
}

/// 从年龄文案解析最小/最大年龄。支持「0-3 года」「1-12 years」「0-6 个月」等。
fn parse_age_range(s: &str) -> Option<(i64, i64)> {
    let lower = s.to_lowercase();
    let nums: Vec<f64> = lower
        .split(|c: char| !c.is_ascii_digit() && c != '.' && c != ',')
        .filter(|p| !p.is_empty())
        .filter_map(|p| p.replace(',', ".").parse::<f64>().ok())
        .collect();
    if nums.is_empty() {
        return None;
    }
    let (min_m, max_m) = if nums.len() == 1 {
        (0.0, nums[0])
    } else {
        (nums[0], nums[1])
    };
    // 若单位是年，转换为月；否则默认月。
    let factor = if lower.contains("год") || lower.contains("year") || lower.contains("年") {
        12.0
    } else {
        1.0
    };
    Some(((min_m * factor) as i64, (max_m * factor) as i64))
}

/// 将字符串解析为整数；失败则保留原字符串作为 Value::String。
fn parse_int_or_string(s: &str) -> Value {
    if let Ok(n) = s.replace(',', "").replace(' ', "").parse::<i64>() {
        Value::Number(n.into())
    } else {
        Value::String(s.to_string())
    }
}
