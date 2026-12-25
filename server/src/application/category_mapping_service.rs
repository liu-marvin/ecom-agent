//! 类目映射服务：根据源类目自动推荐 Ozon 类目，并支持人工修正。
//!
//! P2 新增 [`CategoryMappingService::recommend_contextual`]：上下文化类目推荐
//! （完整商品信息 + 视觉理解 + 本地类目树候选片段 → top 3 candidates），
//! 不改变原 [`CategoryMappingService::recommend`]（7 原 AI 入口行为不变）。
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use serde_json::{json, Value};

use crate::adapter_port::ai_port::{AiPort, TextOptimizeRequest};
use crate::ai::capability::{with_call_context, CallContext};
use crate::ai::error::{AiError, AiResult};
use crate::ai::prompt::{registry, ID_CATEGORY_RECOMMEND_CONTEXTUAL, ID_CATEGORY_RECOMMEND_SOURCE};
use crate::persistence::repositories::category_mapping_repository::{
    CategoryMappingRepository, RusqliteCategoryMappingRepository,
};
use crate::persistence::repositories::ozon_category_catalog_repository::OzonCategoryCatalogRepository;

/// Clone：`ai` 为 Arc 共享，`category_repo` 为 Arc 连接（P3 编排需在 spawn 中 clone）。
#[derive(Clone)]
pub struct CategoryMappingService {
    ai: Arc<dyn AiPort>,
    /// 上下文化类目推荐的类目目录 repository（None 时懒加载 from_global）。
    category_repo: Option<OzonCategoryCatalogRepository>,
}

/// 从 LLM 文本中稳健提取 JSON（容忍 markdown 代码块与前后噪声），失败返回空对象。
fn parse_category_json(text: &str) -> Value {
    let trimmed = text.trim();
    if let Ok(v) = serde_json::from_str::<Value>(trimmed) {
        return v;
    }
    let mut s = trimmed.to_string();
    if s.starts_with("```") {
        if let Some(pos) = s.find('\n') {
            s = s[pos + 1..].to_string();
        }
        if let Some(pos) = s.rfind("```") {
            s = s[..pos].to_string();
        }
    }
    let start = s.find(|c| c == '[' || c == '{');
    let end = s.rfind(|c| c == ']' || c == '}');
    if let (Some(i), Some(j)) = (start, end) {
        if i <= j {
            if let Ok(v) = serde_json::from_str::<Value>(&s[i..=j]) {
                return v;
            }
        }
    }
    json!({})
}

/// 本服务在 `ai_prompt_logs` 里的业务字段名。
const FIELD_CATEGORY_MAPPING: &str = "category_mapping";

/// 从商品信息提取类目候选关键词（P2 · recommend_contextual 候选预筛）。
///
/// 数据源优先级：`category_name` / `name` / `title` / `description`（截断 200 字）。
/// 按空白、逗号、斜杠、顿号拆分，过滤空串与单字符词；中文词保留原样，
/// 俄文/英文词转小写后保留长度 ≥ 2 的词。
///
/// # 中文词补充尾部 n-gram
///
/// 商品名常是「规格前缀 + 商品核心词」拼接（如 "316不锈钢保温杯"），空格分词
/// 只能得到整个 token，`LIKE '%token%'` 匹配不到 name_zh="保温杯" 的行。
/// 因此对每个中文 token（≥4 字符）额外补充**末 3 字符 / 末 4 字符**两个短词
/// （"316不锈钢保温杯" → 补充 "保温杯" / "钢保温杯"），大幅提高候选命中率。
fn extract_keywords(product_info: &Value) -> Vec<String> {
    let mut raw: Vec<String> = Vec::new();
    for key in ["category_name", "name", "title"] {
        if let Some(s) = product_info.get(key).and_then(|v| v.as_str()) {
            raw.push(s.to_string());
        }
    }
    if let Some(desc) = product_info.get("description").and_then(|v| v.as_str()) {
        raw.push(truncate_chars(desc, 200));
    }

    let mut keywords: Vec<String> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for text in raw {
        for part in text
            .split(|c: char| c.is_whitespace() || matches!(c, ',' | '/' | '、' | ';' | '；' | '，'))
        {
            let token = part.trim().to_lowercase();
            let chars = token.chars().count();
            if chars < 2 {
                continue;
            }
            if seen.insert(token.clone()) {
                keywords.push(token.clone());
            }
            // 含中文的 token 补充尾部 n-gram（"316不锈钢保温杯" → 补 "保温杯"/"钢保温杯"；
            // 纯拉丁/数字 token 如 "500ml" 不含中文，不补）。
            if chars >= 4
                && token
                    .chars()
                    .any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c))
            {
                let tail3: String = token.chars().skip(chars - 3).collect();
                let tail4: String = token.chars().skip(chars - 4).collect();
                if seen.insert(tail3.clone()) {
                    keywords.push(tail3);
                }
                if seen.insert(tail4.clone()) {
                    keywords.push(tail4);
                }
            }
        }
    }
    keywords.truncate(20);
    keywords
}

/// 按字符数截断（中英文混排按 Unicode 标量计数）。
fn truncate_chars(s: &str, max: usize) -> String {
    s.chars().take(max).collect()
}

/// 组装类目推荐请求（**P3 收口项 C**）。
///
/// P3 前这里是「system 走 registry、user 在代码里现拼」：
/// `original` 直接塞 `source_category`，于是 `USER_CATEGORY_RECOMMEND_SOURCE`
/// 成了无人消费的死模板——改了它不生效，正是 P2 想消灭的失败模式在 user 侧的复现。
/// 现在两侧一次性从 `render_pair` 取，registry 才真正是单一真相源。
///
/// 抽成独立函数是为了让「发给模型的到底是什么」能被单测直接断言，
/// 而不必先起一个 SQLite。
fn build_recommend_request(source_category: &str) -> crate::ai::AiResult<TextOptimizeRequest> {
    let vars: HashMap<&str, &str> = HashMap::from([("source_category", source_category)]);
    let rendered = registry().render_pair(ID_CATEGORY_RECOMMEND_SOURCE, &vars)?;
    Ok(TextOptimizeRequest {
        original: rendered.user,
        field: FIELD_CATEGORY_MAPPING.to_string(),
        context: json!({}),
        system: Some(rendered.system),
    })
}

impl CategoryMappingService {
    pub fn new(ai: Arc<dyn AiPort>) -> Self {
        Self {
            ai,
            category_repo: None,
        }
    }

    /// 注入类目目录 repository（测试用内存 DB；生产保持默认 None 走 from_global）。
    pub fn with_category_repo(mut self, repo: OzonCategoryCatalogRepository) -> Self {
        self.category_repo = Some(repo);
        self
    }

    /// 取类目目录 repository：注入优先，否则懒加载全局。
    fn category_repo(&self) -> OzonCategoryCatalogRepository {
        self.category_repo
            .clone()
            .unwrap_or_else(OzonCategoryCatalogRepository::from_global)
    }

    /// 根据源类目名推荐 Ozon 类目。
    ///
    /// 1. 先查本地已有映射；若存在且已人工确认，直接返回。
    /// 2. 否则调用 AI 推荐，并持久化到 category_mappings 表。
    pub async fn recommend(&self, source_category: &str) -> Value {
        // 先查已有映射
        if let Ok(Some(mut existing)) =
            RusqliteCategoryMappingRepository::find_by_source(source_category).await
        {
            if existing
                .get("manual_confirmed")
                .and_then(|v| v.as_i64())
                .unwrap_or(0)
                == 1
            {
                // 已人工确认的映射：若缺 type_id，尝试从本地类目树补齐
                // （Ozon 上架要求 description_category_id 与 type_id 同时填写）。
                self.fill_type_id_from_tree(&mut existing);
                let _ = RusqliteCategoryMappingRepository::upsert(&existing).await;
                return json!({"ok": true, "mapping": existing, "source": "manual"});
            }
        }

        // 用 AI 推荐。
        let req = match build_recommend_request(source_category) {
            Ok(r) => r,
            Err(e) => return json!({"ok": false, "error": e.to_string()}),
        };

        // 显式声明本次调用用的是哪条 prompt，L2 埋点据此写 `prompt_id` 列；
        // 不声明的话会被 `AiModule::optimize_text` 补成默认标题 prompt，日志失真。
        let ctx = CallContext::new()
            .with_field(FIELD_CATEGORY_MAPPING)
            .with_prompt_id(ID_CATEGORY_RECOMMEND_SOURCE);
        let result = match with_call_context(ctx, self.ai.optimize_text(req)).await {
            Ok(text) => text,
            Err(e) => return json!({"ok": false, "error": e.to_string()}),
        };
        let parsed = parse_category_json(&result);
        let mut mapping = json!({
            "source_category": source_category,
            "description_category_id": parsed.get("description_category_id").and_then(|v| v.as_i64()).unwrap_or(0),
            "type_id": parsed.get("type_id").and_then(|v| v.as_i64()).unwrap_or(0),
            "confidence": parsed.get("confidence").and_then(|v| v.as_f64()).unwrap_or(0.0),
            "manual_confirmed": false,
        });
        // AI 未返回 type_id（或返回 0）时，从本地类目树兜底补齐
        // （Ozon 上架要求 description_category_id 与 type_id 同时填写）。
        self.fill_type_id_from_tree(&mut mapping);
        let _ = RusqliteCategoryMappingRepository::upsert(&mapping).await;
        json!({"ok": true, "mapping": mapping, "source": "ai"})
    }

    /// 兜底补齐 `type_id`：当 mapping 的 `type_id` 为 0 且 `description_category_id` 有效时，
    /// 从统一类目目录（`ozon_category_catalog`）按 cid 查出对应 `type_id` 并写回。
    ///
    /// 语义与 [`CategoryMappingService::recommend_contextual`] 中 candidates 的 type_id 补齐一致：
    /// 仅当当前 `type_id` 为 0、且目录中存在非 0 的 `type_id` 时才补齐；否则保持原值不动。
    /// 查询失败（类目未同步 / 行不存在）时静默跳过，不影响主流程。
    fn fill_type_id_from_tree(&self, mapping: &mut Value) {
        let desc_id = mapping
            .get("description_category_id")
            .and_then(|v| v.as_i64())
            .unwrap_or(0);
        let current_type_id = mapping.get("type_id").and_then(|v| v.as_i64()).unwrap_or(0);
        // 无有效 description_category_id，或 type_id 已非 0（AI 已提供）→ 不补齐。
        if desc_id <= 0 || current_type_id != 0 {
            return;
        }
        let repo = self.category_repo();
        if let Ok(type_ids) = repo.type_ids_of(desc_id) {
            if let Some(tid) = type_ids.first().copied().filter(|t| *t > 0) {
                mapping["type_id"] = json!(tid);
            }
        }
    }

    /// 上下文化类目推荐：完整商品信息 + 视觉理解 + 本地类目树候选片段 → top 3 candidates。
    ///
    /// 与原 [`CategoryMappingService::recommend`] 的区别：
    /// - 原方法入参是「中文类目名」字符串，只调 `ID_CATEGORY_RECOMMEND_SOURCE`；
    /// - 本方法入参是完整 `product_info` + `vision_json`，调 `ID_CATEGORY_RECOMMEND_CONTEXTUAL`；
    /// - 返回 `{candidates: [...]}`（top 3，按 confidence 降序），而非单个 mapping。
    ///
    /// 流程：① 从 product_info 提取关键词 → ② 用关键词在 `ozon_description_categories`
    /// 表模糊匹配候选（top 20）→ ③ 构造 prompt 输入（候选树片段 + 商品信息）→
    /// ④ 调 TextProvider → ⑤ 解析 JSON 并校验 candidates 的 description_category_id
    /// 必须存在于候选集（防模型编造）→ 返回。
    pub async fn recommend_contextual(
        &self,
        product_info: &Value,
        vision_json: &Value,
    ) -> AiResult<Value> {
        // ① 提取关键词。
        let keywords = extract_keywords(product_info);
        if keywords.is_empty() {
            return Err(AiError::Config(
                "无法从商品信息提取类目关键词（标题/描述/类目均为空）".to_string(),
            ));
        }

        // ② 模糊匹配候选（合并去重，叶子优先，截断 top 20）。
        let repo = self.category_repo();
        let mut candidate_rows: Vec<Value> = Vec::new();
        let mut seen: HashSet<(i64, i64)> = HashSet::new();
        for kw in &keywords {
            let hits = repo
                .search(kw, 20)
                .map_err(|e| AiError::Config(format!("类目候选查询失败: {}", e)))?;
            for hit in hits {
                // 复合主键去重：同一 cid 的不同 type_id 是不同候选行。
                if hit.description_category_id == 0
                    || !seen.insert((hit.description_category_id, hit.type_id))
                {
                    continue;
                }
                candidate_rows.push(json!({
                    "id": hit.description_category_id,
                    "type_id": hit.type_id,
                    "name_zh": hit.name_zh,
                    "name_ru": hit.name_ru,
                    "path_zh": hit.path_zh,
                    "path_ru": hit.path_ru,
                    "is_leaf": hit.is_leaf,
                    "attribute_count": hit.attribute_count,
                }));
                if candidate_rows.len() >= 20 {
                    break;
                }
            }
            if candidate_rows.len() >= 20 {
                break;
            }
        }
        if candidate_rows.is_empty() {
            return Err(AiError::Config(
                "类目目录为空或关键词无匹配候选，请先在设置页同步类目".to_string(),
            ));
        }
        candidate_rows.truncate(20);

        // ③ 构造 prompt 输入。
        let mut product_payload = product_info.clone();
        if !vision_json.is_null()
            && !vision_json
                .as_object()
                .map(|o| o.is_empty())
                .unwrap_or(true)
        {
            product_payload["vision"] = vision_json.clone();
        }
        let product_info_json = product_payload.to_string();
        let candidate_snippets_json = serde_json::to_string(&candidate_rows)
            .map_err(|e| AiError::Config(format!("候选片段序列化失败: {}", e)))?;

        let vars: HashMap<&str, &str> = HashMap::from([
            ("product_info", product_info_json.as_str()),
            ("candidate_snippets", candidate_snippets_json.as_str()),
        ]);
        let rendered = registry().render_pair(ID_CATEGORY_RECOMMEND_CONTEXTUAL, &vars)?;
        let req = TextOptimizeRequest {
            original: rendered.user,
            field: FIELD_CATEGORY_MAPPING.to_string(),
            context: json!({}),
            system: Some(rendered.system),
        };

        // ④ 调 TextProvider（本期先文本通道；视觉联合编排留 P3）。
        let ctx = CallContext::new()
            .with_field(FIELD_CATEGORY_MAPPING)
            .with_prompt_id(ID_CATEGORY_RECOMMEND_CONTEXTUAL);
        let text = match with_call_context(ctx, self.ai.optimize_text(req)).await {
            Ok(t) => t,
            Err(e) => return Err(AiError::Config(e.to_string())),
        };
        let parsed = parse_category_json(&text);

        // ⑤ 校验 candidates：description_category_id 必须在候选集中，防模型编造。
        let candidate_ids: HashSet<i64> = candidate_rows
            .iter()
            .filter_map(|c| c.get("id").and_then(|v| v.as_i64()))
            .collect();
        let mut result_candidates: Vec<Value> = Vec::new();
        if let Some(arr) = parsed.get("candidates").and_then(|v| v.as_array()) {
            for item in arr {
                let cid = item
                    .get("description_category_id")
                    .and_then(|v| v.as_i64())
                    .unwrap_or(0);
                if cid == 0 || !candidate_ids.contains(&cid) {
                    continue; // 编造/缺失 ID 一律丢弃
                }
                // name_zh 优先取模型返回，缺失时从候选行补齐（保证与候选一致）。
                let name_zh = item
                    .get("name_zh")
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string())
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| {
                        candidate_rows
                            .iter()
                            .find(|c| c.get("id").and_then(|v| v.as_i64()) == Some(cid))
                            .and_then(|c| c.get("name_zh").and_then(|v| v.as_str()))
                            .unwrap_or("")
                            .to_string()
                    });
                // type_id 优先取模型返回，但显式为 0 时从候选行补齐（候选无则 0）。
                let type_id = item
                    .get("type_id")
                    .and_then(|v| v.as_i64())
                    .filter(|t| *t > 0)
                    .unwrap_or_else(|| {
                        candidate_rows
                            .iter()
                            .find(|c| c.get("id").and_then(|v| v.as_i64()) == Some(cid))
                            .and_then(|c| c.get("type_id").and_then(|v| v.as_i64()))
                            .unwrap_or(0)
                    });
                let confidence = item
                    .get("confidence")
                    .and_then(|v| v.as_f64())
                    .unwrap_or(0.0);
                result_candidates.push(json!({
                    "description_category_id": cid,
                    "type_id": type_id,
                    "confidence": confidence,
                    "name_zh": name_zh,
                }));
            }
        }

        // 按 confidence 降序，截断 top 3。
        result_candidates.sort_by(|a, b| {
            let ca = a.get("confidence").and_then(|v| v.as_f64()).unwrap_or(0.0);
            let cb = b.get("confidence").and_then(|v| v.as_f64()).unwrap_or(0.0);
            cb.partial_cmp(&ca).unwrap_or(std::cmp::Ordering::Equal)
        });
        result_candidates.truncate(3);

        if result_candidates.is_empty() {
            return Err(AiError::Config(
                "模型未返回任何合法候选类目（全部被候选集校验过滤）".to_string(),
            ));
        }

        Ok(json!({ "candidates": result_candidates }))
    }

    /// 保存（或人工确认）类目映射。
    pub async fn save(mapping: &Value) -> Value {
        let mut m = mapping.clone();
        m["manual_confirmed"] = json!(true);
        match RusqliteCategoryMappingRepository::upsert(&m).await {
            Ok(_) => json!({"ok": true}),
            Err(e) => json!({"ok": false, "error": e.to_string()}),
        }
    }

    /// 列出全部类目映射。
    pub async fn list() -> Value {
        match RusqliteCategoryMappingRepository::list().await {
            Ok(rows) => json!({"ok": true, "items": rows}),
            Err(e) => json!({"ok": false, "error": e.to_string()}),
        }
    }
}

#[cfg(test)]
#[path = "tests_category_mapping_service.rs"]
mod tests_category_mapping_service;
