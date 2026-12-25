//! 编辑页数据 → Ozon 类目属性（纯函数）。
//!
//! 事故（2026-11-07）：草稿 `extra_data` 里明明有原产国、HS 编码、Rich 内容、
//! 包装数量等数据，但 `/v3/product/import` 只认识 `attributes` 数组里的属性 ID，
//! 顶层 `description` / `rich_content` / `keywords` / `country_of_origin` /
//! `variants` 等字段 Ozon **一律忽略**（官方文档 item 字段表里根本没有它们）。
//! 结果：后台「隐藏特征」全空、产品描述 0/25、内容评级 0 分。
//!
//! 这里把中文键映射成 Ozon 真属性 ID。ID 取自有实据的
//! `POST /v1/description-category/attribute`（cat 17028981 / type 970988171）实测结果，
//! 且提交前会用类目 schema 的 ID 集合过滤：类目没有的属性绝不硬塞。
//!
//! 字典类属性只提交已实测过字典值的项（颜色 10096、原产国 4389）；
//! `ТН ВЭД коды ЕАЭС`(22232)、`Гарантия`(10400) 这类字典属性需要按类目查字典值，
//! 未做映射——乱填一个不在字典里的值会触发 `error_attribute_values_out_of_range`。

use serde_json::{json, Map, Value};

/// Аннотация（商品描述，营销文本）。Ozon 的「产品描述」评分看的就是它。
pub(crate) const ATTR_ANNOTATION: i64 = 4191;
/// Rich-контент JSON（值必须是序列化后的 JSON 字符串）。
pub(crate) const ATTR_RICH_JSON: i64 = 11254;
/// Цвет товара，is_aspect=true —— 多 SKU 合并所依赖的变体属性。
pub(crate) const ATTR_COLOR: i64 = 10096;
/// Название модели (для объединения в одну карточку)，相同值才会合并成一张卡片。
pub(crate) const ATTR_MODEL_GROUP: i64 = 9048;
/// Страна-изготовитель。
pub(crate) const ATTR_COUNTRY: i64 = 4389;

/// 其余非字典类通用属性（实测同类目真实存在）。
const ATTR_PART_NUMBER: i64 = 4381;
const ATTR_PACKAGE_WEIGHT: i64 = 4497;
const ATTR_UEI_QUANTITY: i64 = 23249;
const ATTR_SHELF_LIFE: i64 = 8205;
const ATTR_SELLER_CODE: i64 = 9024;
const ATTR_FACTORY_PACKS: i64 = 11650;
const ATTR_MARKING: i64 = 23536;
const ATTR_HASHTAGS: i64 = 23171;

/// Ozon 颜色字典（dictionary_id=1494）实测值，2026-11-07 取自
/// `POST /v1/description-category/attribute/values`。该字典是跨类目全局的。
const COLOR_DICT: &[(&str, i64)] = &[
    ("белый", 61571),
    ("прозрачный", 61572),
    ("бежевый", 61573),
    ("черный", 61574),
    ("коричневый", 61575),
    ("серый", 61576),
    ("серый металлик", 61577),
    ("желтый", 61578),
    ("красный", 61579),
    ("розовый", 61580),
    ("синий", 61581),
    ("золотой", 61582),
    ("зеленый", 61583),
    ("голубой", 61584),
    ("оранжевый", 61585),
    ("фиолетовый", 61586),
    ("бронза", 61587),
    ("сиреневый", 61588),
    ("светло-зеленый", 61589),
    ("бордовый", 61590),
    ("светло-коричневый", 61591),
    ("темно-синий", 61592),
    ("светло-бежевый", 61593),
    ("светло-серый", 61594),
    ("бирюзовый", 61595),
    ("светло-розовый", 61596),
    ("слоновая кость", 61597),
    ("темно-коричневый", 61598),
    ("фуксия", 61599),
    ("темно-серый", 61600),
    ("коралловый", 61601),
    ("темно-зеленый", 61602),
    ("коричнево-красный", 61603),
    ("темно-бежевый", 61604),
    ("оливковый", 61605),
    ("шоколадный", 61606),
    ("черно-серый", 61607),
    ("медь", 61609),
    ("серебристый", 61610),
    ("темно-розовый", 61611),
    ("лазурный", 258411643),
    ("кремовый", 258411648),
    ("хаки", 258411654),
    ("салатовый", 258411659),
    ("горчичный", 258411664),
    ("разноцветный", 369939085),
    ("пурпурный", 970628491),
    ("черный матовый", 970671251),
    ("малиновый", 970671252),
    ("светло-желтый", 970673967),
    ("зеркальный", 970693003),
    ("хром", 970726613),
    ("темно-бордовый", 970832145),
    ("светло-синий", 971001201),
    ("перламутровый", 971039568),
    ("лиловый", 971039569),
];

/// 从颜色名 / SKU 名（如「Цвет: фиолетовый」）解析 Ozon 颜色字典 ID。
pub(crate) fn variant_color_id(raw: &str) -> Option<i64> {
    let mut s = raw.trim().to_lowercase();
    if let Some(pos) = s.find("цвет:") {
        s = s[pos + "цвет:".len()..].trim().to_string();
    }
    s = s
        .trim_matches(|c: char| c == '"' || c == '\'' || c == '.' || c == ',')
        .trim()
        .to_string();
    if s.is_empty() {
        return None;
    }
    COLOR_DICT
        .iter()
        .find(|(name, _)| *name == s.as_str())
        .map(|(_, id)| *id)
}

/// `extra_data` 在库里可能是 JSON 字符串，统一收敛成对象。
fn extra_object(draft: &Value) -> Map<String, Value> {
    match draft.get("extra_data") {
        Some(Value::Object(o)) => o.clone(),
        Some(Value::String(s)) => serde_json::from_str::<Map<String, Value>>(s).unwrap_or_default(),
        _ => Map::new(),
    }
}

/// 取非空文本（数字也接受，转成字符串）。
fn text(v: Option<&Value>) -> Option<String> {
    match v {
        Some(Value::String(s)) => {
            let t = s.trim().to_string();
            (!t.is_empty()).then_some(t)
        }
        Some(Value::Number(n)) => Some(n.to_string()),
        Some(Value::Bool(b)) => Some(b.to_string()),
        _ => None,
    }
}

/// 把草稿里已有的内容字段映射成 Ozon 属性。
///
/// `allowed` 为类目 schema 的属性 ID 集合：`Some` 时只提交该类目确实存在的属性；
/// `None`（schema 拉取失败）时降级为静态白名单——绝不返回 schema 之外的 ID。
pub(crate) fn content_attributes(draft: &Value, allowed: Option<&[i64]>) -> Vec<Value> {
    let extra = extra_object(draft);
    let mut out: Vec<Value> = Vec::new();

    let mut push = |id: i64, value: Value| {
        if allowed.map_or(true, |ids| ids.contains(&id)) {
            out.push(json!({ "complex_id": 0, "id": id, "values": [value] }));
        }
    };

    // 1) 描述：Ozon 只认 4191，顶层 description 字段被静默忽略。
    if let Some(s) = text(draft.get("description")) {
        push(ATTR_ANNOTATION, json!({ "value": s }));
    }
    // 2) Rich 内容：值必须是 JSON 字符串。
    if let Some(rc) = extra.get("rich_content") {
        let serialized = match rc {
            Value::String(s) if !s.trim().is_empty() => Some(s.trim().to_string()),
            Value::String(_) => None,
            Value::Null => None,
            other => serde_json::to_string(other).ok(),
        };
        if let Some(s) = serialized {
            push(ATTR_RICH_JSON, json!({ "value": s }));
        }
    }
    // 3) 原产国：中文「中国」→ Ozon 字典值「Китай」(90296)。
    if let Some(c) = text(extra.get("country_of_origin")) {
        let is_china = ["中国", "китай", "china", "cn", "chn"].contains(&c.to_lowercase().as_str());
        if is_china {
            push(
                ATTR_COUNTRY,
                json!({ "dictionary_value_id": 90296, "value": "Китай" }),
            );
        } else {
            push(ATTR_COUNTRY, json!({ "value": c }));
        }
    }
    // 4) 非字典类通用特征：只在有值时提交。
    for (id, keys) in [
        (ATTR_PART_NUMBER, vec!["model_name", "sku"]),
        (
            ATTR_PACKAGE_WEIGHT,
            vec!["package_weight_g", "product_weight_g"],
        ),
        (ATTR_UEI_QUANTITY, vec!["uei_quantity"]),
        (ATTR_SHELF_LIFE, vec!["shelf_life_days"]),
        (ATTR_SELLER_CODE, vec!["seller_code"]),
        (
            ATTR_FACTORY_PACKS,
            vec!["items_per_package", "original_factory_quantity"],
        ),
        (ATTR_MARKING, vec!["uv_feature"]),
    ] {
        for key in keys {
            if let Some(v) = text(extra.get(key)) {
                push(id, json!({ "value": v }));
                break;
            }
        }
    }
    // 5) Хештеги：必须以 # 开头，**空格分隔**，且只允许字母/数字/下划线。
    //    实测 Ozon 报 `BR_hashtags_symbols_validation`：逗号、空格、连字符都会被拒。
    if let Some(tags) = extra.get("subject_tags").and_then(|v| v.as_array()) {
        let joined = tags
            .iter()
            .filter_map(|t| t.as_str())
            .map(|t| t.trim().trim_start_matches('#'))
            .filter(|t| !t.is_empty() && t.chars().all(|c| c.is_alphanumeric() || c == '_'))
            .take(5) // AI 常生成 20+ 个，Ozon 有长度限制
            .map(|t| format!("#{}", t))
            .collect::<Vec<_>>()
            .join(" ");
        if !joined.is_empty() {
            push(ATTR_HASHTAGS, json!({ "value": joined }));
        }
    }
    out
}
