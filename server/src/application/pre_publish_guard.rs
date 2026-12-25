//! Ozon 发布前统一合规护栏（纯函数 / 零网络 / 零 LLM）。
//!
//! # 为什么需要这一层
//!
//! 2026-11-08 事故：一批商品被 Ozon「质量监督 → 商品详情」批量封锁，弹窗给出四类原因：
//!
//! 1. **类目错放**：DIY FM 收音机焊接套件被放进「儿童用品 > 无线电遥控玩具 > 遥控模型配件」；
//! 2. **商品卡片张冠李戴**：FM 套件的描述/特征里混入无人机、汽车应急启动电源、DJI 桨叶的
//!    文案与型号（来源是采集竞品 PDP 的富块 `native_rich` 原样直传 + 草稿复用）；
//! 3. **站外链接 / 热链图片**：详情里出现 `https://fast-fix.ru/...docs/?doc_id=...` 这类
//!    幻觉文档链接与非 Ozon CDN 图片，被判「无法下载 / 可能含病毒」。
//!    ★ 注意：`https://ir-20.ozonstatic.cn/s3/...`（以及任意 `ir-*.ozonstatic.cn`）
//!      是 **Ozon 自有中国区多媒体 CDN**，商品详情里大量使用，**合法且必须放行**；
//!      `.cn` 不是第三方图床。真正要拦的是 fast-fix.ru 之类站外文档链接、
//!      短链、以及非 Ozon 域名的热链图。
//! 4. **内容评分全 0**：描述为空或含中文、顶层 description/rich_content 被 Ozon 忽略。
//!
//! 原有 `publish_validator.rs` 只做「字段齐备性 / 属性 ID 合法性」，上述四类一项都不查。
//!
//! # 设计：净化（sanitize）+ 门禁（gate）双层
//!
//! - **净化层**：能自动修好的一律自动修 —— 剥离正文中所有 `http(s)://` / `www.` 文本链接、
//!   清空富内容里的站外 `imgLink`、移除非 Ozon CDN 的富内容图片块、剔除明显是文档/短链
//!   的主图。挂在 `build_ozon_items`（唯一 import 收敛点）与 `ListingDraftService::update`
//!   （写库源头），保证**即使绕过校验也不会把脏内容发给 Ozon**。
//! - **门禁层**：自动修不好的（类目错放、描述张冠李戴、描述为空/含中文、无可用主图）
//!   硬阻断并给出可操作提示，交人工确认。挂在 `validate`、批量 `collect_items`、
//!   ⑥ 段 `publish_readiness`。
//!
//! 全部为纯函数，可离线单测，见 `tests_pre_publish_guard.rs`。

use std::sync::OnceLock;

use regex::Regex;
use serde_json::{json, Value};

// ────────────────────────────── 违规码 ──────────────────────────────

/// 类目与商品实际品类不符（自动修不了，必须人工改类目）。
pub const CODE_CATEGORY_MISMATCH: &str = "CATEGORY_MISMATCH";
/// 描述/富内容里混入其它商品的品类文案（张冠李戴）。
pub const CODE_CROSS_CATEGORY_TEXT: &str = "CROSS_CATEGORY_TEXT";
/// 商品描述为空 —— Ozon 产品描述评分必为 0/25。
pub const CODE_DESCRIPTION_EMPTY: &str = "DESCRIPTION_EMPTY";
/// 商品描述含中日韩文字（跨境俄文卡片不允许）。
pub const CODE_DESCRIPTION_CJK: &str = "DESCRIPTION_CJK";
/// 描述过短（非阻断，仅提示）。
pub const CODE_DESCRIPTION_SHORT: &str = "DESCRIPTION_SHORT";
/// 没有任何可提交的主图。
pub const CODE_MEDIA_EMPTY: &str = "MEDIA_EMPTY";
/// 正文中存在站外链接（净化层会自动剥离，仅提示）。
pub const CODE_EXTERNAL_URL: &str = "EXTERNAL_URL";
/// 富内容里存在非 Ozon CDN 图片（净化层会自动移除，仅提示）。
pub const CODE_SUSPICIOUS_MEDIA: &str = "SUSPICIOUS_MEDIA";

// ────────────────────────────── 域名 / URL 规则 ──────────────────────────────

/// Ozon 自有媒体域名后缀。富内容 JSON 里的图片**只允许**这些域名：
/// Ozon 富内容不接受站外热链，外链图会触发「无法下载图片 / 可能含病毒」封锁。
///
/// `ir-20.ozonstatic.cn` 是 Ozon 中国区 CDN（真实样例），必须放行。
const OZON_MEDIA_SUFFIXES: &[&str] = &[
    "ozone.ru",
    "ozon.ru",
    "ozonstatic.com",
    "ozonstatic.cn",
    "ozonstatic.ru",
    "ozonusercontent.com",
    "ozonusercontent.ru",
    "ozon.com",
    "ozon.kz",
    "ozon.by",
];

/// 明确不可信的域名片段：短链、文档站、免费网盘。主图与富内容都拦。
const BAD_HOST_PARTS: &[&str] = &[
    "fast-fix",
    "bit.ly",
    "tinyurl",
    "t.cn",
    "goo.gl",
    "cutt.ly",
    "shorturl",
    "tiny.cc",
    "rebrand.ly",
    "docs.google",
    "drive.google",
    "dropbox",
    "yadi.sk",
    "disk.yandex",
];

/// 文档 / 下载类 URL 特征：这类链接被 Ozon 判为「文件可能含病毒」。
const DOC_MARKERS: &[&str] = &[
    "doc_id=",
    "file_id=",
    "/docs/",
    "?download=",
    "&download=",
    ".pdf",
    ".doc",
    ".docx",
    ".xls",
    ".zip",
    ".rar",
    ".7z",
    ".exe",
    ".apk",
    ".dmg",
    ".js",
];

/// 富内容里的媒体 URL 字段（严格 Ozon CDN 白名单）。
const RICH_MEDIA_KEYS: &[&str] = &[
    "src",
    "srcMobile",
    "src_mobile",
    "imgLink",
    "image",
    "poster",
    "videoSrc",
    "cover",
];

/// 商品主图字段（宽松：允许 1688/Ozon 等可下载图片直链，只拦明显坏链）。
const MAIN_MEDIA_KEYS: &[&str] = &["images", "primary_image", "color_image", "images_360"];

/// 富内容里承载图片块的数组字段名，用于块级清理。
const BLOCK_ARRAY_KEYS: &[&str] = &["blocks", "content", "items"];

fn url_text_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r#"(?i)(?:https?://|www\.)[^\s<>"'`)\]\}，。；、]+"#)
            .expect("pre_publish_guard: url regex")
    })
}

fn bad_domain_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r#"(?i)(?:fast-fix\.[a-z]{2,}|bit\.ly|tinyurl|doc_id=)"#)
            .expect("pre_publish_guard: bad domain regex")
    })
}

/// 从 URL 里取出小写 host（不依赖 url crate，容忍畸形输入）。
fn host_of(url: &str) -> Option<String> {
    let lower = url.trim().to_lowercase();
    let after_scheme = if let Some(pos) = lower.find("://") {
        &lower[pos + 3..]
    } else if lower.starts_with("//") {
        &lower[2..]
    } else {
        return None;
    };
    let authority = after_scheme
        .split(['/', '?', '#'])
        .next()
        .unwrap_or("")
        .trim();
    let host = authority
        .rsplit('@')
        .next()
        .unwrap_or("")
        .split(':')
        .next()
        .unwrap_or("")
        .trim();
    (!host.is_empty()).then(|| host.to_string())
}

/// 是否 Ozon 自有媒体域名（含任意子域）。
pub fn is_ozon_media_host(url: &str) -> bool {
    let Some(host) = host_of(url) else {
        return false;
    };
    OZON_MEDIA_SUFFIXES
        .iter()
        .any(|suffix| host == *suffix || host.ends_with(&format!(".{suffix}")))
}

fn is_bad_url(url: &str) -> bool {
    let lower = url.to_lowercase();
    if let Some(host) = host_of(&lower) {
        if BAD_HOST_PARTS.iter().any(|p| host.contains(p)) {
            return true;
        }
    }
    DOC_MARKERS.iter().any(|m| lower.contains(m)) || bad_domain_regex().is_match(&lower)
}

/// 富内容媒体 URL 是否可提交：必须是 Ozon CDN 的 http(s) 直链。
pub fn rich_media_allowed(url: &str) -> bool {
    let t = url.trim();
    if t.is_empty() {
        // 空值合法（例如 imgLink 允许为空字符串）。
        return true;
    }
    if !(t.starts_with("http://") || t.starts_with("https://")) {
        return false;
    }
    !is_bad_url(t) && is_ozon_media_host(t)
}

/// 商品主图 URL 是否可提交。
///
/// 与富内容不同：`/v3/product/import` 的 `images` 字段本就接受站外**图片直链**
/// （Ozon 会抓取并托管），因此这里只拦「明确不是图片」的链接，放行 1688 / alicdn /
/// Ozon CDN 等常规图床，避免把所有商品图误删。
pub fn main_image_allowed(url: &str) -> bool {
    let t = url.trim();
    if t.is_empty() {
        return false;
    }
    if !(t.starts_with("http://") || t.starts_with("https://")) {
        return false;
    }
    !is_bad_url(t)
}

/// 去掉正文里的 URL 文本（含裸 `www.`），返回清理后的文本与被移除数量。
pub fn strip_urls_from_text(text: &str) -> (String, usize) {
    let re = url_text_regex();
    let count = re.find_iter(text).count();
    if count == 0 {
        return (text.to_string(), 0);
    }
    let cleaned = re.replace_all(text, "").to_string();
    // 链接剥离后可能产生连续空格，压成单空格并 trim，避免留下难看的空行。
    let mut out = String::with_capacity(cleaned.len());
    let mut last_space = false;
    for ch in cleaned.chars() {
        if ch.is_whitespace() {
            if !last_space {
                out.push(' ');
            }
            last_space = true;
        } else {
            out.push(ch);
            last_space = false;
        }
    }
    (out.trim().to_string(), count)
}

/// 字符串是否「看起来是富内容 JSON」。
///
/// 富内容常被存成字符串，且可能带 BOM / markdown 代码围栏 / 前后说明文字。
/// 只看开头 `{`/`[` 会在这些情况下把整份富内容当普通文本处理，进而把里面
/// 合法的 Ozon CDN 图片 URL 也当外链剥掉（批量毁图）。
fn looks_like_embedded_rich_json(text: &str) -> bool {
    let t = text.trim_start_matches('\u{FEFF}').trim_start();
    if t.starts_with('{') || t.starts_with('[') {
        return true;
    }
    t.contains("widgetName") || t.contains("raShowcase") || t.contains("raTextBlock")
}

/// 尽力解析字符串化的富内容 JSON；失败返回 None，由调用方回退到文本净化。
fn parse_embedded_rich_json(text: &str) -> Option<Value> {
    let t = text.trim().trim_start_matches('\u{FEFF}').trim();
    if t.len() < 3 {
        return None;
    }
    if let Ok(v) = serde_json::from_str::<Value>(t) {
        return Some(v);
    }
    // 带前缀/后缀时，从第一个 `{` 或 `[` 抢救；仅对「确实是富内容」的串启用，
    // 避免普通描述里的花括号被误判成 JSON。
    if !looks_like_embedded_rich_json(t) {
        return None;
    }
    let start = t.find(|c| c == '{' || c == '[')?;
    serde_json::from_str::<Value>(&t[start..]).ok()
}

// ────────────────────────────── 净化层 ──────────────────────────────

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct SanitizeReport {
    /// 正文中被剥离的 URL 文本数量。
    pub removed_url_text: usize,
    /// 被清空/移除的非白名单富内容媒体字段数量。
    pub removed_rich_media: usize,
    /// 被移除的富内容图片块数量。
    pub removed_rich_blocks: usize,
    /// 被剔除的问题主图数量。
    pub removed_main_images: usize,
}

impl SanitizeReport {
    pub fn changed(&self) -> bool {
        self.removed_url_text > 0
            || self.removed_rich_media > 0
            || self.removed_rich_blocks > 0
            || self.removed_main_images > 0
    }

    fn total(&self) -> usize {
        self.removed_url_text
            + self.removed_rich_media
            + self.removed_rich_blocks
            + self.removed_main_images
    }

    pub fn to_value(&self) -> Value {
        json!({
            "removed_url_text": self.removed_url_text,
            "removed_rich_media": self.removed_rich_media,
            "removed_rich_blocks": self.removed_rich_blocks,
            "removed_main_images": self.removed_main_images,
        })
    }
}

/// 返回净化后的草稿副本。**不新增任何顶层字段**（支持 PUT 部分更新）。
pub fn sanitize_draft(draft: &Value) -> Value {
    let mut out = draft.clone();
    sanitize_in_place(&mut out);
    out
}

/// 就地净化草稿（递归；会同时处理「字符串化的 JSON」富内容）。
pub fn sanitize_in_place(v: &mut Value) -> SanitizeReport {
    scrub(v)
}

fn walk_string(s: &mut String, key: Option<&str>, report: &mut SanitizeReport) {
    // 用 owned 副本，避免后续 `*s = ...` 与 `s.trim()` 的借用冲突（release E0502）。
    let trimmed = s.trim().to_string();
    if trimmed.is_empty() {
        return;
    }

    // ① 富内容媒体字段：严格 Ozon CDN 白名单。
    //    ★ 无论通过与否都必须 return —— 媒体字段本身就是 URL，若继续走 ③ 的
    //      「正文 URL 剥离」，合法的 Ozon CDN 图片也会被当成站外链接删掉。
    if let Some(k) = key {
        if RICH_MEDIA_KEYS.contains(&k) {
            if !rich_media_allowed(&trimmed) {
                s.clear();
                report.removed_rich_media += 1;
            }
            return;
        }
        if MAIN_MEDIA_KEYS.contains(&k) {
            // 单值主图字段（primary_image / color_image）
            if !main_image_allowed(&trimmed) {
                s.clear();
                report.removed_main_images += 1;
            }
            return;
        }
    }

    // ② 字符串化的 JSON（`extra_data.rich_content` 常是字符串）：
    //    必须进去净化，否则属性 11254 会把里面的外链原样提交给 Ozon。
    //    ★ 这里只能「进 JSON 结构」净化，绝不能当普通文本走 ③ 的 URL 剥离——
    //      富内容 JSON 里的 `img.src` 全是 `https://ir-*.ozonstatic.cn/...`
    //      （Ozon 中国区自有 CDN，合法），按文本剥会把整份详情图删光。
    if looks_like_embedded_rich_json(&trimmed) {
        if let Some(mut inner) = parse_embedded_rich_json(&trimmed) {
            let before = report.total();
            walk_with_blocks(&mut inner, None, report);
            if report.total() > before {
                if let Ok(serialized) = serde_json::to_string(&inner) {
                    *s = serialized;
                }
            }
            return;
        }
        // 解析失败仍落到 ③，保证外链一定会被剥掉，不因「像 JSON」而放行。
    }

    // ③ 普通文本：剥离所有 URL 文本片段。
    let (cleaned, removed) = strip_urls_from_text(&trimmed);
    if removed > 0 {
        *s = cleaned;
        report.removed_url_text += removed;
    }
}

/// 富内容块里的 `img.src` 被清空后，整块留着会变成空白图片位，直接删块。
fn has_empty_img(v: &Value) -> bool {
    let Some(obj) = v.as_object() else {
        return false;
    };
    let Some(img) = obj.get("img") else {
        return false;
    };
    match img {
        Value::String(s) => s.is_empty(),
        Value::Object(m) => m
            .get("src")
            .and_then(|x| x.as_str())
            .map(|s| s.is_empty())
            .unwrap_or(false),
        _ => false,
    }
}

/// 带块级计数的净化入口（内部使用；`sanitize_in_place` 的包装版）。
fn sanitize_with_block_count(v: &mut Value) -> SanitizeReport {
    let mut report = SanitizeReport::default();
    walk_with_blocks(v, None, &mut report);
    report
}

fn walk_with_blocks(v: &mut Value, key: Option<&str>, report: &mut SanitizeReport) {
    match v {
        Value::String(s) => walk_string(s, key, report),
        Value::Array(arr) => {
            let k = key.unwrap_or("");
            let is_main_images = k == "images" || k == "images_360";
            for item in arr.iter_mut() {
                if is_main_images {
                    if let Value::String(s) = item {
                        if !main_image_allowed(s) {
                            s.clear();
                            report.removed_main_images += 1;
                        }
                        continue;
                    }
                }
                walk_with_blocks(item, Some(k), report);
            }
            if is_main_images {
                arr.retain(|item| match item {
                    Value::String(s) => !s.is_empty(),
                    _ => true,
                });
            }
            if BLOCK_ARRAY_KEYS.contains(&k) {
                let before = arr.len();
                arr.retain(|item| !has_empty_img(item));
                report.removed_rich_blocks += before.saturating_sub(arr.len());
            }
        }
        Value::Object(map) => {
            for (child_key, child) in map.iter_mut() {
                walk_with_blocks(child, Some(child_key.as_str()), report);
            }
        }
        _ => {}
    }
}

/// 公共净化入口：就地修改并返回报告（含块级计数）。
pub fn scrub(v: &mut Value) -> SanitizeReport {
    sanitize_with_block_count(v)
}

// ────────────────────────────── 门禁层 ──────────────────────────────

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GuardViolation {
    pub code: &'static str,
    pub field: String,
    pub detail: String,
}

impl GuardViolation {
    pub fn new(code: &'static str, field: &str, detail: impl Into<String>) -> Self {
        Self {
            code,
            field: field.to_string(),
            detail: detail.into(),
        }
    }

    /// 可直接展示给用户/写进 `publish_readiness.missing_required` 的一行文案。
    pub fn label(&self) -> String {
        format!("[{}] {}：{}", self.code, self.field, self.detail)
    }
}

#[derive(Debug, Default, Clone)]
pub struct GuardReport {
    /// 硬违规：必须人工修正后才能发布。
    pub blocking: Vec<GuardViolation>,
    /// 非阻断提示：净化层已自动处理，或建议优化。
    pub warnings: Vec<GuardViolation>,
}

impl GuardReport {
    pub fn has_blocking(&self) -> bool {
        !self.blocking.is_empty()
    }

    /// 聚合成一条可展示的错误文案（供 `validate` 返回）。
    pub fn blocking_message(&self) -> Option<String> {
        if !self.has_blocking() {
            return None;
        }
        Some(format!(
            "发布前合规校验未通过（Ozon 内容审核红线）：{}。请先修正后再发布。",
            self.blocking
                .iter()
                .map(|v| v.label())
                .collect::<Vec<_>>()
                .join("；")
        ))
    }

    pub fn blocking_labels(&self) -> Vec<String> {
        self.blocking.iter().map(|v| v.label()).collect()
    }

    pub fn warning_labels(&self) -> Vec<String> {
        self.warnings.iter().map(|v| v.label()).collect()
    }

    pub fn to_value(&self) -> Value {
        json!({
            "ok": !self.has_blocking(),
            "blocking": self.blocking.iter().map(|v| json!({
                "code": v.code, "field": v.field, "detail": v.detail, "label": v.label(),
            })).collect::<Vec<_>>(),
            "warnings": self.warnings.iter().map(|v| json!({
                "code": v.code, "field": v.field, "detail": v.detail, "label": v.label(),
            })).collect::<Vec<_>>(),
        })
    }
}

/// 类目 → 该类目下商品文本**至少应出现一个**的身份词。
/// 命中类目标记却一个身份词都没有 = 类目错放。
struct CategoryRule {
    markers: &'static [&'static str],
    requires_any: &'static [&'static str],
    hint: &'static str,
}

const CATEGORY_RULES: &[CategoryRule] = &[CategoryRule {
    markers: &[
        "遥控模型",
        "无线电遥控玩具",
        "радиоуправля",
        "remote control",
        "радиомодел",
    ],
    requires_any: &[
        "дрон",
        "квадрокоптер",
        "радиоуправля",
        "пульт ду",
        "пульт дистанцион",
        "машинка на радио",
        "drone",
        "quadcopter",
        "rc ",
        "модель самол",
        "модель автомоб",
    ],
    hint: "该类目只适用于遥控模型/玩具及其配件；电子制作、焊接套件不属于此类",
}];

/// 其它商品的「强特征词」。若商品名里完全没有、但描述/富内容里出现 ≥2 个，
/// 判定为跨商品内容污染（本次事故的直接形态）。
const FOREIGN_TOPICS: &[(&str, &[&str])] = &[
    (
        "无人机/航模",
        &[
            "дрон",
            "квадрокоптер",
            "видеодрон",
            "mavic",
            "пропеллер",
            "гироскоп",
            "полетный контроллер",
            "радиус действия",
            "quadcopter",
        ],
    ),
    (
        "汽车应急启动电源",
        &[
            "пусковое устройство",
            "jump starter",
            "термопаста",
            "шланги и струбцины",
            "автомобильный аккумулятор",
            "прикуривател",
        ],
    ),
    (
        "球拍/运动器材",
        &["ракетка", "ракетки для", "padel", "теннисн"],
    ),
    (
        "无人机桨叶配件",
        &["лопаст", "пропеллер", "dji mavic", "low-noise propeller"],
    ),
];

fn contains_cjk(text: &str) -> bool {
    text.chars().any(|c| {
        let u = c as u32;
        (0x4E00..=0x9FFF).contains(&u)
            || (0x3400..=0x4DBF).contains(&u)
            || (0x3040..=0x30FF).contains(&u)
            || (0xAC00..=0xD7AF).contains(&u)
    })
}

fn extra_object(draft: &Value) -> Option<&Value> {
    draft.get("extra_data")
}

/// 取类目提示文本：只认「当前生效的类目名」。
///
/// ★ 不用 `extra_data.category_resolution`——那是解析时的**候选留档**，歧义时会同时
///   列出多个类目（含遥控模型等）。若把它并进来，正常落在电子类目的商品也会因候选里
///   出现过遥控类目而被误判成「类目错放」。宁可跳过检查，也不误杀。
fn category_text(draft: &Value) -> String {
    let mut parts: Vec<String> = Vec::new();
    for key in ["category_name", "category_path", "category_breadcrumbs"] {
        if let Some(s) = draft.get(key).and_then(|v| v.as_str()) {
            if !s.trim().is_empty() {
                parts.push(s.to_string());
            }
        }
    }
    if let Some(extra) = extra_object(draft) {
        for key in ["category_name", "category_path", "category_breadcrumbs"] {
            if let Some(s) = extra.get(key).and_then(|v| v.as_str()) {
                if !s.trim().is_empty() {
                    parts.push(s.to_string());
                }
            }
        }
    }
    parts.join(" ")
}

/// 取一个字段的文本（可能是字符串化 JSON），用于门禁文本比对。
fn field_text(v: Option<&Value>) -> String {
    match v {
        Some(Value::String(s)) => s.clone(),
        Some(other) => serde_json::to_string(other).unwrap_or_default(),
        None => String::new(),
    }
}

/// 收集草稿里所有会被 Ozon 读到的「正文」（描述 / 富内容 / 4191 属性 / 要点）。
fn body_text(draft: &Value) -> String {
    let mut parts: Vec<String> = Vec::new();
    if let Some(s) = draft.get("description").and_then(|v| v.as_str()) {
        parts.push(s.to_string());
    }
    parts.push(field_text(draft.get("rich_content")));
    if let Some(extra) = extra_object(draft) {
        parts.push(field_text(extra.get("rich_content")));
        parts.push(field_text(extra.get("bullets")));
    }
    parts.push(field_text(draft.get("bullets")));
    // attributes 里的 4191（Аннотация）也是 Ozon 真正读取的描述。
    if let Some(attrs) = draft.get("attributes").and_then(|v| v.as_array()) {
        for a in attrs {
            if a.get("id").and_then(|v| v.as_i64()) == Some(4191) {
                if let Some(vals) = a.get("values").and_then(|v| v.as_array()) {
                    for x in vals {
                        if let Some(s) = x.get("value").and_then(|v| v.as_str()) {
                            parts.push(s.to_string());
                        }
                    }
                }
            }
        }
    }
    parts.join(" ")
}

fn count_hits(haystack: &str, needles: &[&str]) -> usize {
    needles.iter().filter(|n| haystack.contains(**n)).count()
}

/// 主门禁：对一份草稿做全部合规检查（纯函数）。
///
/// `draft` 传**原始草稿**；函数内部自行做一次净化来推断「提交出去的实际形态」，
/// 因此对站外链接/坏图只给 warning（净化层会自动修），不会重复阻断。
pub fn check_draft(draft: &Value) -> GuardReport {
    let mut report = GuardReport::default();
    let mut cleaned = draft.clone();
    let sanitize = scrub(&mut cleaned);

    // ── 提示项：净化层已自动处理的问题 ──
    if sanitize.removed_url_text > 0 {
        report.warnings.push(GuardViolation::new(
            CODE_EXTERNAL_URL,
            "description / rich_content",
            format!(
                "检测到 {} 处站外链接，已自动剥离（Ozon 详情严禁外链）",
                sanitize.removed_url_text
            ),
        ));
    }
    if sanitize.removed_rich_media > 0 || sanitize.removed_rich_blocks > 0 {
        report.warnings.push(GuardViolation::new(
            CODE_SUSPICIOUS_MEDIA,
            "rich_content",
            format!(
                "检测到 {} 个非 Ozon CDN 图片字段、{} 个图片块，已自动移除；请改用编辑器直传图片",
                sanitize.removed_rich_media, sanitize.removed_rich_blocks
            ),
        ));
    }
    if sanitize.removed_main_images > 0 {
        report.warnings.push(GuardViolation::new(
            CODE_SUSPICIOUS_MEDIA,
            "images",
            format!(
                "已剔除 {} 条疑似文档/短链的非图片 URL",
                sanitize.removed_main_images
            ),
        ));
    }

    let name = draft
        .get("name")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_lowercase();
    let body = body_text(draft).to_lowercase();
    let category = category_text(draft).to_lowercase();
    let all_text = format!("{name} {body}");

    // ── ① 类目错放 ──
    for rule in CATEGORY_RULES {
        let marker_hit = rule.markers.iter().any(|m| category.contains(m));
        if !marker_hit {
            continue;
        }
        let identity_hits = count_hits(&all_text, rule.requires_any);
        if identity_hits == 0 {
            report.blocking.push(GuardViolation::new(
                CODE_CATEGORY_MISMATCH,
                "description_category_id / type_id",
                format!(
                    "类目「{}」与商品内容不符：{}。请重新选择类目（可用「类目解析」候选或人工指定）",
                    category.chars().take(60).collect::<String>(),
                    rule.hint
                ),
            ));
        }
    }
    // 焊接套件进「儿童用品」：带烙铁/焊锡的 DIY 电子套件不属于儿童玩具类目。
    let is_children = category.contains("儿童用品") || category.contains("детские товары");
    let is_soldering = all_text.contains("пайк")
        || all_text.contains("радиоконструктор")
        || all_text.contains("solder")
        || all_text.contains("焊接");
    if is_children && is_soldering {
        report.blocking.push(GuardViolation::new(
            CODE_CATEGORY_MISMATCH,
            "description_category_id / type_id",
            "焊接/DIY 电子套件不能放在「儿童用品」类目（安全与认证要求不符），请改选电子/兴趣爱好类目",
        ));
    }

    // ── ② 描述张冠李戴 ──
    for (topic, words) in FOREIGN_TOPICS {
        let in_name = count_hits(&name, words);
        let in_body = count_hits(&body, words);
        if in_name == 0 && in_body >= 2 {
            report.blocking.push(GuardViolation::new(
                CODE_CROSS_CATEGORY_TEXT,
                "description / rich_content / attributes",
                format!(
                    "描述里出现「{}」相关词 {} 处，但商品名并不属于该品类 —— 疑似从其它商品复制了内容，请清空重写",
                    topic, in_body
                ),
            ));
        }
    }

    // ── ③ 描述缺陷（内容评分 0 分根因）──
    let description = draft
        .get("description")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim();
    if description.is_empty() {
        // 描述为空由 ⑥ 段 publish_readiness / Ozon 类目 schema 的必填项负责拦截，
        // 这里只提示，避免与既有「先建草稿 → 再补全」流程冲突。
        report.warnings.push(GuardViolation::new(
            CODE_DESCRIPTION_EMPTY,
            "description",
            "商品描述为空，Ozon 产品描述评分必为 0/25；建议运行「AI 一键优化」生成俄文描述",
        ));
    } else {
        if contains_cjk(description) {
            report.blocking.push(GuardViolation::new(
                CODE_DESCRIPTION_CJK,
                "description",
                "商品描述含中文/日文/韩文，Ozon 俄文卡片会判信息错误，请改为纯俄语",
            ));
        }
        if description.chars().count() < 40 {
            report.warnings.push(GuardViolation::new(
                CODE_DESCRIPTION_SHORT,
                "description",
                "描述不足 40 字符，内容评分可能偏低，建议补充规格与适用场景",
            ));
        }
    }

    // ── ④ 主图可用性（按净化后的形态判断，避免「校验通过但提交时图被删光」）──
    let usable_images = cleaned
        .get("images")
        .and_then(|v| v.as_array())
        .map(|a| {
            a.iter()
                .filter(|x| x.as_str().map(|s| !s.is_empty()).unwrap_or(false))
                .count()
        })
        .unwrap_or(0);
    if usable_images == 0 {
        report.blocking.push(GuardViolation::new(
            CODE_MEDIA_EMPTY,
            "images",
            "没有可提交的主图直链，请重新上传图片（Ozon 不接受文档链接/短链）",
        ));
    }

    report
}

/// 供 UI / 日志使用的单行摘要。
pub fn guard_summary(report: &GuardReport) -> String {
    format!(
        "blocking={} warnings={} {}",
        report.blocking.len(),
        report.warnings.len(),
        report.blocking_labels().join(" | ")
    )
}

// ────────────────────────────── 回归测试 ──────────────────────────────
//
// 样例取自 2026-11-08 被 Ozon 批量封锁的真实商品卡片：
// DIY FM 收音机焊接套件，类目被错放进遥控模型配件，描述混入无人机文案，
// 富内容里带 fast-fix.ru 幻觉文档链接与非 Ozon CDN 图片。

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const OZON_IMG: &str = "https://ir-20.ozonstatic.cn/s3/multimedia-1-9/9820819701.jpg";
    const FAST_FIX: &str = "https://fast-fix.ru/ozon.ru/docs/?doc_id=8f7cdd6f-0e95";

    fn clean_draft() -> Value {
        json!({
            "offer_id": "offer-1-3740778074",
            "name": "радиоконструктор fm радио diy набор",
            "description": "Набор для пайки и сборки FM приемника: 60 деталей, светодиодный индикатор, диапазон 87-108 МГц, питание от двух батареек АА или от сети 5 В. Подходит для обучения навыкам пайки и чтения схем.",
            "description_category_id": 17028981,
            "type_id": 970988171,
            "price": 100.33,
            "vat": 0,
            "barcode": "2006083453021",
            "images": [OZON_IMG],
            "primary_image": OZON_IMG,
            "attributes": [{"complex_id": 0, "id": 85, "values": [{"value": "OEM"}]}],
            "extra_data": {
                "category_name": "Электроника / Радиодетали и наборы для сборки"
            }
        })
    }

    fn rich_json_with_external_links() -> Value {
        json!({
            "content": [
                {
                    "widgetName": "raTextBlock",
                    "title": {"items": [{"type": "text", "content": "DIY набор для пайки"}]},
                    "text": {"items": [
                        {"type": "text", "content": format!("Электронная инструкция: {}", FAST_FIX)},
                        {"type": "br"}
                    ]}
                },
                {
                    "widgetName": "raShowcase",
                    "type": "chess",
                    "blocks": [
                        {"img": {"src": OZON_IMG, "srcMobile": OZON_IMG}, "imgLink": ""},
                        {"img": {"src": "https://third-party-cdn.example.com/a.jpg", "srcMobile": "https://third-party-cdn.example.com/a.jpg"}, "imgLink": "https://evil.example.com/buy"}
                    ]
                }
            ],
            "version": 0.3
        })
    }

    #[test]
    fn strip_urls_removes_hallucinated_document_link() {
        let (cleaned, n) = strip_urls_from_text(&format!(
            "Электронная инструкция на русском языке {}",
            FAST_FIX
        ));
        assert_eq!(n, 1);
        assert!(!cleaned.contains("fast-fix"));
        assert!(!cleaned.contains("http"));
        assert!(cleaned.starts_with("Электронная инструкция"));
    }

    #[test]
    fn rich_media_whitelist_accepts_ozon_cdn_only() {
        assert!(
            rich_media_allowed(OZON_IMG),
            "ir-20.ozonstatic.cn 是 Ozon 中国区 CDN，必须放行"
        );
        assert!(rich_media_allowed("https://cdn1.ozone.ru/s3/x.jpg"));
        assert!(rich_media_allowed(""), "imgLink 允许空串");
        assert!(!rich_media_allowed(
            "https://third-party-cdn.example.com/a.jpg"
        ));
        assert!(!rich_media_allowed(FAST_FIX));
    }

    #[test]
    fn main_image_allows_normal_direct_link_but_rejects_doc_and_short_links() {
        assert!(main_image_allowed(OZON_IMG));
        assert!(main_image_allowed(
            "https://cbu01.alicdn.com/img/ibank/a.jpg"
        ));
        assert!(!main_image_allowed(FAST_FIX));
        assert!(!main_image_allowed("https://bit.ly/abc"));
        assert!(!main_image_allowed("https://cdn.example.com/manual.pdf"));
    }

    #[test]
    fn sanitize_strips_external_links_and_bad_images() {
        let mut draft = clean_draft();
        draft["extra_data"]["rich_content"] = json!(rich_json_with_external_links().to_string());
        draft["description"] = json!(format!("Инструкция доступна здесь {}", FAST_FIX));

        let cleaned = sanitize_draft(&draft);
        let blob = serde_json::to_string(&cleaned).unwrap();
        assert!(!blob.contains("fast-fix"), "站外文档链接必须被剥离");
        assert!(!blob.contains("evil.example.com"), "imgLink 外链必须被清空");
        assert!(
            !blob.contains("third-party-cdn.example.com"),
            "非 Ozon CDN 图必须被移除"
        );
        assert!(blob.contains(OZON_IMG), "合法 Ozon CDN 图必须保留");
        assert!(cleaned["description"]
            .as_str()
            .unwrap()
            .starts_with("Инструкция"));
    }

    #[test]
    fn sanitize_handles_object_rich_content_and_removes_empty_block() {
        let mut draft = clean_draft();
        draft["rich_content"] = rich_json_with_external_links();
        let cleaned = sanitize_draft(&draft);
        let blocks = cleaned["rich_content"]["content"][1]["blocks"]
            .as_array()
            .expect("raShowcase blocks");
        assert_eq!(
            blocks.len(),
            1,
            "不合格图片块应被整块删除，只留 Ozon CDN 图"
        );
    }

    #[test]
    fn guard_blocks_wrong_category() {
        let mut draft = clean_draft();
        draft["extra_data"]["category_name"] =
            json!("儿童用品 > 无线电遥控玩具 > 遥控模型配件、套件");
        let report = check_draft(&draft);
        assert!(report.has_blocking());
        assert!(report
            .blocking
            .iter()
            .any(|v| v.code == CODE_CATEGORY_MISMATCH));
    }

    #[test]
    fn guard_blocks_cross_category_drone_text() {
        let mut draft = clean_draft();
        draft["description"] = json!(
            "Простой дрон с камерой и радиоуправлением. Видеодрон с радиоуправлением подходит детям. Дрон-квадрокоптер имеет 6-осевой гироскоп и радиус действия 100 метров."
        );
        let report = check_draft(&draft);
        assert!(report
            .blocking
            .iter()
            .any(|v| v.code == CODE_CROSS_CATEGORY_TEXT));
    }

    #[test]
    fn guard_blocks_cjk_description() {
        let mut draft = clean_draft();
        draft["description"] =
            json!("这是一款适合初学者的 FM 收音机焊接套件，包含 60 个元件，支持 87-108MHz 频段。");
        let report = check_draft(&draft);
        assert!(report
            .blocking
            .iter()
            .any(|v| v.code == CODE_DESCRIPTION_CJK));
    }

    #[test]
    fn guard_allows_clean_card() {
        let report = check_draft(&clean_draft());
        assert!(
            !report.has_blocking(),
            "干净卡片不应被误杀：{:?}",
            report.blocking_labels()
        );
    }

    #[test]
    fn guard_warns_instead_of_blocking_on_external_links() {
        let mut draft = clean_draft();
        draft["description"] = json!(format!(
            "Набор для пайки FM приемника с подробной инструкцией. {}",
            FAST_FIX
        ));
        let report = check_draft(&draft);
        assert!(!report.has_blocking(), "外链由净化层自动剥离，不应重复阻断");
        assert!(report.warnings.iter().any(|v| v.code == CODE_EXTERNAL_URL));
    }

    /// 端到端：唯一 import 收敛点产出的 payload 里绝不能出现站外链接 / 非 Ozon CDN 图。
    #[test]
    fn build_ozon_items_never_emits_external_links() {
        let mut draft = clean_draft();
        draft["extra_data"]["rich_content"] = json!(rich_json_with_external_links().to_string());
        draft["description"] = json!(format!("Инструкция: {}", FAST_FIX));

        let items =
            crate::application::listing_draft_service::ListingDraftService::build_ozon_items(
                &draft,
            );
        assert!(!items.is_empty());
        let blob = serde_json::to_string(&items).unwrap();
        assert!(!blob.contains("fast-fix"), "4191/11254 里不能残留站外链接");
        assert!(!blob.contains("third-party-cdn.example.com"));
        assert!(!blob.contains("evil.example.com"));
        assert!(blob.contains(OZON_IMG));
    }

    #[test]
    fn guard_report_serializes_for_publish_readiness() {
        let mut draft = clean_draft();
        draft["extra_data"]["category_name"] =
            json!("儿童用品 > 无线电遥控玩具 > 遥控模型配件、套件");
        let value = check_draft(&draft).to_value();
        assert_eq!(value["ok"], json!(false));
        assert!(value["blocking"].as_array().unwrap().len() > 0);
        assert!(value["blocking"][0]["label"]
            .as_str()
            .unwrap()
            .contains("CATEGORY_MISMATCH"));
    }
}

// ────────── Ozon 中国区 CDN 白名单回归（用户 2026-11-08 纠正）──────────
//
// `https://ir-20.ozonstatic.cn/s3/...` 是 Ozon 自有 CDN（卖家后台与商品详情页
// 大量使用），不是「非官方 .cn 图床」，绝不能被当成站外热链删除。
// 下面用用户实际贴出的 FM 收音机套件富内容 JSON 原样验证。

#[cfg(test)]
mod tests_ozon_cn_cdn {
    use super::*;
    use serde_json::json;

    const IMG_1: &str = "https://ir-20.ozonstatic.cn/s3/multimedia-1-9/9820819701.jpg";
    const IMG_2: &str = "https://ir-20.ozonstatic.cn/s3/multimedia-1-s/9820820332.jpg";
    const IMG_3: &str = "https://ir-20.ozonstatic.cn/s3/multimedia-1-g/9820820428.jpg";

    /// 用户提供的真实富内容（3 张图、无外链），结构与 Ozon 后台一致。
    fn real_rich_json() -> Value {
        json!({
            "content": [
                {
                    "widgetName": "raTextBlock",
                    "title": {"items": [{"type": "text", "content": "DIY набор для пайки и сборки FM радио своими руками."}]},
                    "text": {"items": [
                        {"type": "text", "content": "Подходит для начинающих радиолюбителей, учебных проектов и практики пайки."},
                        {"type": "br"},
                        {"type": "text", "content": "Электронная инструкция на русском языке доступна по QR-коду"}
                    ], "size": "size2"}
                },
                {
                    "widgetName": "raShowcase",
                    "type": "chess",
                    "blocks": [
                        {"img": {"src": IMG_1, "srcMobile": IMG_1, "alt": ""}, "imgLink": "",
                         "text": {"items": [{"type": "text", "content": "Набор для сборки FM приемника предназначен для обучения навыкам пайки."}]}},
                        {"img": {"src": IMG_2, "srcMobile": IMG_2, "alt": ""}, "imgLink": "",
                         "text": {"items": [{"type": "text", "content": "Характеристики: Диапазон 87-108 МГц."}]}},
                        {"img": {"src": IMG_3, "srcMobile": IMG_3, "alt": ""}, "imgLink": "",
                         "text": {"items": [{"type": "text", "content": "Для кого этот набор?"}]}}
                    ]
                }
            ],
            "version": 0.3
        })
    }

    fn draft_with(rich: Value) -> Value {
        json!({
            "offer_id": "offer-fm-3740778074",
            "name": "радиоконструктор fm радио diy набор для пайки",
            "description": "Набор для пайки и сборки FM приемника: 60 деталей, диапазон 87-108 МГц, питание 2xAA или 5 В.",
            "images": [IMG_1],
            "primary_image": IMG_1,
            "extra_data": {
                "category_name": "Электроника / Радиодетали и наборы для сборки",
                "rich_content": rich
            }
        })
    }

    #[test]
    fn ozon_cn_cdn_hosts_are_official() {
        for url in [
            IMG_1,
            "https://ir-1.ozonstatic.cn/s3/a.jpg",
            "https://ir-21.ozonstatic.cn/s3/multimedia-2/b.png",
            "https://cdn1.ozone.ru/s3/x.jpg",
            "https://ir.ozonstatic.com/s3/x.jpg",
            "https://cdn2.ozonstatic.ru/s3/x.jpg",
        ] {
            assert!(
                is_ozon_media_host(url) && rich_media_allowed(url),
                "Ozon 自有 CDN 必须放行：{url}"
            );
        }
        assert!(!is_ozon_media_host(
            "https://ir-20.ozonstatic.cn.evil.com/a.jpg"
        ));
        assert!(!rich_media_allowed("https://third-party.example.com/a.jpg"));
    }

    #[test]
    fn real_rich_json_survives_sanitize_with_all_three_images() {
        let draft = draft_with(json!(real_rich_json().to_string()));
        let cleaned = sanitize_draft(&draft);
        let blob = serde_json::to_string(&cleaned).unwrap();
        for img in [IMG_1, IMG_2, IMG_3] {
            assert!(blob.contains(img), "合法 Ozon CDN 图被误删：{img}");
        }
        let rich: Value =
            serde_json::from_str(cleaned["extra_data"]["rich_content"].as_str().unwrap()).unwrap();
        assert_eq!(rich["content"][1]["blocks"].as_array().unwrap().len(), 3);
    }

    #[test]
    fn real_rich_json_as_object_keeps_all_images() {
        let cleaned = sanitize_draft(&draft_with(real_rich_json()));
        let blocks = cleaned["extra_data"]["rich_content"]["content"][1]["blocks"]
            .as_array()
            .unwrap();
        assert_eq!(blocks.len(), 3);
    }

    #[test]
    fn rich_json_with_bom_or_prefix_still_keeps_ozon_images() {
        let raw = format!("\u{FEFF}富内容 JSON 如下：\n{}", real_rich_json());
        let draft = draft_with(json!(raw));
        let cleaned = sanitize_draft(&draft);
        let blob = serde_json::to_string(&cleaned).unwrap();
        assert!(
            blob.contains(IMG_1),
            "带 BOM/前缀时不能把合法 CDN 图当外链剥掉"
        );
        assert!(blob.contains(IMG_3));
    }

    #[test]
    fn guard_does_not_warn_on_official_ozon_cdn_images() {
        let report = check_draft(&draft_with(json!(real_rich_json().to_string())));
        assert!(!report.has_blocking(), "{:?}", report.blocking_labels());
        assert!(
            !report
                .warnings
                .iter()
                .any(|v| v.code == CODE_SUSPICIOUS_MEDIA),
            "官方 CDN 图不应触发可疑媒体告警：{:?}",
            report.warning_labels()
        );
    }

    #[test]
    fn external_doc_link_is_still_stripped_even_next_to_ozon_images() {
        let mut rich = real_rich_json();
        rich["content"][0]["text"]["items"][0]["content"] =
            json!("Электронная инструкция: https://fast-fix.ru/ozon.ru/docs/?doc_id=8f7cdd6f");
        let cleaned = sanitize_draft(&draft_with(json!(rich.to_string())));
        let blob = serde_json::to_string(&cleaned).unwrap();
        assert!(!blob.contains("fast-fix"), "幻觉文档链接必须被剥离");
        assert!(blob.contains(IMG_1), "剥外链不能连带删掉合法 CDN 图");
        assert!(blob.contains(IMG_3));
    }
}
