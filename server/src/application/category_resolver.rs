//! 商品类目 → Ozon `description_category_id` / `type_id` 解析（轨道 B 前置）。
//!
//! # 为什么需要这一层
//!
//! Ozon 上架要求 `description_category_id` + `type_id`，而属性词典
//! （`/v1/description-category/attribute`）也必须带这两个 ID 才能拉。
//! 现状是 `collected_products.ozon_category_id` 全为 0，草稿只能空着等 AI 推荐。
//!
//! # 两套类目 ID 体系，别混
//!
//! - **前台类目 ID**：面包屑链接里的 `?category=8505`，短数字。搜索/导航用，
//!   **不能**当 description_category_id 提交。
//! - **description_category_id**：卖家后台商品描述类目，8～9 位（如 17027949）。
//! - **type_id**：商品类型，属性词典的 key（如 971444483）。
//!
//! 本模块只产出后两者。
//!
//! # ⚠️ 类目表的 `name_ru` 列不可信
//!
//! 实测 `ozon_description_categories` 的 `name_zh` 与 `name_ru` **存在成片错位**：
//! `胶靴↔Туфли`（鞋）、`可调节帽子↔Медицинские защитные очки`（医用护目镜）、
//! `擦鞋机↔Стеклоочиститель`（玻璃清洁器）。推测是某次同步时行偏移。
//!
//! 因此匹配**只用 `name_zh`**。`OzonDescriptionCategoryRepository::search_by_keyword`
//! 会同时匹配俄文列，本模块不直接用它，改为自行按中文名筛选。
//!
//! # 歧义纪律
//!
//! 「电池」这类泛词会命中多个官方类目（AA 充电电池 / 笔记本电池 / 摩托车电池…）。
//! **语义上无法唯一确定** —— 本模块返回 [`ResolveOutcome::Ambiguous`] 交人工选，
//! 绝不猜一个写进去。猜错的类目会把整批属性带偏，比留空危害大。

use serde_json::{json, Value};

/// 类目候选。
#[derive(Debug, Clone, PartialEq)]
pub struct CategoryCandidate {
    pub id: i64,
    pub type_id: i64,
    pub name_zh: String,
    pub path_zh: String,
    pub is_leaf: i32,
    /// 相关度，越高越匹配（见 [`score_match`]）。
    pub score: i32,
}

/// 解析结果。
#[derive(Debug, Clone, PartialEq)]
pub enum ResolveOutcome {
    /// 唯一命中，可直接写入。
    Unique(CategoryCandidate),
    /// 多个候选，需人工选择（按 score 降序）。
    Ambiguous(Vec<CategoryCandidate>),
    /// 无候选。
    NotFound,
}

impl ResolveOutcome {
    /// 是否可直接采用（调用方无需再问用户）。
    pub fn is_unique(&self) -> bool {
        matches!(self, ResolveOutcome::Unique(_))
    }

    /// 取唯一命中项（非 Unique 返回 None）。
    pub fn unique(&self) -> Option<&CategoryCandidate> {
        match self {
            ResolveOutcome::Unique(c) => Some(c),
            _ => None,
        }
    }

    /// 序列化给前端：区分「已确定」与「待选」。
    pub fn to_value(&self) -> Value {
        match self {
            ResolveOutcome::Unique(c) => json!({
                "status": "unique",
                "description_category_id": c.id,
                "type_id": c.type_id,
                "name_zh": c.name_zh,
                "path_zh": c.path_zh,
                "candidates": [c.to_value()],
            }),
            ResolveOutcome::Ambiguous(list) => json!({
                "status": "ambiguous",
                "description_category_id": 0,
                "type_id": 0,
                "candidates": list.iter().map(|c| c.to_value()).collect::<Vec<_>>(),
            }),
            ResolveOutcome::NotFound => json!({
                "status": "not_found",
                "description_category_id": 0,
                "type_id": 0,
                "candidates": [],
            }),
        }
    }
}

impl CategoryCandidate {
    fn to_value(&self) -> Value {
        json!({
            "id": self.id,
            "type_id": self.type_id,
            "name_zh": self.name_zh,
            "path_zh": self.path_zh,
            "is_leaf": self.is_leaf,
            "score": self.score,
        })
    }
}

/// 取类目路径的最后一段（毛子面板形如「电子产品/可充电电池」）。
pub fn leaf_of(category_path: &str) -> String {
    category_path
        .split('/')
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .last()
        .unwrap_or("")
        .to_string()
}

/// 中文名相关度打分。
///
/// 0 分表示不相关（调用方应丢弃）。
///
/// | 情形 | 分 |
/// |------|----|
/// | 完全相等 | 100 |
/// | 官方名以查询词开头 | 80 |
/// | 官方名包含查询词 | 60 |
/// | 查询词包含官方名（查询更具体） | 50 |
fn score_match(query: &str, name_zh: &str) -> i32 {
    let q = query.trim();
    let n = name_zh.trim();
    if q.is_empty() || n.is_empty() {
        return 0;
    }
    if q == n {
        return 100;
    }
    if n.starts_with(q) {
        return 80;
    }
    if n.contains(q) {
        return 60;
    }
    if q.contains(n) {
        return 50;
    }
    0
}

/// 从候选行（DB 原始 JSON）中筛选并排序。
///
/// 只保留 `type_id > 0`（叶子节点，能真正挂商品）；中间节点没有 type_id，
/// 拿去拉属性词典会失败。
pub fn rank(query: &str, rows: &[Value]) -> Vec<CategoryCandidate> {
    let q = leaf_of(query);
    if q.is_empty() {
        return Vec::new();
    }
    let mut out: Vec<CategoryCandidate> = Vec::new();
    for r in rows {
        let type_id = r.get("type_id").and_then(|v| v.as_i64()).unwrap_or(0);
        if type_id <= 0 {
            continue;
        }
        let name_zh = r
            .get("name_zh")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let score = score_match(&q, &name_zh);
        if score == 0 {
            continue;
        }
        out.push(CategoryCandidate {
            id: r.get("id").and_then(|v| v.as_i64()).unwrap_or(0),
            type_id,
            name_zh,
            path_zh: r
                .get("path_zh")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string(),
            is_leaf: r.get("is_leaf").and_then(|v| v.as_i64()).unwrap_or(0) as i32,
            score,
        });
    }
    // 高分优先；同分按名称短的在前（更泛化、更可能是用户想要的）
    out.sort_by(|a, b| {
        b.score
            .cmp(&a.score)
            .then_with(|| a.name_zh.chars().count().cmp(&b.name_zh.chars().count()))
            .then_with(|| a.id.cmp(&b.id))
    });
    out
}

/// 判定解析结果：唯一 → Unique，多个 → Ambiguous，零个 → NotFound。
pub fn decide(mut candidates: Vec<CategoryCandidate>) -> ResolveOutcome {
    // 去掉 0 分项
    candidates.retain(|c| c.score > 0);
    if candidates.is_empty() {
        return ResolveOutcome::NotFound;
    }
    if candidates.len() == 1 {
        return ResolveOutcome::Unique(candidates.remove(0));
    }
    // 多个候选：若最高分显著高于次高（完全相等 vs 包含），视为唯一；
    // 否则交人工选。精确相等(100) 压过一切模糊匹配。
    if candidates[0].score == 100 && candidates[1].score < 100 {
        return ResolveOutcome::Unique(candidates.remove(0));
    }
    ResolveOutcome::Ambiguous(candidates)
}

/// 完整解析：从 DB 原始行到判定结果。
pub fn resolve_from_rows(query: &str, rows: &[Value]) -> ResolveOutcome {
    decide(rank(query, rows))
}

/// 解析输入：优先用深采面包屑（Ozon 官方类目名），回退毛子面板类目名。
///
/// 面包屑形如 `[{title:"中国商品"},{title:"汽车用品"},...,{title:"电机轮胎"}]`，
/// 取最后一级（最深的叶子）。
pub fn pick_query(breadcrumbs: &[Value], category_name: &str) -> String {
    if let Some(last) = breadcrumbs.last() {
        let t = last
            .get("title")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim();
        if !t.is_empty() {
            return t.to_string();
        }
    }
    leaf_of(category_name)
}

#[cfg(test)]
#[path = "tests_category_resolver.rs"]
mod tests_category_resolver;
