//! 第 ①-④ 段的模型调用实现（`stage_*`），被 `stages` 子模块的 `run_*_stage` 包装调用。

use std::collections::HashMap;

use serde_json::{json, Value};

use crate::ai::capability::{with_call_context, CallContext};
use crate::ai::error::{AiError, AiResult};
use crate::ai::prompt::{
    registry, ID_ATTRIBUTE_PARAMS, ID_CATEGORY_RECOMMEND_CONTEXTUAL, ID_SELLING_POINT_VISION,
    VAR_CATEGORY, VAR_NAME, VAR_NOTES,
};
use crate::ai::provider::{ChatMessage, ChatRequest, VisionRequest};

use super::db_util::{parse_json_object, str_of};
use super::model::{
    ListingOptimizeRun, FIELD_ATTRIBUTES, FIELD_CATEGORY, FIELD_PARAMS, FIELD_VISION,
};
use super::ListingOptimizeService;

impl ListingOptimizeService {
    /// 第 ① 段：视觉理解（vision_enabled=false 时降级为纯文本）。
    pub(crate) async fn stage_vision(
        &self,
        run: &ListingOptimizeRun,
        trace_id: &str,
    ) -> AiResult<Value> {
        let product_info = self.product_info_for(run).await;
        let image_urls = product_info
            .get("images")
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|x| x.as_str().map(|s| s.to_string()))
                    .filter(|s| !s.is_empty())
                    .collect::<Vec<String>>()
            })
            .unwrap_or_default();

        let name = str_of(&product_info, "name");
        let category = str_of(&product_info, "category_name");
        let notes = str_of(&product_info, "notes");
        let vars: HashMap<&str, &str> = HashMap::from([
            (VAR_NAME, name.as_str()),
            (VAR_CATEGORY, category.as_str()),
            (VAR_NOTES, notes.as_str()),
        ]);
        let rendered = registry().render_pair(ID_SELLING_POINT_VISION, &vars)?;

        let ctx = CallContext::new()
            .with_trace_id(trace_id)
            .with_product_id(run.product_id)
            .with_field(FIELD_VISION)
            .with_prompt_id(ID_SELLING_POINT_VISION);

        // vision_enabled=true 且有图 → VisionProvider；否则降级 TextProvider（§7.5）。
        if self.flags.vision_enabled && !image_urls.is_empty() {
            let vision_req = VisionRequest {
                system: Some(rendered.system),
                prompt: rendered.user,
                image_urls,
                temperature: 0.1,
                json_object: true,
            };
            let resp = with_call_context(ctx, self.vision.analyze(vision_req)).await?;
            parse_json_object(&resp.content, "vision")
        } else {
            let chat = ChatRequest::new(vec![
                ChatMessage::system(rendered.system),
                ChatMessage::user(rendered.user),
            ])
            .with_temperature(0.1)
            .with_json_object(true);
            let resp = with_call_context(ctx, self.text.complete(chat)).await?;
            parse_json_object(&resp.content, "vision")
        }
    }

    /// 第 ② 段：上下文化类目推荐。
    pub(crate) async fn stage_category(
        &self,
        run: &ListingOptimizeRun,
        vision_json: &Value,
        trace_id: &str,
    ) -> AiResult<Value> {
        // ★ 根因修复：草稿若已确定类目（用户手动选过 / 先前跑过 ② 段 / 采集时带入），直接复用，
        //   不再让 AI 重新推荐。旧实现无条件走 AI，导致连环故障：
        //   ① AI 幻觉出不存在的 description_category_id（如 17028935，每次跑出来还不一样），
        //      把草稿里正确的 86539914 覆盖掉；
        //   ② 拿着错误 cat_id 去拉 Ozon 属性 schema → 失败或触发 429 限流；
        //   ③ ③ 段被迫降级成「无 Ozon 属性 ID 的中文属性」，提交时被 Ozon 全量拒绝。
        //   注意：仅当草稿真实存在（load_draft_row 返回 Some）时才复用；否则仍走 AI 推荐，
        //   保持「采集商品 → 一键优化」的创建模式语义和既有单测行为不变。
        if let Some(draft) = self.load_draft_row(run).await {
            let existing_cat = draft
                .get("description_category_id")
                .and_then(|v| v.as_i64())
                .unwrap_or(0);
            if existing_cat > 0 {
                let existing_type = draft.get("type_id").and_then(|v| v.as_i64()).unwrap_or(0);
                log::info!(
                    "[listing_optimize] ② 段复用草稿既有类目，跳过 AI 推荐 | run={} cat={} type={}",
                    run.run_id,
                    existing_cat,
                    existing_type
                );
                return Ok(json!({
                    "candidates": [{
                        "description_category_id": existing_cat,
                        "type_id": existing_type,
                        "name": draft.get("category_name").cloned().unwrap_or(json!("")),
                        "name_zh": draft.get("category_name").cloned().unwrap_or(json!("")),
                        "confidence": 1.0,
                        "source": "draft"
                    }]
                }));
            }
        }

        let product_info = self.product_info_for(run).await;
        let ctx = CallContext::new()
            .with_trace_id(trace_id)
            .with_product_id(run.product_id)
            .with_field(FIELD_CATEGORY)
            .with_prompt_id(ID_CATEGORY_RECOMMEND_CONTEXTUAL);
        with_call_context(
            ctx,
            self.category
                .recommend_contextual(&product_info, vision_json),
        )
        .await
    }

    /// 第 ③ 段：属性填充。
    pub(crate) async fn stage_attributes(
        &self,
        run: &ListingOptimizeRun,
        category_output: &Value,
        trace_id: &str,
    ) -> AiResult<Value> {
        let mut product_info = self.product_info_for(run).await;
        // 用 category candidates[0] 回填 description_category_id / type_id。
        if let Some(c0) = category_output
            .get("candidates")
            .and_then(|v| v.as_array())
            .and_then(|a| a.first())
        {
            if let Some(cid) = c0.get("description_category_id").and_then(|v| v.as_i64()) {
                if cid > 0 {
                    product_info["description_category_id"] = json!(cid);
                }
            }
            if let Some(tid) = c0.get("type_id").and_then(|v| v.as_i64()) {
                if tid > 0 {
                    product_info["type_id"] = json!(tid);
                }
            }
        }
        let shop_config = self.shop_config_for(run).await;
        let ctx = CallContext::new()
            .with_trace_id(trace_id)
            .with_product_id(run.product_id)
            .with_field(FIELD_ATTRIBUTES)
            .with_prompt_id(ID_ATTRIBUTE_PARAMS);
        // fill_attributes 返回 Value（含 ok/error），直接包 Ok 返回；
        // 失败由 run_stages 按 ok=false → partial/failed 处理。
        let result = with_call_context(
            ctx,
            self.attributes.fill_attributes(&product_info, &shop_config),
        )
        .await;
        Ok(result)
    }

    /// 第 ④ 段：补充参数。
    pub(crate) async fn stage_params(
        &self,
        run: &ListingOptimizeRun,
        trace_id: &str,
    ) -> AiResult<Value> {
        let product_info = self.product_info_for(run).await;
        let ctx = CallContext::new()
            .with_trace_id(trace_id)
            .with_product_id(run.product_id)
            .with_field(FIELD_PARAMS)
            .with_prompt_id(ID_ATTRIBUTE_PARAMS);
        // fill_params 返回旧契约 `ai_port::AiError`，桥接为 `ai::error::AiError`。
        let result = with_call_context(ctx, self.attributes.fill_params(&product_info)).await;
        result.map_err(|e| AiError::Config(e.to_string()))
    }
}
