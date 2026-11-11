//! 评论洞察服务：基于 enrichment_reviews 生成商品优缺点摘要。
//!
//! 好评/差评统计优先使用 `rating` 字段（5=好评，1/2=差评），缺失时回退到 `bucket`
//! 字段（positive/negative）。优缺点通过 LLM 总结，返回结构化 JSON。

use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::Arc;

use crate::adapter_port::ai_port::{AiError, AiPort, TextOptimizeRequest};
use crate::ai::capability::{with_call_context, CallContext};
use crate::ai::prompt::{registry, ID_REVIEW_SUMMARY};
use crate::persistence::repositories::enrichment_repository::EnrichmentRepository;
use crate::persistence::repositories::review_summary_repository::ReviewSummaryRepository;

pub struct ReviewSummaryService {
    ai: Arc<dyn AiPort>,
}

/// 本服务在 `ai_prompt_logs` 里的业务字段名。
const FIELD_REVIEW_SUMMARY: &str = "review_summary";

/// 组装评论摘要请求（**P3 收口项 C**）。
///
/// P3 前只有 system 走 registry，user 直接把 `joined` 塞进 `original`，
/// 于是 `USER_REVIEW_SUMMARY` 是一份改了不生效的死模板。现在两侧一次性从
/// `render_pair` 取。模板是 `{reviews}`，渲染结果等于 `joined` 原文，
/// 因此发给模型的内容一个字符都没变。
///
/// 抽成独立函数是为了让契约能被单测直接断言，而不必先造一批评论数据入库。
fn build_summary_request(joined: &str) -> crate::ai::AiResult<TextOptimizeRequest> {
    let vars: HashMap<&str, &str> = HashMap::from([("reviews", joined)]);
    let rendered = registry().render_pair(ID_REVIEW_SUMMARY, &vars)?;
    Ok(TextOptimizeRequest {
        original: rendered.user,
        field: FIELD_REVIEW_SUMMARY.to_string(),
        context: json!({}),
        system: Some(rendered.system),
    })
}

impl ReviewSummaryService {
    pub fn new(ai: Arc<dyn AiPort>) -> Self {
        Self { ai }
    }

    /// 便捷构造：从 `app_config_get("llm")` 构建 AI 适配器。
    ///
    /// P1 起统一经 [`crate::ai::AiModule`] 装配，复用进程级单例 `reqwest::Client`。
    pub async fn from_config() -> Self {
        let cfg = crate::app_config_get("llm").await;
        let ai = crate::ai::AiModule::port_from_legacy(&cfg);
        Self::new(ai)
    }

    /// 生成某商品的评论洞察。
    ///
    /// 优先读取数据库缓存；无缓存或 enrichment job 已变更时，再调用 LLM 计算并固化到数据库。
    ///
    /// 返回：
    /// ```json
    /// {
    ///   "ok": true,
    ///   "good_count": 12,
    ///   "bad_count": 3,
    ///   "bad_rate": 0.2,
    ///   "total": 15,
    ///   "pros": ["续航时间长", "包装结实"],
    ///   "cons": ["充电慢", "说明书只有俄语"]
    /// }
    /// ```
    pub async fn summarize(&self, product_id: i64) -> Value {
        // 1. 取最新 job
        let job = match EnrichmentRepository::get_latest_by_product(product_id).await {
            Some(j) => j,
            None => {
                return json!({"ok": true, "good_count": 0, "bad_count": 0, "bad_rate": 0.0, "total": 0, "pros": [], "cons": []})
            }
        };
        let job_id = job.get("id").and_then(|x| x.as_i64()).unwrap_or(0);
        if job_id == 0 {
            return json!({"ok": true, "good_count": 0, "bad_count": 0, "bad_rate": 0.0, "total": 0, "pros": [], "cons": []});
        }

        // 2. 取全部评论（最多 200 条，控制 token 与耗时）
        let reviews_data = EnrichmentRepository::list_reviews(job_id, 1, 200).await;
        let reviews = reviews_data
            .get("reviews")
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default();

        if reviews.is_empty() {
            return json!({"ok": true, "good_count": 0, "bad_count": 0, "bad_rate": 0.0, "total": 0, "pros": [], "cons": []});
        }

        // 3. 统计好评/差评
        let (good, bad) = reviews.iter().fold((0, 0), |(g, b), r| {
            let rating = r.get("rating").and_then(|x| x.as_i64()).unwrap_or(0);
            let bucket = r.get("bucket").and_then(|x| x.as_str()).unwrap_or("");
            let is_good = rating == 5 || bucket == "positive";
            let is_bad = rating == 1 || rating == 2 || bucket == "negative";
            if is_good {
                (g + 1, b)
            } else if is_bad {
                (g, b + 1)
            } else {
                (g, b)
            }
        });
        let total = good + bad;
        let bad_rate = if total > 0 {
            (bad as f64) / (total as f64)
        } else {
            0.0
        };

        // 4. 缓存命中检查：同一 product + 同一 job + 有评论数据则直接返回缓存
        if let Some(cached) = ReviewSummaryRepository::get_by_product(product_id).await {
            let cached_job_id = cached.get("job_id").and_then(|x| x.as_i64()).unwrap_or(0);
            let cached_total = cached.get("total").and_then(|x| x.as_i64()).unwrap_or(0);
            if cached_job_id == job_id && cached_total == total && total > 0 {
                return cached;
            }
        }

        // 5. 构建 LLM 提示词
        let sample_reviews: Vec<String> = reviews
            .iter()
            .filter_map(|r| {
                r.get("content")
                    .and_then(|x| x.as_str())
                    .map(|s| s.trim().to_string())
            })
            .filter(|s| !s.is_empty())
            .take(80)
            .collect();

        if sample_reviews.is_empty() {
            let result = json!({
                "ok": true,
                "good_count": good,
                "bad_count": bad,
                "bad_rate": bad_rate,
                "total": total,
                "pros": [],
                "cons": []
            });
            ReviewSummaryRepository::save(product_id, job_id, good, bad, bad_rate, total, &[], &[])
                .await;
            return result;
        }

        let joined = sample_reviews.join("\n---\n");
        let req = match build_summary_request(&joined) {
            Ok(r) => r,
            Err(e) => {
                // 渲染失败等价于「这次 LLM 调用失败」：统计字段照常落库，pros/cons 留空。
                ReviewSummaryRepository::save(
                    product_id,
                    job_id,
                    good,
                    bad,
                    bad_rate,
                    total,
                    &[],
                    &[],
                )
                .await;
                return json!({
                    "ok": false,
                    "error": e.to_string(),
                    "good_count": good,
                    "bad_count": bad,
                    "bad_rate": bad_rate,
                    "total": total,
                    "pros": [],
                    "cons": []
                });
            }
        };

        // 埋点上下文：product_id + prompt_id 一并带下去，L2 自动写 ai_prompt_logs。
        // P3 前评论摘要这条链路**完全没有埋点**（7 个入口漏埋的 4 个之一）。
        let ctx = CallContext::new()
            .with_product_id(product_id)
            .with_field(FIELD_REVIEW_SUMMARY)
            .with_prompt_id(ID_REVIEW_SUMMARY);
        let (pros, cons, error) = match with_call_context(ctx, self.extract_summary(req)).await {
            Ok((p, c)) => (p, c, "".to_string()),
            Err(e) => (vec![], vec![], e.to_string()),
        };

        // 6. 固化到数据库（无论 LLM 是否成功都保存统计字段，LLM 失败时 pros/cons 为空）
        ReviewSummaryRepository::save(product_id, job_id, good, bad, bad_rate, total, &pros, &cons)
            .await;

        if error.is_empty() {
            json!({
                "ok": true,
                "good_count": good,
                "bad_count": bad,
                "bad_rate": bad_rate,
                "total": total,
                "pros": pros,
                "cons": cons
            })
        } else {
            json!({
                "ok": false,
                "error": error,
                "good_count": good,
                "bad_count": bad,
                "bad_rate": bad_rate,
                "total": total,
                "pros": [],
                "cons": []
            })
        }
    }

    /// 调用 LLM 并解析 JSON 摘要。
    async fn extract_summary(
        &self,
        req: TextOptimizeRequest,
    ) -> Result<(Vec<String>, Vec<String>), AiError> {
        let text = self.ai.optimize_text(req).await?;
        // 尝试从文本中提取 JSON（适配可能包裹在 markdown 代码块的情况）
        let json_str = Self::extract_json(&text);
        let parsed: Value = serde_json::from_str(&json_str)
            .map_err(|e| AiError::RequestFailed(format!("JSON 解析失败: {}", e)))?;

        let pros = parsed
            .get("pros")
            .and_then(|v| v.as_array())
            .map(|a| {
                a.iter()
                    .filter_map(|x| x.as_str().map(|s| s.trim().to_string()))
                    .filter(|s| !s.is_empty())
                    .collect()
            })
            .unwrap_or_default();
        let cons = parsed
            .get("cons")
            .and_then(|v| v.as_array())
            .map(|a| {
                a.iter()
                    .filter_map(|x| x.as_str().map(|s| s.trim().to_string()))
                    .filter(|s| !s.is_empty())
                    .collect()
            })
            .unwrap_or_default();

        Ok((pros, cons))
    }

    /// 从可能包含 markdown 代码块的文本中提取 JSON 片段。
    fn extract_json(text: &str) -> String {
        let trimmed = text.trim();
        // 如果整个文本就是 JSON
        if trimmed.starts_with('{') && trimmed.ends_with('}') {
            return trimmed.to_string();
        }
        // 尝试提取 ```json ... ``` 或 ``` ... ``` 中的内容
        if let Some(start) = trimmed.find("```") {
            let after = &trimmed[start + 3..];
            let code = if after.starts_with("json") {
                &after[4..]
            } else {
                after
            };
            if let Some(end) = code.find("```") {
                return code[..end].trim().to_string();
            }
        }
        // 兜底：尝试找第一个 { 和最后一个 }
        if let Some(start) = trimmed.find('{') {
            if let Some(end) = trimmed.rfind('}') {
                if end > start {
                    return trimmed[start..=end].to_string();
                }
            }
        }
        trimmed.to_string()
    }
}

#[cfg(test)]
#[path = "tests_review_summary_service.rs"]
mod tests_review_summary_service;
