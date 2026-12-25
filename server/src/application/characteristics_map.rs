//! Ozon 采集特性（Характеристики）→ 上架表单字段的映射。
//!
//! # 为什么需要这一层
//!
//! 采集侧把详情页特性存成 `collected_products.characteristics`，结构是：
//!
//! ```json
//! {"material":"棉花","raw":{"原产国":"中国","一个包装中的数量":"2","保证":"14 天", ...}}
//! ```
//!
//! 即：**中文属性名在 `raw` 之下，且带中文键**。而消费侧（`ListingDraftService::enrich_draft_from_product`、
//! 前端 `ProductEditor::buildInitialDraft`）取的是**扁平 key**（`chars.get("country_of_origin")`），
//! 两者对不上 —— 结果就是「数据库里有值，编辑页全空」，只有恰好同名的 `material` 能显示出来。
//!
//! 本模块负责把 `raw` 展开成消费侧认识的扁平字段，从根上消除这层错位。
//!
//! # 映射纪律
//!
//! - **只做语义确定的映射**。「性别」不等于 Ozon 的「目标受众」，宁可留空也不乱填 ——
//!   错值会被一路带到 `/v3/product/import`，比空值危害大得多。
//! - **不覆盖已有值**：调用方（草稿/表单）可能已有 AI 填充或用户手填的值，映射只补空缺。
//! - 未匹配的属性不会丢：全部进 `characteristics_all`，供前端只读展示。

use serde_json::{json, Map, Value};

/// 精确映射表：`raw` 中的中文属性名 → 目标表单字段名。
///
/// 键必须与采集侧 `extract_ozon_detail.js` 抓到的中文标题**逐字一致**；
/// 值处理由 [`coerce`] 决定（数字 / 原文 / 尺寸）。
const EXACT_MAP: &[(&str, &str)] = &[
    ("原产国", "country_of_origin"),
    ("品牌", "brand"),
    ("服装和鞋类品牌", "brand"), // 服装类目下品牌挂在这个属性上，作为 brand 的备选键
    ("货号", "seller_code"),
    ("保证", "warranty_period"),
    ("类型", "group_name"),
    ("材料", "material"),
    ("颜色", "color"),
    ("性别", "gender"),
    ("季卡", "season"),
    ("系列", "series"),
    ("风格", "style"),
    ("俄罗斯尺码", "size_ru"),
    ("制造商尺码", "size_manufacturer"),
    ("包装", "package_material"),
    // 属性参数面板常见中文键（Ozon 不同类目用词有差异，逐一列出确定语义的变体）。
    ("目标受众", "target_audience"),
    ("目的受众", "target_audience"),
    ("儿童年龄", "child_age_range"),
    ("最小年龄", "child_min_age"),
    ("最大年龄", "child_max_age"),
    ("危险等级", "dangerous_goods_class"),
    ("危险源等级", "dangerous_goods_class"),
    ("紫外线防护", "uv_feature"),
    ("防紫外线", "uv_feature"),
    ("使用紫外线", "uv_feature"),
    ("视频", "ozon_video"),
    ("商品视频", "ozon_video"),
    ("ТН ВЭД", "tnved_code"),
    ("ТН ВЭД коды ЕАЭС", "tnved_code"),
    ("欧亚经济联盟商品命名代码（ТН ВЭД）", "tnved_code"),
    // ★ 俄文键：extract_ozon_detail.js 已从 JSON-LD additionalProperty 采到俄文标准特性，
    //   但本表（草稿生成路径）此前只认中文键 → 俄文键全部映射不到，属性参数面板全空。
    //   与 CHARACTERISTIC_RULES 的俄文别名保持一致。
    ("страна-изготовитель", "country_of_origin"),
    ("страна производства", "country_of_origin"),
    ("бренд", "brand"),
    ("гарантия", "warranty_period"),
    ("тип", "group_name"),
    ("материал", "material"),
    ("цвет", "color"),
    ("артикул", "seller_code"),
    ("модель", "model_name"),
    ("название модели", "model_name"),
];

/// `characteristics` 顶层的英文键（采集侧单独提升的少数几个字段）。
const TOP_LEVEL_MAP: &[(&str, &str)] = &[("material", "material")];

/// 需要提取数字的属性（值形如 "2"、"30"、"1 对"）。
const NUMERIC_MAP: &[(&str, &str)] = &[
    ("一个包装中的数量", "items_per_package"),
    ("每包数量,pcs", "items_per_package"),
    ("每个包装的对数", "items_per_package"),
    ("原厂包装数量", "original_factory_quantity"),
    ("保质期", "shelf_life_days"),
    ("保质期（天）", "shelf_life_days"),
    ("充放电循环次数", "charge_cycles"),
    // Ozon 同类目对「单包数量」的多种用词（sku 6496316288 实测「一个商品中的件数」）。
    ("一个商品中的件数", "items_per_package"),
    ("一个包装中的商品数量", "items_per_package"),
    ("每包件数", "items_per_package"),
    ("包装中的件数", "items_per_package"),
    ("商品数量", "items_per_package"),
    // 俄文数字键（JSON-LD additionalProperty）
    ("количество в упаковке", "items_per_package"),
    ("количество штук", "items_per_package"),
    ("срок годности", "shelf_life_days"),
    (
        "количество в заводской упаковке",
        "original_factory_quantity",
    ),
    ("количество в еи", "uei_quantity"),
];

/// 尺寸类属性：值形如 "144 x 98.5 x 14.5" 或 "50"（单位毫米）。
const DIM_KEYS: &[(&str, &str)] = &[
    ("尺寸，毫米", "all"),
    ("长度，毫米", "length_mm"),
    ("宽度，毫米", "width_mm"),
    ("高度，毫米", "height_mm"),
];

/// 判断 Value 是否为空（Null / 空字符串 / 空数组 / 空对象）。
///
/// 单独实现而不用 `listing_draft_service::is_empty_value`：那个是模块私有函数，
/// 若为了复用把它改成 pub，会把两个不相关的模块绑在一起。这里的语义完全一致。
fn is_empty_value(v: &Value) -> bool {
    match v {
        Value::Null => true,
        Value::String(s) => s.trim().is_empty(),
        Value::Array(a) => a.is_empty(),
        Value::Object(o) => o.is_empty(),
        _ => false,
    }
}

/// 从字符串中提取第一个数字（支持千分位与逗号小数）。
fn first_number(s: &str) -> Option<f64> {
    let mut buf = String::new();
    let mut started = false;
    for ch in s.chars() {
        if ch.is_ascii_digit() || ch == '.' || ch == ',' {
            buf.push(if ch == ',' { '.' } else { ch });
            started = true;
        } else if started {
            break;
        }
    }
    if buf.is_empty() {
        return None;
    }
    buf.trim_matches('.').parse::<f64>().ok()
}

/// 解析 "144 x 98.5 x 14.5" 这类三边尺寸，返回 [长, 宽, 高]（毫米）。
fn parse_triple(s: &str) -> Option<[f64; 3]> {
    let parts: Vec<f64> = s
        .split(|c| c == 'x' || c == '×' || c == 'х' || c == '*' || c == '/')
        .filter_map(first_number)
        .collect();
    if parts.len() >= 3 {
        Some([parts[0], parts[1], parts[2]])
    } else {
        None
    }
}

/// 值类型归一：数字字段提取数字，其余保留原文（去空白）。
fn coerce(raw: &str) -> Option<Value> {
    let t = raw.trim();
    if t.is_empty() {
        return None;
    }
    Some(json!(t))
}

/// 把 `characteristics.raw`（中文键）展开为扁平字段。
///
/// 返回两个结构：
/// - `fields`：可直接合并进 product / draft 的字段（语义确定的部分）；
/// - `all`：`[{name, value}]` 全量特性，仅用于只读展示，不参与提交。
///
/// 只补空缺：已存在于 `existing` 且非空的键不会被覆盖。
pub fn expand(
    chars: &Value,
    existing: Option<&Map<String, Value>>,
) -> (Map<String, Value>, Vec<Value>) {
    let mut fields: Map<String, Value> = Map::new();
    let mut all: Vec<Value> = Vec::new();

    let raw = chars.get("raw").and_then(|v| v.as_object());

    // 顶层已有的标量字段（如 material）也要进全量表，避免展示时漏掉
    if let Some(obj) = chars.as_object() {
        for (k, v) in obj {
            if k == "raw" {
                continue;
            }
            if let Some(s) = v.as_str() {
                if !s.trim().is_empty() {
                    all.push(json!({ "name": k, "value": s, "source": "top" }));
                    // 顶层也有可映射字段（目前只有 material）
                    if let Some((_, target)) = TOP_LEVEL_MAP.iter().find(|(src, _)| src == k) {
                        if !has_field(&fields, existing, target) {
                            if let Some(val) = coerce(s) {
                                fields.insert((*target).to_string(), val);
                            }
                        }
                    }
                }
            }
        }
    }

    // 注意：这里必须是 fn 而不是闭包。闭包会长期持有 `fields` 的不可变借用，
    // 后续 `fields.insert(..)` 会触发 E0502（debug profile 曾侥幸放过，release 直接编不过）。
    fn has_field(
        fields: &Map<String, Value>,
        existing: Option<&Map<String, Value>>,
        k: &str,
    ) -> bool {
        fields.contains_key(k)
            || existing
                .and_then(|e| e.get(k))
                .map(|v| !is_empty_value(v))
                .unwrap_or(false)
    }

    if let Some(raw) = raw {
        for (k, v) in raw {
            let text = match v {
                Value::String(s) => s.clone(),
                Value::Number(n) => n.to_string(),
                _ => continue,
            };
            let text = text.trim().to_string();
            if text.is_empty() {
                continue;
            }
            all.push(json!({ "name": k, "value": text, "source": "raw" }));

            // 大小写/俄文首字母不敏感匹配：JSON-LD 的键是 "Гарантия"/"Страна-изготовитель"
            // （首字母大写），映射表用小写，必须归一化后比较，否则俄文键全部漏掉。
            let key_norm = k.to_lowercase();
            // 1) 精确映射（原文，大小写不敏感）
            if let Some((_, target)) = EXACT_MAP
                .iter()
                .find(|(src, _)| src.to_lowercase() == key_norm)
            {
                if !has_field(&fields, existing, target) {
                    if let Some(val) = coerce(&text) {
                        fields.insert((*target).to_string(), val);
                    }
                }
                continue;
            }

            // 2) 数字映射
            if let Some((_, target)) = NUMERIC_MAP
                .iter()
                .find(|(src, _)| src.to_lowercase() == key_norm)
            {
                if !has_field(&fields, existing, target) {
                    if let Some(n) = first_number(&text) {
                        fields.insert((*target).to_string(), json!(n));
                    }
                }
                continue;
            }

            // 3) 尺寸映射
            if let Some((_, kind)) = DIM_KEYS.iter().find(|(src, _)| src == k) {
                let dims = fields
                    .get("package_dimensions")
                    .and_then(|v| v.as_object())
                    .cloned()
                    .or_else(|| {
                        existing
                            .and_then(|e| e.get("package_dimensions"))
                            .and_then(|v| v.as_object())
                            .cloned()
                    })
                    .unwrap_or_default();
                let mut dims = dims;
                if *kind == "all" {
                    if let Some([l, w, h]) = parse_triple(&text) {
                        if !dims.contains_key("length_mm") {
                            dims.insert("length_mm".to_string(), json!(l));
                        }
                        if !dims.contains_key("width_mm") {
                            dims.insert("width_mm".to_string(), json!(w));
                        }
                        if !dims.contains_key("height_mm") {
                            dims.insert("height_mm".to_string(), json!(h));
                        }
                    }
                } else if !dims.contains_key(*kind) {
                    if let Some(n) = first_number(&text) {
                        dims.insert((*kind).to_string(), json!(n));
                    }
                }
                if !dims.is_empty() {
                    fields.insert("package_dimensions".to_string(), Value::Object(dims));
                }
            }
        }
    }

    (fields, all)
}

/// 把映射结果合并进商品对象（就地修改），供前端表单与草稿生成共用。
///
/// 合并策略：
/// - `characteristics_mapped`：扁平字段，键已对齐表单字段名；
/// - `characteristics_all`：全量只读列表；
/// - 同时把扁平字段**提升到 product 顶层**（仅在该键原本为空时），
///   这样前端 `product.country_of_origin`、后端 `product.get("country_of_origin")` 都能直接取到。
pub fn merge_into_product(product: &mut Value) {
    let chars = match product.get("characteristics").cloned() {
        Some(c) => c,
        None => return,
    };
    // characteristics 在库里是字符串化的 JSON，先还原
    let chars = match &chars {
        Value::String(s) => serde_json::from_str::<Value>(s).unwrap_or(Value::Null),
        other => other.clone(),
    };
    // ★ 两套深度采集写入的 characteristics 格式不同：
    //   - enrichment_orchestrator::map_characteristics 写对象 {warranty_period, raw:{...}}
    //   - pdp_field_service（手动深度采集）写数组 [{name:"类型",value:"前照灯"}, ...]
    //   数组格式此前被直接 return 跳过 → 深度采集采到的中文特性无法映射进草稿，
    //   编辑页「属性参数/保修期/材料…」面板全空。这里把数组归一成 {raw:{name:value}} 再走统一逻辑。
    let chars = if chars.is_array() {
        let mut raw = Map::new();
        for item in chars.as_array().unwrap_or(&vec![]) {
            let name = item
                .get("name")
                .or_else(|| item.get("key"))
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim();
            let value = item.get("value").or_else(|| item.get("val")).cloned();
            if name.is_empty() {
                continue;
            }
            let val = match value {
                Some(Value::String(s)) => Value::String(s),
                Some(v) => v,
                None => continue,
            };
            raw.insert(name.to_string(), val);
        }
        json!({ "raw": raw })
    } else {
        chars
    };
    if !chars.is_object() {
        return;
    }

    let obj = match product.as_object_mut() {
        Some(o) => o,
        None => return,
    };

    let snapshot: Map<String, Value> = obj.clone();
    let (fields, all) = expand(&chars, Some(&snapshot));

    for (k, v) in fields.iter() {
        let empty = obj.get(k).map(is_empty_value).unwrap_or(true);
        if empty {
            obj.insert(k.clone(), v.clone());
        }
    }

    obj.insert("characteristics_mapped".to_string(), Value::Object(fields));
    obj.insert("characteristics_all".to_string(), Value::Array(all));
}

#[cfg(test)]
#[path = "tests_characteristics_map.rs"]
mod tests_characteristics_map;
