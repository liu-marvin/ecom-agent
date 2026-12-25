//! P4 · 卖点图三段链 UseCase（L3，设计 §4.3）。
//!
//! ```text
//! ① Vision   参考图 ──► 结构化卖点 JSON        （落库 vision_json）
//! ② Reason   卖点 JSON ──► 俄文标题/文案/生图 prompt （落库 reason_json）
//! ③ Image    生图 prompt ──► 图片 URL           （落库 image_urls）
//! ```
//!
//! # 为什么必须分段落库
//!
//! 三段里 image 段最贵、最慢、最容易失败（生图 5xx、内容策略拒绝、超时）。
//! 若不落中间态，一次生图失败就要把视觉理解与文案推理**重跑一遍**，
//! 多花两次模型调用的钱，还可能因为模型不确定性产出完全不同的文案。
//!
//! 因此每段成功后立刻写 `ai_selling_point_drafts`，
//! [`SellingPointImageService::rerun_image_stage`] 只读第 ② 段的产物重跑第 ③ 段。
//!
//! # trace_id
//!
//! 三段共享同一个 `trace_id`（也是草稿表主键），与 `ai_prompt_logs.trace_id`
//! 一致，可直接 JOIN 出「这张卖点图经历了哪几次模型调用、各花了多久」。
//! image 段重跑时**沿用原 trace_id**，重试次数因此可被审计。
//!
//! # feature flag
//!
//! 整个入口受 `ai.flags.selling_point_image_enabled` 保护（默认 **false**）。
//! 关闭时立即返回 [`AiError::Disabled`]（HTTP 403 / code `DISABLED`），
//! 而不是把请求打到模型后拿一个语焉不详的 400。

use serde_json::Value;
use std::sync::Arc;

use crate::ai::capability::new_trace_id;
use crate::ai::config::AiFlags;
use crate::ai::error::{AiError, AiResult};
use crate::ai::provider::{ImageProvider, TextProvider, VisionProvider};
use crate::ai::AiModule;

pub mod draft_store;
pub mod memory_draft_store;
pub mod orchestrate;
pub mod selling_point_models;
pub mod stages;

pub use draft_store::{row_to_draft, DraftStore, SqliteDraftStore};
pub use memory_draft_store::MemoryDraftStore;
pub use selling_point_models::{
    parse_json_object, SellingPointDraft, SellingPointRequest, DEFAULT_SIZE, DISABLED_MESSAGE,
    MAX_REFERENCE_IMAGES, STATUS_ERROR, STATUS_PENDING, STATUS_SUCCESS,
};

// ── 测试通道：恢复原单文件模块命名空间，供 tests 的 use super::* 取用 ──

#[cfg(test)]
#[allow(unused_imports)]
pub(crate) use crate::ai::provider::{ChatRequest, ImageGenRequest, VisionRequest};
#[cfg(test)]
#[allow(unused_imports)]
pub(crate) use async_trait::async_trait;
#[cfg(test)]
#[allow(unused_imports)]
pub(crate) use serde_json::json;

// ─────────────────────────── Service ───────────────────────────

/// 卖点图三段链服务。
pub struct SellingPointImageService {
    vision: Arc<dyn VisionProvider>,
    text: Arc<dyn TextProvider>,
    image: Arc<dyn ImageProvider>,
    store: Arc<dyn DraftStore>,
    flags: AiFlags,
}

impl SellingPointImageService {
    /// 全量注入（单测走这条）。
    pub fn new(
        vision: Arc<dyn VisionProvider>,
        text: Arc<dyn TextProvider>,
        image: Arc<dyn ImageProvider>,
        store: Arc<dyn DraftStore>,
        flags: AiFlags,
    ) -> Self {
        Self {
            vision,
            text,
            image,
            store,
            flags,
        }
    }

    /// 由 [`AiModule`] 装配（生产路径，落 SQLite）。
    pub fn from_module(module: &AiModule) -> Self {
        Self::new(
            Arc::new(module.vision()),
            Arc::new(module.text()),
            Arc::new(module.image()),
            Arc::new(SqliteDraftStore),
            module.flags().clone(),
        )
    }

    /// 由 `app_config` 的 `ai` 段装配。
    pub async fn from_config() -> Self {
        Self::from_module(&AiModule::load().await)
    }

    /// 当前 flag 快照。
    pub fn flags(&self) -> &AiFlags {
        &self.flags
    }

    /// flag 闸门。关闭时返回 [`AiError::Disabled`]（HTTP 403 / code `DISABLED`）。
    ///
    /// 这是 P4 要求的「明确未启用错误」——绝不能让请求打到模型后回一个模糊的 400。
    pub fn ensure_enabled(&self) -> AiResult<()> {
        if !self.flags.selling_point_image_enabled {
            return Err(AiError::Disabled(DISABLED_MESSAGE.to_string()));
        }
        Ok(())
    }

    // ── 第 ① 段：视觉理解（也是独立可用的 use-case）──

    /// **use-case `analyze_image`**：读参考图 → 结构化卖点 JSON。
    ///
    /// 受 `vision_enabled` flag 保护（与卖点图 flag 独立：运营可能只想开视觉理解）。
    pub async fn analyze_image(&self, req: &SellingPointRequest) -> AiResult<Value> {
        if !self.flags.llm_enabled {
            return Err(AiError::Disabled(
                crate::ai::LLM_DISABLED_MESSAGE.to_string(),
            ));
        }
        if !self.flags.vision_enabled {
            return Err(AiError::Disabled(
                "视觉理解能力未启用：请在设置中打开 ai.flags.vision_enabled 后重试。".to_string(),
            ));
        }
        req.validate()?;
        self.stage_vision(req, &new_trace_id()).await
    }

    /// [`Self::analyze_image`] 的别名，对齐设计文档里的 `vision_understand` 命名。
    pub async fn vision_understand(&self, req: &SellingPointRequest) -> AiResult<Value> {
        self.analyze_image(req).await
    }

    /// 读回一份草稿（供前端轮询/展示）。
    pub async fn get_draft(&self, trace_id: &str) -> AiResult<Option<SellingPointDraft>> {
        self.store.load(trace_id).await.map_err(AiError::Config)
    }

    /// 落库失败只记日志，绝不影响主链路——与 L2 埋点同一条铁律。
    ///
    /// 中间态是**优化**（省一次重跑的钱），不是正确性前提；
    /// 因为磁盘写失败而让用户拿不到已经生成好的图，是本末倒置。
    fn persist(&self, r: Result<(), String>) {
        if let Err(e) = r {
            log::warn!("[AI][卖点图] 中间态落库失败（不影响主链路）: {}", e);
        }
    }
}

#[cfg(test)]
#[path = "tests_selling_point_image_service.rs"]
mod tests_selling_point_image_service;
