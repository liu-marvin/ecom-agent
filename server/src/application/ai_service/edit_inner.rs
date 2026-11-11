//! `AiService` 的单张图片处理真实实现（从主模块拆出，降低单文件体积）。
//!
//! `edit_image_inner` 是 `impl AiService` 的固有方法（跨文件拆分），由 `edit_image` /
//! `edit_image_batch` 委托调用；其调用 `self.ai.edit_image` / `self.image_host.upload_image`
//! 所需的 trait 在本文件显式引入，保持主模块 import 面不变。

use std::time::Instant;

use serde_json::{json, Value};

use crate::adapter_port::ai_port::ImageEditRequest;
use crate::ai::error::AiError as CoreAiError;
use crate::persistence::repositories::ai_prompt_log_repository::{
    AiPromptLogRepository, RusqliteAiPromptLogRepository,
};

use super::AiService;

impl AiService {
    /// 单张图片处理的真实实现：调 provider → 下载 → 上传图床 → 落调用日志。
    ///
    /// 返回核心 [`CoreAiError`] 而非 [`crate::adapter_port::ai_port::AiError`]，
    /// 好处是批量入口可以拿到稳定 `code`（`IMAGE_HOST` / `CONFIG`）做分支。
    /// `message()` 与改造前 `e.to_string()` / 图床原始错误串**完全相同**。
    pub(crate) async fn edit_image_inner(
        &self,
        product_id: i64,
        body: &Value,
    ) -> Result<Vec<String>, CoreAiError> {
        let start = Instant::now();
        let mode = body
            .get("mode")
            .and_then(|v| v.as_str())
            .unwrap_or("generate")
            .to_string();
        let image_urls: Vec<String> = body
            .get("image_urls")
            .and_then(|v| v.as_array())
            .map(|a| {
                a.iter()
                    .filter_map(|x| x.as_str().map(|s| s.to_string()))
                    .collect()
            })
            .unwrap_or_default();
        let reference_urls: Vec<String> = body
            .get("reference_image_urls")
            .and_then(|v| v.as_array())
            .map(|a| {
                a.iter()
                    .filter_map(|x| x.as_str().map(|s| s.to_string()))
                    .collect()
            })
            .unwrap_or_default();
        let prompt = body
            .get("prompt")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let count = body.get("count").and_then(|v| v.as_u64()).unwrap_or(1) as usize;

        let req = ImageEditRequest {
            mode,
            image_urls,
            reference_image_urls: reference_urls,
            prompt: prompt.clone(),
            count,
        };
        let result = self.ai.edit_image(req).await;
        let duration = start.elapsed().as_millis() as i64;

        let provider = self
            .ai_config
            .get("provider")
            .and_then(|v| v.as_str())
            .unwrap_or("unknown")
            .to_string();
        let model = self
            .ai_config
            .get("image_model")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();

        let mut status = "error";
        let mut uploaded: Vec<String> = vec![];
        let mut error = "".to_string();
        // 分类保留：图床失败 vs 上游调用失败，两者的用户文案不同也不该混淆。
        let mut host_failed = false;
        match result {
            Ok(urls) => {
                for url in urls {
                    match self.download_and_upload(&url).await {
                        Ok(u) => uploaded.push(u),
                        Err(e) => {
                            error = e;
                            host_failed = true;
                            break;
                        }
                    }
                }
                if error.is_empty() {
                    status = "success";
                }
            }
            Err(e) => error = e.to_string(),
        };

        let log = json!({
            "product_id": product_id,
            "field": "image",
            "provider": provider,
            "model": model,
            "request_prompt": prompt,
            "response_image_urls": uploaded,
            "duration_ms": duration,
            "status": status,
            "error": error,
        });
        let _ = RusqliteAiPromptLogRepository::insert(&log).await;
        if status == "success" {
            Ok(uploaded)
        } else if host_failed {
            Err(CoreAiError::ImageHost(error))
        } else {
            Err(CoreAiError::Config(error))
        }
    }
}
