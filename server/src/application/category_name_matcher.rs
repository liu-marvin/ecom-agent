//! 俄语类目名匹配纯函数：词干化 + Jaro-Winkler 加权打分。
//!
//! 用于把采集到的商品俄语类目名/面包屑匹配到卖家后台类目属性库的 `cid`。
//! 设计纪律（见 dual-driver-spec / 用户拍板 Q1-A）：
//! - 只用俄语原文匹配，**禁止中文机翻**；采集侧 `characteristics_all`/面包屑已是俄语。
//! - 严禁用 `ozon_description_categories.name_ru`（成片中俄错位，见 `category_resolver.rs`）。
//! - 直通条件严格：Top1 ≥ 0.90 且领先 Top2 ≥ 0.10，否则交 AI 精排。

use rust_stemmers::{Algorithm, Stemmer};
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[cfg(test)]
#[path = "tests_category_name_matcher.rs"]
mod tests_category_name_matcher;

/// 直通阈值：Top1 绝对分。
pub const DIRECT_MIN_SCORE: f64 = 0.90;
/// 直通阈值：Top1 领先 Top2 的最小差值。
pub const DIRECT_MIN_MARGIN: f64 = 0.10;
/// 本地 KV 对齐的模糊匹配阈值（特征名 ↔ 属性名）。
pub const FUZZY_MIN_SCORE: f64 = 0.88;

/// 俄语规范化：ё→е、转小写、空白折叠。幂等。
pub fn normalize_ru(s: &str) -> String {
    s.trim()
        .to_lowercase()
        .chars()
        .map(|c| if c == 'ё' { 'е' } else { c })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// 单个俄语词词干化（Algorithm::Russian）。调用方应先 `normalize_ru`。
pub fn stem_ru(s: &str) -> String {
    let stemmer = Stemmer::create(Algorithm::Russian);
    stemmer.stem(s).to_string()
}

/// 路径词干化：按 `>` / `/` 分段，逐段 normalize + stem，空格连接。
pub fn stem_path(path: &str) -> String {
    path.split(['>', '/'])
        .map(normalize_ru)
        .filter(|seg| !seg.is_empty())
        .map(|seg| stem_ru(&seg))
        .collect::<Vec<_>>()
        .join(" ")
}

/// 复合词子串加分阈值：候选 stem 是查询 stem 的子串且长度达标时，视为强匹配。
///
/// 场景：采集末级 `Электророзетки` 词干是 `электророзетк`，正确类目 `Розетка`
/// 词干是 `розетк`——后者是前者的后缀子串。若只用 JW，所有 `Электро-` 开头的
/// 无关类目（Электроточило/Электрогрелка…）共享前缀得分更高，把正确类目挤出 Top15。
/// 子串命中说明查询词里**完整包含**了候选类目名（只是多了前缀/后缀修饰），
/// 这是比共享前缀强得多的信号。
const SUBSTRING_MIN_LEN: usize = 4;
const SUBSTRING_SCORE: f64 = 0.92;

/// 末级名 + 全路径的加权得分：0.7 * JW(末级名) + 0.3 * JW(全路径)。
/// 输入应为已词干化的字符串（由 `stem_ru`/`stem_path` 产出）。
///
/// # 复合词子串修正
///
/// 纯 JW 对共同前缀（`электро`）加分过高，导致「插座 Электророзетки」匹配到
/// 「电子锁 Электронный замок」等一堆同前缀类目。这里增加子串判定：
/// 候选 stem 完整出现在查询 stem 中（且长度 ≥ [`SUBSTRING_MIN_LEN`]）时，
/// leaf 分直接取 [`SUBSTRING_SCORE`]，压过所有「仅共享前缀」的伪高分。
pub fn score(leaf_stem: &str, path_stem: &str, name_stem: &str, cand_path_stem: &str) -> f64 {
    let leaf_raw = if leaf_stem.is_empty() || name_stem.is_empty() {
        0.0
    } else {
        strsim::jaro_winkler(leaf_stem, name_stem)
    };
    // 子串命中：候选类目名是查询名的组成部分（复合词核心词）。
    let leaf = if name_stem.chars().count() >= SUBSTRING_MIN_LEN && leaf_stem.contains(name_stem) {
        SUBSTRING_SCORE.max(leaf_raw)
    } else {
        leaf_raw
    };
    // 词级精确命中：候选名按空格分词，任一词与查询词干**完全相等**时给最高分。
    // 场景：查询 `Ножи`(нож)，候选 `Нож канцелярский`(нож канцелярск) 首词完全相等 → 精确；
    // 而 `Ножницы`(ножниц) 词干不等 → 仅共享前缀，不该排在精确匹配之前。
    let leaf = if !leaf_stem.is_empty() && name_stem.split_whitespace().any(|w| w == leaf_stem) {
        EXACT_WORD_SCORE.max(leaf)
    } else {
        leaf
    };

    let path = if path_stem.is_empty() || cand_path_stem.is_empty() {
        0.0
    } else {
        strsim::jaro_winkler(path_stem, cand_path_stem)
    };
    0.7 * leaf + 0.3 * path
}

/// 词级精确命中的 leaf 分（高于子串分、低于完全相等 1.0）。
const EXACT_WORD_SCORE: f64 = 0.95;

/// 候选（召回结果）。cid/type_ids 来自属性库行。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct MatchCandidate {
    pub cid: String,
    pub type_ids: Vec<i64>,
    pub name_ru: String,
    pub path_ru: String,
    pub score: f64,
}

/// 从属性库行（`ozon_categories` 查询结果 Value）召回并精算 Top N。
/// 每行需含：cid, name_stem, path_stem, name_ru, path_ru, type_ids_json。
pub fn recall_top(
    q_leaf_stem: &str,
    q_path_stem: &str,
    rows: &[Value],
    top_n: usize,
) -> Vec<MatchCandidate> {
    let mut out: Vec<MatchCandidate> = rows
        .iter()
        .filter_map(|r| {
            let cid = r
                .get("cid")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            if cid.is_empty() {
                return None;
            }
            let name_stem = r.get("name_stem").and_then(|v| v.as_str()).unwrap_or("");
            let path_stem = r.get("path_stem").and_then(|v| v.as_str()).unwrap_or("");
            let s = score(q_leaf_stem, q_path_stem, name_stem, path_stem);
            if s <= 0.0 {
                return None;
            }
            let type_ids: Vec<i64> = r
                .get("type_ids_json")
                .and_then(|v| v.as_str())
                .and_then(|s| serde_json::from_str::<Vec<i64>>(s).ok())
                .unwrap_or_default();
            Some(MatchCandidate {
                cid,
                type_ids,
                name_ru: r
                    .get("name_ru")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string(),
                path_ru: r
                    .get("path_ru")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string(),
                score: s,
            })
        })
        .collect();
    out.sort_by(|a, b| {
        b.score
            .partial_cmp(&a.score)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.cid.cmp(&b.cid))
    });
    out.truncate(top_n);
    out
}

/// 直通判定结果。
#[derive(Debug, Clone, PartialEq)]
pub enum DirectDecision {
    /// Top1 达直通阈值 → 直接锁定该候选。
    Pass(MatchCandidate),
    /// 未达阈值 → 交 AI 精排，附 Top N 候选。
    NeedAi(Vec<MatchCandidate>),
}

/// 按直通阈值判定。空候选 → NeedAi(空)。
pub fn direct_decide(top: &[MatchCandidate]) -> DirectDecision {
    if top.is_empty() {
        return DirectDecision::NeedAi(Vec::new());
    }
    let first = &top[0];
    let margin = if top.len() >= 2 {
        first.score - top[1].score
    } else {
        first.score // 仅一个候选，领先视为自身分数
    };
    // 浮点容差：0.90 - 0.80 = 0.099999... 这类边界应视为达标。
    const EPS: f64 = 1e-9;
    if first.score + EPS >= DIRECT_MIN_SCORE && margin + EPS >= DIRECT_MIN_MARGIN {
        DirectDecision::Pass(first.clone())
    } else {
        DirectDecision::NeedAi(top.to_vec())
    }
}
