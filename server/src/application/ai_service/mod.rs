//! AI 应用服务：文本优化与图片处理。
use std::sync::Arc;
use std::time::Instant;

use serde_json::{json, Value};

use crate::adapter_port::ai_port::{AiPort, TextOptimizeRequest};
use crate::adapter_port::image_host_port::ImageHostPort;
use crate::ai::capability::{count_outcome, limit_for, run_batch};
use crate::ai::config::Capability;
use crate::persistence::repositories::ai_prompt_log_repository::{
    AiPromptLogRepository, RusqliteAiPromptLogRepository,
};

mod edit_inner;

/// 批量改图的并发上限。
///
/// 取 2 与 `Capability::Image.default_concurrency()` 一致：图像接口单价高、
/// 限流严，且 P2 起图像通道**零重试**，并发开大只会把失败量放大。
/// 注意 [`limit_for`] 是进程级 `OnceLock`——若 `AiModule` 已按配置定容，
/// 这里传入的值会被忽略，批量与单张共用同一把闸。
const IMAGE_BATCH_CONCURRENCY: usize = 2;

/// AI 应用服务。封装文本优化、图片生成，并记录调用日志。
pub struct AiService {
    ai: Arc<dyn AiPort>,
    image_host: Arc<dyn ImageHostPort>,
    ai_config: Value,
}

impl AiService {
    pub fn new(ai: Arc<dyn AiPort>, image_host: Arc<dyn ImageHostPort>, ai_config: Value) -> Self {
        Self {
            ai,
            image_host,
            ai_config,
        }
    }

    /// 优化标题/描述/要点（使用供应商默认 system 提示）。
    pub async fn optimize_text(&self, product_id: i64, field: &str, context: &Value) -> Value {
        self.optimize_text_with_system(product_id, field, context, None)
            .await
    }

    /// 优化标题/描述/要点，可自定义 system 提示。
    ///
    /// `system = None` 时行为与 [`Self::optimize_text`] 完全一致（由 provider 按
    /// 供应商填入默认提示）。P1 新增该重载，供旧路由 `/api/llm/optimize` 转发时
    /// 沿用其原有的「只返回 JSON `{title, desc}`」约定，避免改动前端。
    pub async fn optimize_text_with_system(
        &self,
        product_id: i64,
        field: &str,
        context: &Value,
        system: Option<String>,
    ) -> Value {
        let start = Instant::now();
        let original = context
            .get("original")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let req = TextOptimizeRequest {
            original: original.clone(),
            field: field.to_string(),
            context: context.clone(),
            system,
        };
        let result = self.ai.optimize_text(req).await;
        let duration = start.elapsed().as_millis() as i64;

        let provider = self
            .ai_config
            .get("provider")
            .and_then(|v| v.as_str())
            .unwrap_or("unknown")
            .to_string();
        let model = self
            .ai_config
            .get("text_model")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();

        let (status, text, error) = match result {
            Ok(t) => ("success", t, "".to_string()),
            Err(e) => ("error", "".to_string(), e.to_string()),
        };
        let log = json!({
            "product_id": product_id,
            "field": field,
            "provider": provider,
            "model": model,
            "request_prompt": format!("{}\n{}", original, context),
            "response_text": text,
            "duration_ms": duration,
            "status": status,
            "error": error,
        });
        let _ = RusqliteAiPromptLogRepository::insert(&log).await;
        if status == "success" {
            json!({"ok": true, "result": text})
        } else {
            json!({"ok": false, "error": error})
        }
    }

    /// 图片处理：生成/翻译/替换，并把结果上传到图床。
    ///
    /// 对外形态与 P1–P3 逐字一致：成功 `{"ok":true,"urls":[...]}`，
    /// 失败 `{"ok":false,"error":"<原文案>"}`。P4 仅把实现下沉到
    /// [`Self::edit_image_inner`] 以便被批量入口复用，**错误文案零变化**
    /// （`AiError::{Config,ImageHost}::message()` 都是原样返回内部字符串）。
    pub async fn edit_image(&self, product_id: i64, body: &Value) -> Value {
        match self.edit_image_inner(product_id, body).await {
            Ok(urls) => json!({"ok": true, "urls": urls}),
            Err(e) => json!({"ok": false, "error": e.message()}),
        }
    }

    /// **P4 批量改图**：在图像通道闸门下并发处理多条改图请求，允许部分成功。
    ///
    /// - 并发度取进程级图像信号量（默认容量 2，见 `Capability::default_concurrency`），
    ///   与单张入口**共享同一把闸**——批量不会挤占掉单张请求的额度上限。
    /// - 逐条独立成败：任意一条失败只影响该条目的 `ok/code/error`，其余照常返回。
    /// - 结果按输入下标升序返回（由 [`run_batch`] 保证「等长 + 有序」）。
    ///
    /// 入参 `items` 中每个元素的字段与单张入口 `/api/ai/image/edit` 完全一致
    /// （`mode`/`prompt`/`image_urls`/`reference_image_urls`/`count`/`product_id`）。
    pub async fn edit_image_batch(self: Arc<Self>, items: Vec<Value>) -> Value {
        let total = items.len();
        if total == 0 {
            return json!({
                "ok": true,
                "total": 0,
                "succeeded": 0,
                "failed": 0,
                "results": [],
            });
        }

        let sem = limit_for(Capability::Image, IMAGE_BATCH_CONCURRENCY);
        let outcomes = run_batch(sem, items, move |_index, item: Value| {
            let service = self.clone();
            async move {
                let product_id = item.get("product_id").and_then(|v| v.as_i64()).unwrap_or(0);
                service
                    .edit_image_inner(product_id, &item)
                    .await
                    .map(|urls| (product_id, urls))
            }
        })
        .await;

        let (succeeded, failed) = count_outcome(&outcomes);
        let results: Vec<Value> = outcomes
            .into_iter()
            .map(|item| match item.result {
                Ok((product_id, urls)) => json!({
                    "index": item.index,
                    "product_id": product_id,
                    "ok": true,
                    "urls": urls,
                }),
                Err(e) => json!({
                    "index": item.index,
                    "ok": false,
                    "code": e.code(),
                    "error": e.message(),
                }),
            })
            .collect();

        json!({
            // 与其它批量入口一致：只要请求本身被受理即 ok=true，
            // 单条成败看 results[i].ok（部分成功语义）。
            "ok": true,
            "total": total,
            "succeeded": succeeded,
            "failed": failed,
            "results": results,
        })
    }

    async fn download_and_upload(&self, url: &str) -> Result<String, String> {
        let client = crate::egress::direct_builder()
            .timeout(std::time::Duration::from_secs(30))
            .build()
            .map_err(|e| e.to_string())?;
        let bytes = client
            .get(url)
            .send()
            .await
            .map_err(|e| e.to_string())?
            .bytes()
            .await
            .map_err(|e| e.to_string())?
            .to_vec();
        if bytes.len() > 10 * 1024 * 1024 {
            return Err("image too large".to_string());
        }
        self.image_host
            .upload_image(bytes, "ai_generated.jpg")
            .await
            .map_err(|e| e.to_string())
    }
}
