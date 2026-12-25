//! P3 · 一键 AI 优化编排 UseCase（L3，设计 §3.2/3.3/4）。
//!
//! # 6 段严格串行
//!
//! ```text
//! ① Vision     product_info + 图片 → 结构化卖点 JSON      （vision_json）
//! ② Category   product_info + vision_json → top3 类目候选  （category_output）
//! ③ Attributes product_info + category → Ozon 属性数组      （attributes_output）
//! ④ Params     product_info → 15 字段补充参数              （params_output）
//! ⑤ Complete   商业开关/价格策略默认值 + keywords 落库        （complete_output）
//! ⑥ Validate   本地全字段合规校验 → publish_readiness        （validate_output）
//! ```
//!
//! 与卖点图三段链的**关键区别**：卖点图任一段失败即 `return Err`（image 依赖 reason），
//! 而本 6 段**互相独立**——vision 失败后 category 仍可用 product_info 原始数据推荐，
//! attributes 失败后 params 仍可独立填充。每段 `match` 独立容错：
//! 失败落 `*_error` 不中断后续段。⑤/⑥ 为 best-effort：即便草稿不存在或 LLM/网络失败，
//! 也只把结果记为 success/partial 并写回草稿 extra_data，绝不阻断 ①-④ 的成果。
//!
//! # trace_id 串联
//!
//! 4 段共享同一个 `trace_id`（[`crate::ai::capability::new_trace_id`]），
//! 每段调用包 [`with_call_context`]，`ai_prompt_logs.trace_id` 可 JOIN 出完整调用链。
//!
//! # run_id vs trace_id
//!
//! `run_id`（uuid v4 格式，[`new_run_id`]）是 `ai_listing_optimization_runs` 表主键；
//! `trace_id` 是 `ai_prompt_logs` 的链路键。二者独立生成，同一 run 内 trace_id 唯一。

pub mod complete;
pub mod db_util;
pub mod memory_run_store;
pub mod model;
pub mod orchestrate;
pub mod publish;
pub mod run_store;
pub mod stages;
pub mod stages_call;

// 对外公开符号（保持 crate::application::listing_optimize_service::* 路径不变）
pub use memory_run_store::MemoryOptimizeRunStore;
pub use model::{
    ListingOptimizeRequest, ListingOptimizeRun, StageStatus, CREATE_TABLE_SQL, STATUS_FAILED,
    STATUS_IN_PROGRESS, STATUS_PARTIAL, STATUS_PENDING, STATUS_SUCCESS, STRATEGY_TEXT_FALLBACK,
    STRATEGY_VISION,
};
pub use run_store::{OptimizeRunStore, SqliteOptimizeRunStore};

// 测试通道：恢复原单文件模块命名空间，供 `tests_listing_optimize_service` 的 `use super::*`
// 引用。拆分前这些名字由单文件顶部的 `use` 提供，测试通过 `use super::*` 直接取用；
// 改为目录模块后必须在此显式重导出，否则测试编译失败（行为不变）。
// 仅测试构建需要；子模块经 glob `use super::*` 取用，unused_imports lint 无法回溯识别，故显式 allow。
#[cfg(test)]
#[allow(unused_imports)]
pub(crate) use self::db_util::new_run_id;
#[cfg(test)]
#[allow(unused_imports)]
pub(crate) use crate::ai::error::AiError;
#[cfg(test)]
#[allow(unused_imports)]
pub(crate) use crate::ai::provider::{ChatRequest, VisionRequest};
#[cfg(test)]
#[allow(unused_imports)]
pub(crate) use async_trait::async_trait;

use std::sync::Arc;

use serde_json::{json, Value};

use crate::ai::config::AiFlags;
use crate::ai::provider::{TextProvider, VisionProvider};
use crate::ai::AiModule;
use crate::application::attribute_fill_service::AttributeFillService;
use crate::application::category_mapping_service::CategoryMappingService;

use self::db_util::{build_product_info, resolve_shop_config};

/// 一键 AI 优化编排服务。
#[derive(Clone)]
pub struct ListingOptimizeService {
    pub(crate) vision: Arc<dyn VisionProvider>,
    pub(crate) text: Arc<dyn TextProvider>,
    pub(crate) store: Arc<dyn OptimizeRunStore>,
    pub(crate) flags: AiFlags,
    pub(crate) category: CategoryMappingService,
    pub(crate) attributes: AttributeFillService,
    /// P3 测试通道：覆盖 product_info（None 时从 DB 组装）。
    pub(crate) product_override: Option<Value>,
    /// P3 测试通道：覆盖 shop_config（None 时从 DB 解析；测试注入空对象走降级）。
    pub(crate) shop_override: Option<Value>,
}

impl ListingOptimizeService {
    /// 全量注入（单测走这条）。
    pub fn new(
        vision: Arc<dyn VisionProvider>,
        text: Arc<dyn TextProvider>,
        store: Arc<dyn OptimizeRunStore>,
        flags: AiFlags,
        category: CategoryMappingService,
        attributes: AttributeFillService,
    ) -> Self {
        Self {
            vision,
            text,
            store,
            flags,
            category,
            attributes,
            product_override: None,
            shop_override: None,
        }
    }

    /// P3 测试通道：注入 product_info（None 时从 DB 组装）。
    pub fn with_product_override(mut self, product_info: Value) -> Self {
        self.product_override = Some(product_info);
        self
    }

    /// P3 测试通道：注入 shop_config（None 时从 DB 解析）。
    pub fn with_shop_override(mut self, shop_config: Value) -> Self {
        self.shop_override = Some(shop_config);
        self
    }

    /// 取本次编排用的 product_info：注入优先，否则从 DB 组装。
    pub(crate) async fn product_info_for(&self, run: &ListingOptimizeRun) -> Value {
        if let Some(p) = &self.product_override {
            return p.clone();
        }
        build_product_info(run.product_id, run.draft_id).await
    }

    /// 取本次编排用的 shop_config：注入优先，否则从 DB 解析。
    pub(crate) async fn shop_config_for(&self, run: &ListingOptimizeRun) -> Value {
        if let Some(s) = &self.shop_override {
            return s.clone();
        }
        resolve_shop_config(run.shop_id).await
    }

    /// 由 [`AiModule`] 装配（生产路径，落 SQLite）。
    pub fn from_module(module: &AiModule) -> Self {
        let ai: Arc<dyn crate::adapter_port::ai_port::AiPort> =
            Arc::new(AiModule::new(module.config().clone()));
        Self::new(
            Arc::new(module.vision()),
            Arc::new(module.text()),
            Arc::new(SqliteOptimizeRunStore::from_global()),
            module.flags().clone(),
            CategoryMappingService::new(ai.clone()),
            AttributeFillService::new(ai),
        )
    }

    /// 由 `app_config` 的 `ai` 段装配。
    pub async fn from_config() -> Self {
        Self::from_module(&AiModule::load().await)
    }

    /// 按 `product_id`（若给出 `shop_id` 则同时限定）反查该商品已存在的草稿 id，查不到返回 0。
    ///
    /// 用途：前端在「创建模式」下调用一键优化时拿不到 draft_id，但草稿其实已由
    /// 「生成并保存」建好（同一 product_id）。不回填会让 ③⑤⑥ 段的写回/校验全部失效。
    pub(crate) async fn resolve_draft_id(&self, product_id: i64, shop_id: i64) -> i64 {
        if product_id <= 0 {
            return 0;
        }
        let sql = if shop_id > 0 {
            "SELECT id FROM listing_drafts WHERE product_id=? AND shop_id=? ORDER BY id DESC LIMIT 1"
        } else {
            "SELECT id FROM listing_drafts WHERE product_id=? ORDER BY id DESC LIMIT 1"
        };
        let mut params = vec![json!(product_id)];
        if shop_id > 0 {
            params.push(json!(shop_id));
        }
        match crate::persistence::blocking::get_one_vals(sql.to_string(), params).await {
            Ok(Some(row)) => row.get("id").and_then(|v| v.as_i64()).unwrap_or(0),
            Ok(None) => 0,
            Err(e) => {
                log::warn!(
                    "[listing_optimize] 反查草稿失败（不影响主链路）| product_id={} err={}",
                    product_id,
                    e
                );
                0
            }
        }
    }
}

// ─────────────────────────── 单元测试 ───────────────────────────

#[cfg(test)]
#[path = "tests_listing_optimize_service.rs"]
mod tests_listing_optimize_service;
