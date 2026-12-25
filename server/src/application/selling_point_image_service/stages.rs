//! 卖点图三段链的阶段实现（[`SellingPointImageService`] 的固有 impl 分布在此）。

use std::collections::HashMap;

use crate::ai::capability::{with_call_context, CallContext};
use crate::ai::error::{AiError, AiResult};
use crate::ai::prompt::{
    registry, ID_SELLING_POINT_GEN, ID_SELLING_POINT_REASON, ID_SELLING_POINT_VISION, VAR_CATEGORY,
    VAR_IMAGE_PROMPT, VAR_NAME, VAR_NEGATIVE_PROMPT, VAR_NOTES, VAR_VISION_JSON,
};
use crate::ai::provider::{ChatMessage, ChatRequest, ImageGenRequest, VisionRequest};
use serde_json::Value;

use super::selling_point_models::{parse_json_object, SellingPointRequest};
use super::SellingPointImageService;

/// 三段在 `ai_prompt_logs.field` 里的业务字段名。
const FIELD_VISION: &str = "selling_point_vision";
const FIELD_REASON: &str = "selling_point_reason";
const FIELD_IMAGE: &str = "selling_point_image";

/// 第 ② 段没给 `negative_prompt` 时的兜底值。
const DEFAULT_NEGATIVE_PROMPT: &str =
    "text, watermark, logo, blurry, distorted proportions, extra limbs";

impl SellingPointImageService {
    /// 第 ① 段实现（不查 flag，供链路内部复用，亦供 `analyze_image` 调用）。
    pub(crate) async fn stage_vision(
        &self,
        req: &SellingPointRequest,
        trace_id: &str,
    ) -> AiResult<Value> {
        let vars: HashMap<&str, &str> = HashMap::from([
            (VAR_NAME, req.product_name.as_str()),
            (VAR_CATEGORY, req.category.as_str()),
            (VAR_NOTES, req.notes.as_str()),
        ]);
        let rendered = registry().render_pair(ID_SELLING_POINT_VISION, &vars)?;

        let vision_req = VisionRequest {
            system: Some(rendered.system),
            prompt: rendered.user,
            image_urls: req.reference_image_urls.clone(),
            temperature: 0.1,
            json_object: true,
        };

        let ctx = CallContext::new()
            .with_trace_id(trace_id)
            .with_product_id(req.product_id)
            .with_field(FIELD_VISION)
            .with_prompt_id(ID_SELLING_POINT_VISION);

        let resp = with_call_context(ctx, self.vision.analyze(vision_req)).await?;
        parse_json_object(&resp.content, "vision")
    }

    /// 第 ② 段实现（不查 flag，供链路内部复用）。
    pub(crate) async fn stage_reason(
        &self,
        req: &SellingPointRequest,
        vision_json: &Value,
        trace_id: &str,
    ) -> AiResult<Value> {
        let vision_text = serde_json::to_string(vision_json).unwrap_or_else(|_| "{}".to_string());
        let vars: HashMap<&str, &str> = HashMap::from([
            (VAR_NAME, req.product_name.as_str()),
            (VAR_CATEGORY, req.category.as_str()),
            (VAR_VISION_JSON, vision_text.as_str()),
        ]);
        let rendered = registry().render_pair(ID_SELLING_POINT_REASON, &vars)?;

        let chat = ChatRequest::new(vec![
            ChatMessage::system(rendered.system),
            ChatMessage::user(rendered.user),
        ])
        .with_temperature(rendered.temperature.unwrap_or(0.4))
        .with_json_object(true);

        let ctx = CallContext::new()
            .with_trace_id(trace_id)
            .with_product_id(req.product_id)
            .with_field(FIELD_REASON)
            .with_prompt_id(ID_SELLING_POINT_REASON);

        let resp = with_call_context(ctx, self.text.complete(chat)).await?;
        parse_json_object(&resp.content, "reason")
    }

    /// 第 ③ 段实现（不查 flag，供链路内部复用）。
    pub(crate) async fn stage_image(
        &self,
        req: &SellingPointRequest,
        reason_json: &Value,
        trace_id: &str,
    ) -> AiResult<Vec<String>> {
        let image_prompt = reason_json
            .get("image_prompt")
            .and_then(|v| v.as_str())
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                AiError::ParseJson(
                    "第 ② 段未产出 image_prompt，无法生图（请检查 ozon.sellingpoint.reason.v1 的输出）"
                        .to_string(),
                )
            })?;
        let negative = reason_json
            .get("negative_prompt")
            .and_then(|v| v.as_str())
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .unwrap_or(DEFAULT_NEGATIVE_PROMPT);

        let vars: HashMap<&str, &str> = HashMap::from([
            (VAR_IMAGE_PROMPT, image_prompt),
            (VAR_NEGATIVE_PROMPT, negative),
        ]);
        let prompt = registry().render(ID_SELLING_POINT_GEN, &vars)?;

        let ctx = CallContext::new()
            .with_trace_id(trace_id)
            .with_product_id(req.product_id)
            .with_field(FIELD_IMAGE)
            .with_prompt_id(ID_SELLING_POINT_GEN);

        let urls = with_call_context(
            ctx,
            self.image.generate(ImageGenRequest {
                prompt,
                count: req.count,
                size: req.size.clone(),
            }),
        )
        .await?;

        if urls.is_empty() {
            return Err(AiError::ParseJson(
                "生图接口返回成功但未包含任何图片 URL".to_string(),
            ));
        }
        Ok(urls)
    }
}
