//! meta_fill 的纯文本 / 数组过滤与字符判定助手。
//!
//! 从 `MetaFillService` 主体拆出：所有函数无状态、无副作用，仅供
//! `MetaFillService::fill` 与单元测试直接调用。拆出后 `mod.rs` 仅保留
//! 关联方法门面（委托至此），不改任何过滤语义。

use std::collections::HashSet;

use serde_json::{json, Value};

/// `bullets.type` 白名单（对应前端「卖点 / 优势 / 目标人群」三段展示），
/// 定义在 `mod.rs`，此处在 `filter_bullets` 内经全路径引用。
const BULLET_TYPE_WHITELIST: [&str; 3] =
    crate::application::meta_fill_service::BULLET_TYPE_WHITELIST;

/// `model_name` 最大字符数（超过即丢弃，视为缺失）。
const MAX_MODEL_NAME_CHARS: usize = 80;
/// 单条 bullet 最大字符数（超过即丢弃该条）。
const MAX_BULLET_CHARS: usize = 60;
/// `theme_tags` 数量上限。
const MAX_THEME_TAGS: usize = 8;
/// `bullets` 数量上限。
const MAX_BULLETS: usize = 6;

/// 过滤 `model_name`：字符串、trim 后 `0 < 字符数 ≤ 80`，且字符必须全部落在
/// 「西里尔字母 / 拉丁字母 / 数字 / 常见型号分隔符（_-.() 空格）」白名单内。
/// 拉丁/西里尔混排（如 `[V9]_Разрядник_145451`）仍允许，但单字符组成要至少
/// 50% 是「俄文西里尔字母」以确保是「俄式型号」而非乱码。
pub(crate) fn filter_model_name(v: Option<&Value>) -> Option<String> {
    let s = v?.as_str()?.trim();
    let count = s.chars().count();
    if count == 0 || count > MAX_MODEL_NAME_CHARS {
        return None;
    }
    if !s.chars().all(is_model_name_char) {
        return None;
    }
    let cyrillic = s
        .chars()
        .filter(|c| matches!(*c, 'а'..='я' | 'А'..='Я' | 'ё' | 'Ё'))
        .count();
    // 至少 50% 是西里尔字母（允许一定拉丁/数字混杂，如「XR-100_АА」）。
    if count >= 4 && cyrillic * 2 < count {
        return None;
    }
    Some(s.to_string())
}

/// 过滤 `theme_tags`：字符串数组、trim 后小写、去 `#` 前缀、去重、
/// 上限 8 个、过滤与标题完全重复的项、仅保留西里尔/拉丁字母+数字+下划线+连字符，
/// 且必须统一使用单一字母表（不接受西里尔拉丁混排，那一定是 LLM 乱码）。
pub(crate) fn filter_theme_tags(v: Option<&Value>, title_lower: &str) -> Vec<String> {
    let mut seen: HashSet<String> = HashSet::new();
    let mut tags: Vec<String> = Vec::new();
    if let Some(arr) = v.and_then(|x| x.as_array()) {
        for item in arr {
            if tags.len() >= MAX_THEME_TAGS {
                break;
            }
            let Some(raw) = item.as_str() else { continue };
            let mut t = raw.trim().to_lowercase();
            if let Some(stripped) = t.strip_prefix('#') {
                t = stripped.trim().to_string();
            }
            if t.is_empty() {
                continue;
            }
            // 字符白名单：拒绝乱码（仅俄文/拉丁字母+数字+常见分隔符）。
            if !t.chars().all(is_tag_char) {
                continue;
            }
            // 至少含一个字母（避免纯数字标签）。
            if !t.chars().any(|c| c.is_alphabetic()) {
                continue;
            }
            // 单一字母表：西里尔与拉丁不混排（混排通常是 LLM 乱码音译）。
            let has_cyr = t.chars().any(|c| matches!(c, 'а'..='я' | 'ё'));
            let has_lat = t.chars().any(|c| matches!(c, 'a'..='z'));
            if has_cyr && has_lat {
                continue;
            }
            if !title_lower.is_empty() && t == title_lower {
                continue;
            }
            if seen.insert(t.clone()) {
                tags.push(t);
            }
        }
    }
    tags
}

/// 过滤 `bullets`：`{type, text}` 对象、type 在白名单、text trim 后
/// `0 < 字符数 ≤ 60`；过滤非法项并限制 4-6 条。
pub(crate) fn filter_bullets(v: Option<&Value>) -> Vec<Value> {
    let mut out: Vec<Value> = Vec::new();
    if let Some(arr) = v.and_then(|x| x.as_array()) {
        for item in arr {
            if out.len() >= MAX_BULLETS {
                break;
            }
            let btype = item.get("type").and_then(|x| x.as_str()).unwrap_or("");
            if !BULLET_TYPE_WHITELIST.contains(&btype) {
                continue;
            }
            let text = item
                .get("text")
                .and_then(|x| x.as_str())
                .unwrap_or("")
                .trim();
            let count = text.chars().count();
            if count == 0 || count > MAX_BULLET_CHARS {
                continue;
            }
            // 要点是 Ozon 上架文案，绝不接受中文（含 【卖点】 这类包装残留）。
            if contains_cjk(text) {
                continue;
            }
            out.push(json!({ "type": btype, "text": text }));
        }
    }
    out
}

/// `model_name` 允许的字符：西里尔字母 / 拉丁字母 / 数字 / `_-.() 空格`。
/// 不允许 emoji、特殊符号（防 AI 输出 `[V9]🔥_...` 这类）。
///
/// 方括号 `[ ]` 允许：SKU 风格型号（如 `[V9]_Раздвижная_145451`）在俄罗斯电商
/// 是常见命名约定，过严会整条丢弃。仍禁 emoji 与 CJK，避免「上架文案不得含中文」
/// 污染进型号字段。
fn is_model_name_char(c: char) -> bool {
    matches!(c,
        'а'..='я' | 'А'..='Я' | 'ё' | 'Ё'
        | 'a'..='z' | 'A'..='Z'
        | '0'..='9'
        | '_' | '-' | '.' | '(' | ')' | ' ' | '[' | ']'
    )
}

/// `theme_tag` 允许的字符：西里尔 / 拉丁字母 + 数字 + `_-+`。
/// 比 model_name 更严：不允括号、句点、空格（标签是连续词）。
fn is_tag_char(c: char) -> bool {
    matches!(c,
        'а'..='я' | 'А'..='Я' | 'ё' | 'Ё'
        | 'a'..='z' | 'A'..='Z'
        | '0'..='9'
        | '_' | '-' | '+'
    )
}

/// 是否含 CJK 字符（中文/日文/韩文表意文字）。
///
/// 用于「上架文案不得出现中文」的硬约束：meta 生成结果、草稿存量 bullets
/// （可能来自旧版前端的 【卖点】 中文包装）都用它判定并触发重生成/替换。
pub(crate) fn contains_cjk(s: &str) -> bool {
    s.chars().any(|c| {
        matches!(c,
            '\u{4e00}'..='\u{9fff}'   // CJK 统一表意文字
            | '\u{3400}'..='\u{4dbf}' // 扩展 A
            | '\u{3000}'..='\u{303f}' // CJK 标点（含 【】）
        )
    })
}
