//! 卖点图三段链编排：完整执行与 image 段单独重跑。

use serde_json::json;

use crate::ai::capability::new_trace_id;
use crate::ai::error::{AiError, AiResult};

use super::selling_point_models::{
    SellingPointDraft, SellingPointRequest, DEFAULT_SIZE, STATUS_ERROR, STATUS_SUCCESS,
};
use super::SellingPointImageService;

impl SellingPointImageService {
    /// 跑完整三段链。任一段失败都会**先落库再返回错误**，
    /// 使失败的那一段可被单独重跑。
    pub async fn run(&self, req: SellingPointRequest) -> AiResult<SellingPointDraft> {
        self.ensure_enabled()?;
        req.validate()?;

        let trace_id = new_trace_id();
        let mut draft = SellingPointDraft::new(trace_id.clone(), &req);
        self.persist(self.store.create(&draft).await);

        // ① Vision
        match self.stage_vision(&req, &trace_id).await {
            Ok(v) => {
                draft.vision_status = STATUS_SUCCESS.to_string();
                draft.vision_json = v.clone();
                self.persist(
                    self.store
                        .save_vision(&trace_id, STATUS_SUCCESS, &v, "")
                        .await,
                );
            }
            Err(e) => {
                let msg = e.message();
                draft.vision_status = STATUS_ERROR.to_string();
                draft.vision_error = msg.clone();
                self.persist(
                    self.store
                        .save_vision(&trace_id, STATUS_ERROR, &json!({}), &msg)
                        .await,
                );
                log::warn!(
                    "[AI][卖点图] vision 段失败 | trace={} err={}",
                    trace_id,
                    msg
                );
                return Err(e);
            }
        }

        // ② Reason
        match self.stage_reason(&req, &draft.vision_json, &trace_id).await {
            Ok(v) => {
                draft.reason_status = STATUS_SUCCESS.to_string();
                draft.reason_json = v.clone();
                self.persist(
                    self.store
                        .save_reason(&trace_id, STATUS_SUCCESS, &v, "")
                        .await,
                );
            }
            Err(e) => {
                let msg = e.message();
                draft.reason_status = STATUS_ERROR.to_string();
                draft.reason_error = msg.clone();
                self.persist(
                    self.store
                        .save_reason(&trace_id, STATUS_ERROR, &json!({}), &msg)
                        .await,
                );
                log::warn!(
                    "[AI][卖点图] reason 段失败 | trace={} err={}",
                    trace_id,
                    msg
                );
                return Err(e);
            }
        }

        // ③ Image
        match self.stage_image(&req, &draft.reason_json, &trace_id).await {
            Ok(urls) => {
                draft.image_status = STATUS_SUCCESS.to_string();
                draft.image_urls = urls.clone();
                self.persist(
                    self.store
                        .save_image(&trace_id, STATUS_SUCCESS, &urls, "")
                        .await,
                );
            }
            Err(e) => {
                let msg = e.message();
                draft.image_status = STATUS_ERROR.to_string();
                draft.image_error = msg.clone();
                self.persist(
                    self.store
                        .save_image(&trace_id, STATUS_ERROR, &[], &msg)
                        .await,
                );
                log::warn!(
                    "[AI][卖点图] image 段失败（前两段已落库，可用 rerun_image_stage 单独重跑）| trace={} err={}",
                    trace_id,
                    msg
                );
                return Err(e);
            }
        }

        log::info!(
            "[AI][卖点图] 三段链完成 | trace={} product_id={} 出图={}",
            trace_id,
            req.product_id,
            draft.image_urls.len()
        );
        Ok(draft)
    }

    /// **只重跑第 ③ 段**：读回草稿里第 ② 段的产物，重新生图。
    ///
    /// 这是分段持久化存在的意义——不重复付 vision + reason 两段的钱。
    pub async fn rerun_image_stage(
        &self,
        trace_id: &str,
        count: Option<usize>,
        size: Option<&str>,
    ) -> AiResult<SellingPointDraft> {
        self.ensure_enabled()?;

        let mut draft = self
            .store
            .load(trace_id)
            .await
            .map_err(AiError::Config)?
            .ok_or_else(|| AiError::Config(format!("卖点图草稿不存在: {}", trace_id)))?;

        if draft.reason_status != STATUS_SUCCESS {
            return Err(AiError::Config(format!(
                "第 ② 段尚未成功（当前状态 {}），无法只重跑 image 段；请重新发起完整请求。",
                draft.reason_status
            )));
        }

        let req = draft.to_request(count.unwrap_or(1).clamp(1, 4), size.unwrap_or(DEFAULT_SIZE));

        match self.stage_image(&req, &draft.reason_json, trace_id).await {
            Ok(urls) => {
                draft.image_status = STATUS_SUCCESS.to_string();
                draft.image_urls = urls.clone();
                draft.image_error = String::new();
                self.persist(
                    self.store
                        .save_image(trace_id, STATUS_SUCCESS, &urls, "")
                        .await,
                );
                log::info!(
                    "[AI][卖点图] image 段重跑成功 | trace={} 出图={}",
                    trace_id,
                    urls.len()
                );
                Ok(draft)
            }
            Err(e) => {
                let msg = e.message();
                draft.image_status = STATUS_ERROR.to_string();
                draft.image_error = msg.clone();
                self.persist(
                    self.store
                        .save_image(trace_id, STATUS_ERROR, &[], &msg)
                        .await,
                );
                Err(e)
            }
        }
    }
}
