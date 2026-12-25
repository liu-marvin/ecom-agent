//! 俄语类目名 → cid/type_id 映射服务（Q1-A：词干召回 + 直通/AI 精排 + 缓存）。
//!
//! 类目候选来自统一表 `ozon_category_catalog`（[`OzonCategoryCatalogRepository::all_for_match`]），
//! 匹配缓存仍写 `ozon_category_match_cache`。
//!
//! 采集商品的俄语类目名/面包屑经 `category_name_matcher` 召回 Top15：
//! - Top1 ≥ 0.90 且领先 Top2 ≥ 0.10 → 直通；
//! - 否则用 `ID_CATEGORY_MATCH_RU` 让 AI 从候选中精排（防编造 cid/type_id）；
//! - 结果回写 `ozon_category_match_cache`。
//!
//! # 缓存命中条件（修复）
//!
//! 旧实现命中条件是 `manual_confirmed == 1 || cid 非空`，导致 AI 精排出的**错误结果**
//! 一旦写入就永久固化（实测缓存里躺着 `cid=75971892, score=0.64, method=ai`）。
//! 现在只有 `manual_confirmed == 1`（人工确认）才直通，AI 结果每次重新召回。
//!
//! # 低分保护
//!
//! AI 精排结果的分数低于 [`AI_MIN_SCORE`] 时标 `need_manual`，前端展示「待核对」
//! 而非绿色可信徽标——候选集里压根没有正确类目时，AI 只能硬挑一个。

use std::collections::HashMap;
use std::sync::Arc;

use serde_json::{json, Value};

use crate::adapter_port::ai_port::{AiPort, TextOptimizeRequest};
use crate::ai::capability::{with_call_context, CallContext};
use crate::ai::error::{AiError, AiResult};
use crate::ai::prompt::{registry, ID_CATEGORY_MATCH_RU};
use crate::application::category_name_matcher::{
    direct_decide, normalize_ru, recall_top, stem_path, stem_ru, DirectDecision, MatchCandidate,
    DIRECT_MIN_MARGIN, DIRECT_MIN_SCORE,
};
use crate::persistence::repositories::ozon_category_catalog_repository::OzonCategoryCatalogRepository;
use crate::persistence::repositories::ozon_category_repository::OzonCategoryRepository;

#[cfg(test)]
#[path = "tests_category_name_mapping_service.rs"]
mod tests_category_name_mapping_service;

const FIELD: &str = "category_match_ru";

/// AI 精排结果的最低可信分。低于此值标 `need_manual` 交人工核对。
///
/// 直通阈值是 0.90（[`DIRECT_MIN_SCORE`]），AI 精排的候选本就低于直通线；
/// 这里取 0.75 作为「AI 挑得还算靠谱」的下限，低于它说明候选集里没有像样的类目。
pub const AI_MIN_SCORE: f64 = 0.75;

/// 查询输入。leaf_name/full_path 必须是俄语原文（来自面包屑/PDP）。
#[derive(Debug, Clone)]
pub struct CategoryQuery {
    pub site_id: String,
    pub leaf_name: String,
    pub full_path: String,
    pub product_info: Value,
}

impl CategoryQuery {
    /// 缓存 key：规范化末级名 + '|' + 规范化全路径（截断 400 字符）。
    pub fn query_norm(&self) -> String {
        let leaf = normalize_ru(&self.leaf_name);
        let path = normalize_ru(&self.full_path);
        let mut s = format!("{leaf}|{path}");
        if s.chars().count() > 400 {
            s = s.chars().take(400).collect();
        }
        s
    }
}

#[derive(Clone)]
pub struct CategoryNameMappingService {
    ai: Option<Arc<dyn AiPort>>,
    /// 匹配缓存（`ozon_category_match_cache`）。
    repo: OzonCategoryRepository,
    /// 类目候选来源（统一表 `ozon_category_catalog`）；`None` 时懒加载全局。
    ///
    /// 必须懒加载：构造函数里就 `from_global()` 会初始化全局 DB，
    /// 破坏单测的 `DATA_DIR` 隔离（实测导致 8 个既有测试 PoisonError）。
    catalog: Option<OzonCategoryCatalogRepository>,
}

impl CategoryNameMappingService {
    pub fn new(ai: Arc<dyn AiPort>, repo: OzonCategoryRepository) -> Self {
        Self {
            ai: Some(ai),
            repo,
            catalog: None,
        }
    }

    /// 注入类目目录 repository（测试用内存库）。
    pub fn with_catalog(mut self, catalog: OzonCategoryCatalogRepository) -> Self {
        self.catalog = Some(catalog);
        self
    }

    /// 仅人工确认场景构造（confirm 不调 AI）。
    pub fn with_repo(repo: OzonCategoryRepository) -> Self {
        Self {
            ai: None,
            repo,
            catalog: None,
        }
    }

    /// 取类目目录 repository：注入优先，否则懒加载全局。
    fn catalog(&self) -> OzonCategoryCatalogRepository {
        self.catalog
            .clone()
            .unwrap_or_else(OzonCategoryCatalogRepository::from_global)
    }

    /// 主入口：查缓存 → 召回 → 直通/AI 精排 → type_id 拆分 → 回写缓存。
    pub async fn match_and_cache(&self, q: &CategoryQuery) -> AiResult<Value> {
        let key = q.query_norm();

        // ① 查缓存：**仅人工确认才直通**。
        //    旧实现 `manual_confirmed==1 || cid 非空` 会让 AI 的错误结果永久固化。
        if let Some(c) = self
            .repo
            .cache_get(&key)
            .map_err(|e| AiError::Config(format!("查匹配缓存失败: {e}")))?
        {
            if c.get("manual_confirmed")
                .and_then(|v| v.as_i64())
                .unwrap_or(0)
                == 1
            {
                return Ok(self.cache_hit_value(&c));
            }
        }

        // ② 召回 Top15（候选来自统一类目目录）
        if q.leaf_name.trim().is_empty() {
            return Err(AiError::Config("采集类目名为空，无法匹配".to_string()));
        }
        let rows = self
            .catalog()
            .all_for_match()
            .map_err(|e| AiError::Config(format!("读取类目目录失败: {e}")))?;
        if rows.is_empty() {
            return Err(AiError::Config(
                "类目目录为空，请先在设置页同步类目".to_string(),
            ));
        }
        let leaf_stem = stem_ru(&normalize_ru(&q.leaf_name));
        let path_stem = stem_path(&q.full_path);
        let top = recall_top(&leaf_stem, &path_stem, &rows, 15);
        if top.is_empty() {
            return Err(AiError::Config("俄语类名无匹配候选".to_string()));
        }

        // ③ 直通 / AI 精排
        let (chosen, ai_type, method, score, candidates_json) = match direct_decide(&top) {
            DirectDecision::Pass(c) => (
                c.clone(),
                None,
                "direct",
                c.score,
                serde_json::to_string(&top).unwrap_or_else(|_| "[]".to_string()),
            ),
            DirectDecision::NeedAi(cands) => {
                // AI 精排失败（鉴权 401 / 网络 / 额度）或无 AI 配置时，降级到本地 Top1，
                // 标注 need_manual 交人工确认——AI 只是精排增强，不能让整个匹配中断。
                let (chosen, ai_type, mut method) = match self.ai.as_ref() {
                    Some(_) => match self.ai_pick(&cands, q).await {
                        Ok((c, t)) => (c, t, "ai"),
                        Err(e) => {
                            log::warn!("[category_match_ru] AI 精排失败，降级本地 Top1: {e}");
                            (cands[0].clone(), None, "need_manual")
                        }
                    },
                    None => (cands[0].clone(), None, "need_manual"),
                };
                // 低分保护：候选集里压根没有像样的类目时，AI 只能硬挑一个。
                // 标 need_manual 让前端展示「待核对」，而非绿色可信徽标。
                if method == "ai" && chosen.score < AI_MIN_SCORE {
                    log::warn!(
                        "[category_match_ru] AI 精排分数过低（{:.3} < {:.3}），降级 need_manual: cid={}",
                        chosen.score,
                        AI_MIN_SCORE,
                        chosen.cid
                    );
                    method = "need_manual";
                }
                let score = chosen.score;
                (
                    chosen,
                    ai_type,
                    method,
                    score,
                    serde_json::to_string(&cands).unwrap_or_else(|_| "[]".to_string()),
                )
            }
        };

        // ④ type_id 拆分：必须来自候选 type_ids
        let type_id = self.resolve_type_id(&chosen, ai_type);
        let cid = chosen.cid.clone();

        // ⑤ 回写缓存
        self.repo
            .cache_put(
                &key,
                &q.site_id,
                &q.leaf_name,
                &q.full_path,
                &cid,
                &type_id.to_string(),
                score,
                method,
                &candidates_json,
                0,
            )
            .map_err(|e| AiError::Config(format!("回写匹配缓存失败: {e}")))?;

        Ok(json!({
            "ok": true,
            "cid": cid,
            "type_id": type_id,
            // 该 cid 下的全部 type_id：一个 cid 可挂多个 type_id（实测 693 个），
            // 前端据此决定是否需要二次选择，避免盲取 first。
            "type_ids": chosen.type_ids,
            "name_ru": chosen.name_ru,
            "path_ru": chosen.path_ru,
            "score": score,
            "method": method,
            "cached": false,
        }))
    }

    /// 人工确认：把指定 cid/type_id 写入缓存并标记 manual_confirmed=1（后续直通）。
    pub fn confirm(&self, q: &CategoryQuery, cid: &str, type_id: i64) -> AiResult<Value> {
        let key = q.query_norm();
        self.repo
            .cache_put(
                &key,
                &q.site_id,
                &q.leaf_name,
                &q.full_path,
                cid,
                &type_id.to_string(),
                1.0,
                "manual",
                "[]",
                1,
            )
            .map_err(|e| AiError::Config(format!("保存人工确认失败: {e}")))?;
        Ok(json!({"ok": true, "cid": cid, "type_id": type_id, "method": "manual"}))
    }

    fn cache_hit_value(&self, c: &Value) -> Value {
        json!({
            "ok": true,
            "cid": c.get("cid").and_then(|v| v.as_str()).unwrap_or(""),
            "type_id": c.get("type_id").and_then(|v| v.as_str()).unwrap_or("0"),
            "score": c.get("score").and_then(|v| v.as_f64()).unwrap_or(0.0),
            "method": c.get("method").and_then(|v| v.as_str()).unwrap_or("cache"),
            "cached": true,
        })
    }

    /// 查该 cid 在类目目录里的全部 type_id（供缓存命中时补齐 `type_ids`）。
    pub fn type_ids_of(&self, cid: &str) -> Vec<i64> {
        cid.parse::<i64>()
            .ok()
            .and_then(|id| self.catalog().type_ids_of(id).ok())
            .unwrap_or_default()
    }

    /// AI 精排：从候选中选一个。返回 (候选, AI 建议的 type_id)；编造的 cid 一律回退 Top1。
    async fn ai_pick(
        &self,
        cands: &[MatchCandidate],
        q: &CategoryQuery,
    ) -> AiResult<(MatchCandidate, Option<i64>)> {
        let snippets: Vec<Value> = cands
            .iter()
            .map(|c| {
                json!({
                    "cid": c.cid,
                    "type_ids": c.type_ids,
                    "name_ru": c.name_ru,
                    "path_ru": c.path_ru,
                    "score": c.score,
                })
            })
            .collect();
        let snippets_json = serde_json::to_string(&snippets)
            .map_err(|e| AiError::Config(format!("候选序列化失败: {e}")))?;
        let product_json = q.product_info.to_string();
        let vars: HashMap<&str, &str> = HashMap::from([
            ("product_info", product_json.as_str()),
            ("candidate_snippets", snippets_json.as_str()),
        ]);
        let rendered = registry().render_pair(ID_CATEGORY_MATCH_RU, &vars)?;
        let req = TextOptimizeRequest {
            original: rendered.user,
            field: FIELD.to_string(),
            context: json!({}),
            system: Some(rendered.system),
        };
        let ctx = CallContext::new()
            .with_field(FIELD)
            .with_prompt_id(ID_CATEGORY_MATCH_RU);
        let ai = self
            .ai
            .as_ref()
            .ok_or_else(|| AiError::Config("AI 精排未配置".to_string()))?;
        let text = with_call_context(ctx, ai.optimize_text(req))
            .await
            .map_err(|e| AiError::Config(e.to_string()))?;

        // 解析 output（去 markdown fence）
        let cleaned = strip_json_fence(&text);
        let parsed: Value = serde_json::from_str(cleaned).unwrap_or_else(|_| json!({}));
        let cid_out = parsed.get("cid").and_then(|v| v.as_str()).unwrap_or("");
        let type_out = parsed.get("type_id").and_then(|v| v.as_i64()).unwrap_or(0);

        if let Some(found) = cands.iter().find(|c| c.cid == cid_out) {
            let valid_type = if type_out > 0 && found.type_ids.contains(&type_out) {
                Some(type_out)
            } else {
                None
            };
            return Ok((found.clone(), valid_type));
        }
        // 编造/缺失 → 回退 Top1（不猜测候选外 ID）
        Ok((cands[0].clone(), None))
    }

    /// type_id 解析：优先 ai_type（须在候选 type_ids 内），否则取候选首个。
    fn resolve_type_id(&self, c: &MatchCandidate, ai_type: Option<i64>) -> i64 {
        if let Some(t) = ai_type {
            if t > 0 && c.type_ids.contains(&t) {
                return t;
            }
        }
        c.type_ids.first().copied().unwrap_or(0)
    }
}

fn strip_json_fence(s: &str) -> &str {
    let t = s.trim();
    if let Some(rest) = t.strip_prefix("```json") {
        return rest.strip_suffix("```").unwrap_or(rest).trim();
    }
    if let Some(rest) = t.strip_prefix("```") {
        return rest.strip_suffix("```").unwrap_or(rest).trim();
    }
    t
}

// 模块级阈值重导出，便于测试/调用方核对（与 matcher 同源，避免两处漂移）。
pub const DIRECT_MIN_SCORE_REEXPORT: f64 = DIRECT_MIN_SCORE;
pub const DIRECT_MIN_MARGIN_REEXPORT: f64 = DIRECT_MIN_MARGIN;
