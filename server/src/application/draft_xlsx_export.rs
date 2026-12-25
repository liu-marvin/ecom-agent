//! 草稿箱 → Ozon 批量上传 xlsx 导出（单条 / 批量）。
//!
//! 数据写入的是**用户提供的官方模板原文件**：`ozon_template_xlsx` 负责在 xlsx 包内
//! 就地替换「模板」表的数据行，其余 9 张表、样式、下拉校验、填写说明全部原样保留。
//! 本模块只负责「草稿字段 → 模板列值」的映射，不碰文件结构。
//!
//! ## 数据来源（2026-11-11 修正）
//! `listing_drafts` 的业务字段主要存放在 `extra_data` JSON 列里（brand / model_name /
//! category_name / package_dimensions / material / country_of_origin / rich_content ...），
//! 仓储层 `get_by_ids` 会把它平铺到草稿 `Value` 的顶层；而 `attributes` 在草稿阶段通常是
//! **空数组**（AI 属性要在上架时才归一化写入）。因此映射必须同时兼容「顶层平铺」与
//! 「嵌套 extra_data」，不能只读 `attributes`，否则品牌 / 型号名会整列空白。
//!
//! 另外 `dimensions` 的键名是 `weight_g` / `width_mm` / `height_mm` / `length_mm`，
//! 不是 `weight` / `width` / ...，写错会让 Ozon 报「尺寸和毛重：该字段不能为空」。
//!
//! 映射策略（与需求确认一致）：
//! - 价格按 `exchange::current_rate()`（RUB→CNY）折算成 CNY 写入「最高价格」列；
//! - 「类型*」是下拉字典列，必须填**类型名称文本**（`category_name`），不能填 `type_id` 数字，
//!   否则 Ozon 报「选择的属性值无效」；
//! - 字典类列（材料 / 保证 / 商品颜色 / HS 编码）只取 `attributes` 里已归一化的值，
//!   不把 `extra_data` 的俄语原文硬塞进去，避免新增一批「属性值无效」；
//! - G 列「SKU」按 `ozon_sku > origin_sku > sku > source_sku > model_name` 补齐。草稿阶段
//!   `ozon_sku` 通常是空的，真正有值的是 `extra_data.sku`（采集到的原商品 SKU）。注意该列
//!   在模板里是 `origin_sku`，填了会让 Ozon 复制该 SKU 的已有卡片；
//! - 「类型*」是**模板字典列**（本模板 `validation!T1:T22`，22 个中文家居值）。只有字典内
//!   的值才写，匹配不上就留空并由用户在下载面板显式选择；绝不把厨房电器硬填成「垃圾桶」
//!   —— 项目有过「类目错放 + 商品卡片张冠李戴 → Ozon 批量封锁」的事故；
//! - 付费项「加速评价收集」保持留空；JSON 富内容经 `pre_publish_guard::scrub` 净化 +
//!   Ozon CDN 白名单二次校验后才写；
//! - 老草稿（id 14/15 形态）`extra_data` 只有 5 个键，缺条码/净重/简介/标签，
//!   均按下面的规则回退补齐，不留整列空白。
use std::collections::HashMap;
use std::sync::OnceLock;

use regex::Regex;
use serde_json::{json, Value};

use crate::application::ozon_template_xlsx::{self, CellValue};
use crate::application::pre_publish_guard;
use crate::exchange;
use crate::persistence::error::PersistenceError;
use crate::persistence::repositories::listing_draft_repository::ListingDraftRepository;
use crate::persistence::repositories::listing_draft_repository::RusqliteListingDraftRepository as DraftRepo;

/// 「模板」表 37 个数据列（A..AK）对应的草稿字段；`None` 表示不由草稿填充。
/// 列头文字、样式、校验规则一律由模板文件自身提供，这里只维护「字段落在第几列」。
const COLUMN_FIELDS: &[Option<FieldKey>] = &[
    None,                            // 1  №（行号）
    Some(FieldKey::OfferId),         // 2  货号*
    Some(FieldKey::Name),            // 3  商品名称
    Some(FieldKey::Price),           // 4  最高价格，CNY*
    Some(FieldKey::OldPrice),        // 5  划线价，CNY
    None,                            // 6  加速评价收集（付费项，留空）
    Some(FieldKey::Sku),             // 7  SKU / origin_sku（补齐采集到的原商品 SKU）
    Some(FieldKey::Barcode),         // 8  条形码
    None,                            // 9  HS 编码（字典列，草稿无已归一化值）
    Some(FieldKey::Weight),          // 10 毛重，克*
    Some(FieldKey::Width),           // 11 包装宽度，毫米*
    Some(FieldKey::Height),          // 12 包装高度，毫米*
    Some(FieldKey::Length),          // 13 包装长度，毫米*
    Some(FieldKey::PrimaryImage),    // 14 主图链接*
    Some(FieldKey::ExtraImages),     // 15 附加图片链接
    None,                            // 16 照片货号
    Some(FieldKey::Brand),           // 17 品牌*
    Some(FieldKey::ModelName),       // 18 型号名称*
    Some(FieldKey::Color),           // 19 商品颜色
    Some(FieldKey::Type),            // 20 类型*（下拉字典列，填名称文本）
    Some(FieldKey::ProductWeight),   // 21 商品重量，克（净重）
    None,                            // 22 颜色样本
    None,                            // 23 统一计量单位中的商品数量
    Some(FieldKey::SubjectTags),     // 24 #主题标签
    Some(FieldKey::Description),     // 25 简介
    Some(FieldKey::RichContent),     // 26 JSON富内容
    Some(FieldKey::GroupName),       // 27 组合成类似的产品
    Some(FieldKey::ColorName),       // 28 颜色名称
    Some(FieldKey::Material),        // 29 材料（字典列）
    Some(FieldKey::Warranty),        // 30 保证（字典列）
    Some(FieldKey::Country),         // 31 原产国（字典列，仅取已归一化值）
    Some(FieldKey::PackageContents), // 32 配套
    None,                            // 33 原厂包装数量
    None,                            // 34 需要标记代码
    None,                            // 35 签名18+
    None,                            // 36 错误
    None,                            // 37 缺点
];

/// 「类型*」列的下拉合法值：逐字抄自当前模板 `validation` 表 `T1:T22`。
/// Ozon 按精确文本匹配，字典外的值一律报「选择的属性值无效」。
/// 换模板时同步更新这里（下拉选项与导出校验都以此为准）。
/// 注：模板 T9/T20 原文带尾空格，这里统一 trim 后存，写入与下拉都用干净值。
pub const TEMPLATE_TYPE_OPTIONS: &[&str] = &[
    "垃圾桶",
    "垃圾袋",
    "家用水舀",
    "户外垃圾桶",
    "晒衣绳",
    "水桶",
    "水桶配件",
    "水槽垫",
    "水槽漏勺",
    "水槽网",
    "洗衣夹",
    "洗衣板",
    "洗衣球",
    "洗衣篮",
    "洗衣粉容器",
    "洗衣袋",
    "盆",
    "碗碟架",
    "管道疏通弹簧",
    "餐具收纳架",
    "餐具收纳盒",
    "马桶疏通器",
];

/// 把用户输入（或草稿类目名）解析成字典内的合法值；不在字典里返回 `None`。
/// 运行时从模板 `validation` 表动态解析出的类型字典（进程内缓存一次）。
/// 解析失败（模板损坏/结构变化）时回退到内置 22 类目枚举，保证现有功能不回归。
/// 当前模板的「类型*」合法值（动态解析，trim 后存储）。
/// 每次调用按模板路径解析（xlsx 解析为毫秒级、调用频率低），天然支持切换模板即时生效。
pub fn type_options() -> Vec<String> {
    let bytes = ozon_template_xlsx::current_template_bytes();
    let parsed = ozon_template_xlsx::parse_type_options_from_xlsx(&bytes);
    if parsed.is_empty() {
        TEMPLATE_TYPE_OPTIONS
            .iter()
            .map(|s| s.to_string())
            .collect()
    } else {
        parsed
    }
}

/// 校验用户选择的「类型*」值是否在当前模板字典内（不在字典里返回 `None`）。
/// 字典来自模板 `validation` 表，不再写死；换模板后自动生效。
pub fn resolve_type_value(input: &str) -> Option<String> {
    let t = input.trim();
    if t.is_empty() {
        return None;
    }
    type_options().into_iter().find(|v| v.trim() == t)
}

/// 模板字段键。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum FieldKey {
    OfferId,
    Name,
    Price,
    OldPrice,
    Sku,
    Barcode,
    Weight,
    Width,
    Height,
    Length,
    PrimaryImage,
    ExtraImages,
    Brand,
    ModelName,
    Color,
    Type,
    ProductWeight,
    SubjectTags,
    Description,
    RichContent,
    GroupName,
    ColorName,
    Material,
    Warranty,
    Country,
    PackageContents,
}

/// 必须写成数值单元格的列：写成文本时 Excel/Ozon 不做数值校验，价格与尺寸会被判无效。
fn is_numeric_field(f: FieldKey) -> bool {
    matches!(
        f,
        FieldKey::Price
            | FieldKey::OldPrice
            | FieldKey::Weight
            | FieldKey::Width
            | FieldKey::Height
            | FieldKey::Length
            | FieldKey::ProductWeight
    )
}

/// 由列定义构建「字段键 → 列号(1-based)」映射。
fn build_column_map() -> HashMap<FieldKey, u32> {
    let mut map = HashMap::new();
    for (idx, key) in COLUMN_FIELDS.iter().enumerate() {
        if let Some(k) = key {
            map.insert(*k, idx as u32 + 1);
        }
    }
    map
}

/// 把可能是 JSON 字符串的值规整成对象；其余情况返回 `{}`。
/// DB 层一般已把 `{...}` 文本反序列化，这里兼容单测/外部调用直接传字符串。
fn as_obj(v: Option<&Value>) -> Value {
    match v {
        Some(Value::Object(_)) => v.cloned().unwrap_or(json!({})),
        Some(Value::String(s)) => serde_json::from_str(s).unwrap_or(json!({})),
        _ => json!({}),
    }
}

/// 数值兼容：JSON 数字，或数字字符串。
fn as_f64(v: &Value) -> Option<f64> {
    v.as_f64()
        .or_else(|| v.as_str().and_then(|s| s.trim().parse::<f64>().ok()))
}

/// 按 key 优先级、再按来源优先级取第一个非空字符串。
/// 来源顺序一般是 `[draft, extra]`：顶层是独立列 / 已平铺的 extra_data，extra 是嵌套兜底。
fn pick_str(sources: &[&Value], keys: &[&str]) -> String {
    for key in keys {
        for src in sources {
            let Some(v) = src.get(*key) else { continue };
            let s = match v {
                Value::String(s) => s.trim().to_string(),
                Value::Number(n) => n.to_string(),
                Value::Bool(b) => b.to_string(),
                _ => String::new(),
            };
            if !s.is_empty() {
                return s;
            }
        }
    }
    String::new()
}

/// 同 `pick_str`，但取正数数值。
fn pick_num(sources: &[&Value], keys: &[&str]) -> f64 {
    for key in keys {
        for src in sources {
            if let Some(n) = src.get(*key).and_then(as_f64) {
                if n > 0.0 {
                    return n;
                }
            }
        }
    }
    0.0
}

/// Ozon 的 `offer_id` 只允许大写字母与数字。老草稿形如 `offer-3-761`（小写 + 连字符），
/// 规整成 `OFFER3761`：去掉非 `[A-Z0-9]` 字符并转大写，仍可追溯原货号。
fn normalize_offer_id(raw: &str, draft_id: i64) -> String {
    let cleaned: String = raw
        .to_uppercase()
        .chars()
        .filter(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
        .collect();
    if cleaned.is_empty() {
        format!("APT{}", draft_id)
    } else {
        cleaned
    }
}

/// 缺条形码时按 `ozon::common::generate_barcode` 的同一规则补一个虚拟 EAN-13：
/// 以 2 开头（内部编码段）、草稿主键右对齐补零到 12 位、总长 13 位。
/// 用主键做种子保证同一草稿每次导出的条码一致，不会反复变。
fn fallback_barcode(draft_id: i64) -> String {
    if draft_id <= 0 {
        return String::new();
    }
    let padded = format!("{:0>12}", draft_id);
    format!("2{}", &padded[padded.len() - 12..])
}

/// 富内容里允许出现的 URL：必须是 Ozon 自有 CDN 的图片直链。
/// `ozon.ru/product/...` 这类商品页链接虽然在 Ozon 域内，但不是媒体，
/// 写进详情会被「质量监督 → 商品详情」判为站外链接，因此单独挡掉。
fn rich_image_url_allowed(url: &str) -> bool {
    let lower = url.to_lowercase();
    let is_cdn = lower.contains("ozonstatic.")
        || lower.contains("ozone.ru")
        || lower.contains("ozonusercontent.");
    let looks_like_media = lower.contains("/s3/")
        || lower.contains("multimedia")
        || [".jpg", ".jpeg", ".png", ".webp"]
            .iter()
            .any(|e| lower.contains(e));
    is_cdn && looks_like_media && pre_publish_guard::rich_media_allowed(url)
}

/// 匹配富内容字符串里的 http(s) URL（到引号/空白/右括号为止）。
fn url_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r#"https?://[^\s"'<>\\,}\]]+"#).unwrap())
}

/// 把净化后仍残留的非 CDN / 商品页链接逐个删掉，而不是整段丢弃富内容。
/// 例如 `https://www.ozon.ru/product/...` 虽在 Ozon 域内，但不是媒体直链，
/// 写进详情会触发「质量监督 → 商品详情」封锁。
fn strip_unsafe_urls(s: &str) -> String {
    url_regex()
        .replace_all(s, |caps: &regex::Captures| {
            let url = &caps[0];
            if rich_image_url_allowed(url) {
                url.to_string()
            } else {
                String::new()
            }
        })
        .to_string()
}

/// 替换后仍残留任何非白名单 URL，才整段丢弃富内容（宁缺毋滥）。
fn rich_has_only_safe_urls(s: &str) -> bool {
    !url_regex()
        .captures_iter(s)
        .any(|c| !rich_image_url_allowed(&c[0]))
}

/// 富内容取值：优先上架链路已归一化的 `attributes[11254]`；否则取
/// `extra_data.rich_content`，经 `pre_publish_guard::scrub` 剥离站外链接 / 非 CDN 图片块，
/// 再做一次 URL 白名单校验，最后序列化成模板要的 JSON 字符串。
fn safe_rich_content(
    extra: &Value,
    draft: &Value,
    by_id: &HashMap<i64, String>,
    by_name: &HashMap<String, String>,
) -> String {
    let from_attr = attr_first(by_id, by_name, &[11254], &["富内容", "rich"]);
    if !from_attr.is_empty() {
        return from_attr;
    }
    let raw = [
        extra.get("rich_content"),
        draft.get("rich_content"),
        extra.get("rich_description"),
    ]
    .into_iter()
    .flatten()
    .find(|v| !v.is_null() && !matches!(v, Value::String(s) if s.trim().is_empty()));
    let mut v = match raw {
        Some(v) => v.clone(),
        None => return String::new(),
    };
    pre_publish_guard::scrub(&mut v);
    let raw_text = match &v {
        Value::String(s) => s.clone(),
        Value::Null => return String::new(),
        _ => v.to_string(),
    };
    let s = strip_unsafe_urls(&raw_text);
    if s.trim().is_empty() || s == "{}" || s == "[]" || !rich_has_only_safe_urls(&s) {
        return String::new();
    }
    s
}

/// 把草稿映射为「字段键 → 字符串值」。纯函数，便于单测。
/// `type_override` 是用户在下载面板显式选择的「类型*」值，必须是模板字典内的合法值。
fn map_draft_to_fields(
    draft: &Value,
    rate: f64,
    type_override: Option<&str>,
) -> HashMap<FieldKey, String> {
    let mut m: HashMap<FieldKey, String> = HashMap::new();
    // 仓储层已把 extra_data 平铺到顶层；同时保留嵌套读取，兼容直接构造的草稿对象。
    let extra = as_obj(draft.get("extra_data"));
    let top = [draft, &extra];

    let draft_id = pick_num(&[draft], &["id"]) as i64;
    // 老草稿的 `offer-3-761` 含小写与连字符，不符合 Ozon 货号字符集。
    let offer_id = normalize_offer_id(&pick_str(&top, &["offer_id"]), draft_id);
    m.insert(FieldKey::OfferId, offer_id.clone());
    m.insert(FieldKey::Name, pick_str(&top, &["name"]));

    let currency = pick_str(&top, &["currency_code"]);
    let currency = if currency.is_empty() {
        "RUB"
    } else {
        currency.as_str()
    };
    m.insert(
        FieldKey::Price,
        fmt_money(to_cny(pick_num(&top, &["price"]), currency, rate)),
    );
    m.insert(
        FieldKey::OldPrice,
        fmt_money(to_cny(pick_num(&top, &["old_price"]), currency, rate)),
    );

    // G 列「SKU」= 模板 key `origin_sku`：填了 Ozon 会按该 SKU 复制已有商品卡片
    // （右侧字段可以不填）。草稿阶段 ozon_sku（上架后才由 Ozon 返回）基本为空，
    // 真正有值的是 extra_data.sku —— 采集到的原商品 SKU，与货号列同值。
    // 按「尽量填」把它补齐；若不想复制竞品卡片，上传前清空 G 列即可。
    // 一律写文本，避免纯数字 SKU 被 Excel 转成科学计数法。
    m.insert(
        FieldKey::Sku,
        pick_str(
            &top,
            &["ozon_sku", "origin_sku", "sku", "source_sku", "model_name"],
        ),
    );
    // 部分老草稿 barcode 为空；用主键补一个稳定的虚拟 EAN-13，避免整列空白。
    let barcode = pick_str(&top, &["barcode", "barcode_ean"]);
    m.insert(
        FieldKey::Barcode,
        if barcode.is_empty() {
            fallback_barcode(draft_id)
        } else {
            barcode
        },
    );

    // 尺寸：真实键名带单位后缀；依次回退到 package_dimensions / 裸键 / 独立重量字段。
    let dim_objs = [
        as_obj(draft.get("dimensions")),
        as_obj(extra.get("package_dimensions")),
        as_obj(draft.get("package_dimensions")),
        as_obj(extra.get("dimensions")),
    ];
    let dim_refs: Vec<&Value> = dim_objs.iter().collect();
    let weight = {
        let w = pick_num(&dim_refs, &["weight_g", "weight"]);
        if w > 0.0 {
            w
        } else {
            pick_num(&top, &["package_weight_g", "product_weight_g"])
        }
    };
    m.insert(FieldKey::Weight, fmt_num(weight));
    m.insert(
        FieldKey::Width,
        fmt_num(pick_num(&dim_refs, &["width_mm", "width"])),
    );
    m.insert(
        FieldKey::Height,
        fmt_num(pick_num(&dim_refs, &["height_mm", "height"])),
    );
    m.insert(
        FieldKey::Length,
        fmt_num(pick_num(&dim_refs, &["length_mm", "length"])),
    );
    // 净重缺失时回退毛重（老草稿只有 dimensions.weight_g）。
    let net_weight = pick_num(&top, &["product_weight_g", "net_weight_g"]);
    m.insert(
        FieldKey::ProductWeight,
        fmt_num(if net_weight > 0.0 { net_weight } else { weight }),
    );

    let primary = pick_str(&top, &["primary_image"]);
    let images: Vec<String> = [draft.get("images"), extra.get("images")]
        .into_iter()
        .flatten()
        .find_map(|v| match v {
            Value::Array(a) => Some(a.clone()),
            Value::String(s) => serde_json::from_str::<Vec<Value>>(s).ok(),
            _ => None,
        })
        .unwrap_or_default()
        .iter()
        .filter_map(|v| v.as_str().map(|s| s.to_string()))
        .collect();
    // 主图缺位时用第一张图顶上；附加图里去掉与主图重复的那张。
    let primary = if primary.is_empty() {
        images.first().cloned().unwrap_or_default()
    } else {
        primary
    };
    m.insert(FieldKey::PrimaryImage, primary.clone());
    m.insert(
        FieldKey::ExtraImages,
        images
            .iter()
            .filter(|u| !primary.is_empty() && **u != primary)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n"),
    );

    let (attr_by_id, attr_by_name) = parse_attributes(draft.get("attributes"));
    // 品牌是必填列。草稿里 attributes 常为空，真实值在 extra_data.brand；
    // 确实没有品牌时用 Ozon 官方的「无品牌」，避免整列空白被判「该字段不能为空」。
    let brand = {
        let b = pick_str(&top, &["brand"]);
        if !b.is_empty() {
            b
        } else {
            let b = attr_first(
                &attr_by_id,
                &attr_by_name,
                &[85],
                &["品牌", "brand", "бренд"],
            );
            if b.is_empty() {
                "无品牌".to_string()
            } else {
                b
            }
        }
    };
    m.insert(FieldKey::Brand, brand);

    // 型号名称：模板说明「填写要合并产品的任何相同值」，草稿里即 model_name；
    // 缺失时退回货号，保证必填列不空且同款商品能正确合并。
    let model = pick_str(&top, &["model_name"]);
    m.insert(
        FieldKey::ModelName,
        if model.is_empty() { offer_id } else { model },
    );

    // 「类型*」是下拉字典列，只接受模板 `validation!T1:T22` 里的 22 个中文值。
    // 用户在下载面板显式选定的值优先；否则只有草稿类目名恰好是字典值时才填。
    // 匹配不上宁可留空，绝不把厨房电器硬塞成「垃圾桶」（会触发类目错放封锁）。
    let type_name = type_override
        .and_then(resolve_type_value)
        .map(|v| v.to_string())
        .unwrap_or_else(|| {
            let from_attr = attr_match(&attr_by_name, &["类型", "тип товара"]);
            let candidate = if from_attr.is_empty() {
                pick_str(&top, &["type_name", "product_type", "category_name"])
            } else {
                from_attr
            };
            resolve_type_value(&candidate)
                .map(|v| v.to_string())
                .unwrap_or_default()
        });
    m.insert(FieldKey::Type, type_name);

    m.insert(
        FieldKey::Color,
        attr_match(&attr_by_name, &["商品颜色", "цвет", "color"]),
    );
    // 简介缺失时回退商品名，保证描述不整列空白（老草稿 description 为空）。
    let desc = pick_str(&top, &["description"]);
    m.insert(
        FieldKey::Description,
        if desc.is_empty() {
            pick_str(&top, &["name"])
        } else {
            desc
        },
    );
    // JSON 富内容：净化 + Ozon CDN 白名单校验后才写，杜绝站外链接导致的商品封锁。
    m.insert(
        FieldKey::RichContent,
        safe_rich_content(&extra, draft, &attr_by_id, &attr_by_name),
    );

    m.insert(FieldKey::GroupName, pick_str(&top, &["group_name"]));
    // 老草稿没有 subject_tags，用自身类目名生成一个合规 #标签，避免整列空白。
    let tags = subject_tags(&[draft, &extra]);
    m.insert(
        FieldKey::SubjectTags,
        if tags.is_empty() {
            fallback_subject_tag(&top)
        } else {
            tags
        },
    );
    m.insert(
        FieldKey::ColorName,
        attr_match(&attr_by_name, &["颜色名称", "цвет название"]),
    );
    m.insert(
        FieldKey::Material,
        attr_match(&attr_by_name, &["材料", "материал", "material"]),
    );
    m.insert(
        FieldKey::Warranty,
        attr_match(&attr_by_name, &["保证", "гарант", "warranty"]),
    );
    // 原产国：attributes 为空时读 extra_data.country_of_origin（俄文 Китай → 字典里的「中国」）。
    let country = {
        let from_attr =
            normalize_country(&attr_match(&attr_by_name, &["原产国", "страна", "country"]));
        if !from_attr.is_empty() {
            from_attr
        } else {
            normalize_country(&pick_str(&top, &["country_of_origin", "country"]))
        }
    };
    m.insert(FieldKey::Country, country);
    m.insert(
        FieldKey::PackageContents,
        pick_str(&top, &["configuration", "package_contents"]),
    );
    m
}

/// 模板要求：`#` 开头、空格分隔、最多 30 个、单个不超过 30 字符。
fn subject_tags(sources: &[&Value]) -> String {
    let arr = sources
        .iter()
        .find_map(|src| match src.get("subject_tags") {
            Some(Value::Array(a)) => Some(a.clone()),
            Some(Value::String(s)) => serde_json::from_str::<Vec<Value>>(s).ok(),
            _ => None,
        })
        .unwrap_or_default();
    arr.iter()
        .filter_map(|v| v.as_str())
        .map(|s| s.trim().trim_start_matches('#').to_string())
        .filter(|s| !s.is_empty() && s.chars().count() <= 30)
        .take(30)
        .map(|s| format!("#{}", s))
        .collect::<Vec<_>>()
        .join(" ")
}

/// 原产国字典是中文，常见俄/英写法归一到模板下拉里的值。
/// 词典外的俄文原文（如 Германия）一律留空，避免又一批「属性值无效」。
fn normalize_country(v: &str) -> String {
    let s = v.trim();
    match s.to_lowercase().as_str() {
        "" => String::new(),
        "китай" | "china" | "中国" | "китайская народная республика" => {
            "中国".to_string()
        }
        "россия" | "russia" | "俄罗斯" => "俄罗斯".to_string(),
        "беларусь" | "白俄罗斯" => "白俄罗斯".to_string(),
        "казахстан" | "哈萨克斯坦" => "哈萨克斯坦".to_string(),
        // 已是纯中文短国家名（模板字典本身就是中文）则原样保留。
        _ if s.chars().count() <= 8
            && s.chars().all(|c| ('\u{4E00}'..='\u{9FFF}').contains(&c)) =>
        {
            s.to_string()
        }
        _ => String::new(),
    }
}

/// 老草稿没有 subject_tags；用自身类目名生成一个符合模板规则的 #标签。
fn fallback_subject_tag(sources: &[&Value]) -> String {
    let cat = pick_str(sources, &["category_name", "product_type", "type_name"]);
    let t: String = cat
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '#')
        .take(30)
        .collect();
    if t.is_empty() {
        String::new()
    } else {
        format!("#{}", t)
    }
}

/// 把 `attributes` JSON 数组解析为「属性 id → 首值」与「属性名(小写) → 首值」两个索引。
fn parse_attributes(attrs: Option<&Value>) -> (HashMap<i64, String>, HashMap<String, String>) {
    let mut by_id: HashMap<i64, String> = HashMap::new();
    let mut by_name: HashMap<String, String> = HashMap::new();
    let arr = match attrs.and_then(|a| a.as_array()) {
        Some(a) => a,
        None => return (by_id, by_name),
    };
    for a in arr {
        let first_val = a
            .get("values")
            .and_then(|v| v.as_array())
            .and_then(|vs| vs.first())
            .and_then(|v| {
                v.get("value")
                    .and_then(|x| x.as_str())
                    .or_else(|| v.as_str())
            })
            .unwrap_or("")
            .to_string();
        if first_val.is_empty() {
            continue;
        }
        if let Some(id) = a.get("id").and_then(as_f64) {
            by_id.entry(id as i64).or_insert_with(|| first_val.clone());
        }
        for key in ["name", "_name", "attribute_name"] {
            if let Some(n) = a.get(key).and_then(|v| v.as_str()) {
                let n = n.trim().to_lowercase();
                if !n.is_empty() {
                    by_name.entry(n).or_insert_with(|| first_val.clone());
                }
            }
        }
    }
    (by_id, by_name)
}

/// 优先按属性 id 命中，否则按属性名模糊匹配。
fn attr_first(
    by_id: &HashMap<i64, String>,
    by_name: &HashMap<String, String>,
    ids: &[i64],
    name_subs: &[&str],
) -> String {
    for id in ids {
        if let Some(v) = by_id.get(id) {
            return v.clone();
        }
    }
    attr_match(by_name, name_subs)
}

/// 按属性名（小写）子串模糊匹配取值。
fn attr_match(by_name: &HashMap<String, String>, subs: &[&str]) -> String {
    for sub in subs {
        let s = sub.to_lowercase();
        for (k, v) in by_name {
            if k.contains(&s) {
                return v.clone();
            }
        }
    }
    String::new()
}

/// 价格折算 CNY：RUB×汇率；同币种/汇率未就绪/非支持币种对 → 原样。
fn to_cny(price: f64, from: &str, rate: f64) -> f64 {
    if price <= 0.0 || rate <= 0.0 {
        return price;
    }
    let f = from.to_uppercase();
    if f == "CNY" {
        return price;
    }
    if f == "RUB" {
        return price * rate;
    }
    price
}

/// 金额格式化：0 或负数 → 空串；否则两位小数（去尾部 0）。
fn fmt_money(v: f64) -> String {
    if v <= 0.0 {
        return String::new();
    }
    trim_num(v)
}

/// 数值格式化：0 → 空串；否则两位小数去尾零。
fn fmt_num(v: f64) -> String {
    if v <= 0.0 {
        return String::new();
    }
    trim_num(v)
}

fn trim_num(v: f64) -> String {
    let s = format!("{:.2}", v);
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

/// 导出入口：按 ids 取草稿，注入模板后返回 xlsx 字节流。
/// `type_override` 为下载面板显式选定的「类型*」值；非法值由 handler 提前拦下。
pub async fn export_drafts_xlsx(
    ids: &[i64],
    type_override: Option<&str>,
) -> Result<Vec<u8>, String> {
    if ids.is_empty() {
        return Err("未指定要导出的草稿 id".to_string());
    }
    let drafts = DraftRepo::get_by_ids(ids)
        .await
        .map_err(|e: PersistenceError| format!("读取草稿失败: {}", e))?;
    if drafts.is_empty() {
        return Err("未找到对应的草稿（id 可能无效或已被删除）".to_string());
    }
    let rate = exchange::current_rate();
    build_xlsx_bytes(&drafts, rate, type_override)
}

/// 纯函数：把若干草稿（已取自 DB 的 `Value`）按模板列位写入模板文件。
/// 抽出来便于单元测试（不依赖 DB）。
fn build_xlsx_bytes(
    drafts: &[Value],
    rate: f64,
    type_override: Option<&str>,
) -> Result<Vec<u8>, String> {
    let column_map = build_column_map();
    let mut rows = Vec::with_capacity(drafts.len());
    for (i, draft) in drafts.iter().enumerate() {
        let fields = map_draft_to_fields(draft, rate, type_override);
        let mut cells = vec![CellValue::Empty; COLUMN_FIELDS.len()];
        // 列 1：№ 行号（数值）。
        cells[0] = CellValue::Number((i + 1).to_string());
        for (field, &col) in &column_map {
            let idx = (col - 1) as usize;
            let value = fields.get(field).cloned().unwrap_or_default();
            cells[idx] = if value.is_empty() {
                CellValue::Empty
            } else if is_numeric_field(*field) {
                CellValue::Number(value)
            } else {
                CellValue::Text(value)
            };
        }
        rows.push(cells);
    }
    let template = ozon_template_xlsx::current_template_bytes();
    ozon_template_xlsx::inject_into_template(&template, &rows)
}

#[cfg(test)]
#[path = "tests_draft_xlsx_export.rs"]
mod tests_draft_xlsx_export;
