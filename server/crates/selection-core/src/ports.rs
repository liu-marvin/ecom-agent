//! 选品上下文强类型持久层端口（带 `&self`、禁传裸 SQL、禁返动态字典、强制透传租户上下文）。

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use platform_spi::{ExecutionContext, Money, PlatformId};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::policy::{GateStage, SelectionPolicy};

/// 持久层标准化错误。
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum StoreError {
    #[error("记录不存在：{0}")]
    NotFound(String),
    #[error("唯一约束或状态冲突：{0}")]
    Conflict(String),
    #[error("底层数据库读写失败：{0}")]
    Backend(String),
    #[error("数据序列化或解码失败：{0}")]
    Serialization(String),
    #[error("校验失败：{}", .0.join("；"))]
    Validation(Vec<String>),
}

/// 强类型分页请求。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct PageRequest {
    pub page: u32,
    pub page_size: u32,
}

impl Default for PageRequest {
    fn default() -> Self {
        Self {
            page: 1,
            page_size: 20,
        }
    }
}

/// 强类型分页结果。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PageResult<T> {
    pub items: Vec<T>,
    pub total: u64,
    pub page: u32,
    pub page_size: u32,
}

/// 策略包持久化实体。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SelectionPolicyRecord {
    pub tenant_id: String,
    pub workspace_id: String,
    pub policy: SelectionPolicy,
    pub created_by: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// 强类型策略过滤条件。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PolicyFilter {
    pub platform: Option<PlatformId>,
    pub include_builtin: bool,
}

/// 拦截记录领域实体骨架（隔离表 `selection_rejections`）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RejectionRecord {
    pub id: i64,
    pub tenant_id: String,
    pub workspace_id: String,
    pub platform: PlatformId,
    pub currency: String,
    pub task_id: i64,
    pub task_name: String,
    pub item_id: String,
    pub title: String,
    pub image: String,
    pub item_url: String,
    pub category_name: String,
    pub stage: GateStage,
    pub reject_code: String,
    pub reject_reason: String,
    pub listing_price: Money,
    pub deal_price: Option<Money>,
    pub deal_price_cny: Option<Money>,
    pub deal_price_source: String,
    pub breakeven_price_cny: Option<Money>,
    pub expected_margin_at_deal: Option<Decimal>,
    pub hypothetical_margin: Option<Decimal>,
    pub monthly_sales: i64,
    /// 月销售额（本地币种，来源毛子面板月销额，缺失为 0）。
    pub monthly_sales_amount: Money,
    pub competition_count: i64,
    pub return_cancel_rate: Option<Decimal>,
    pub weight_g: Option<i64>,
    pub blue_ocean_score: Option<Decimal>,
    pub blue_ocean_grade: String,
    pub blue_ocean_detail_json: String,
    pub snapshot_json: String,
    pub best_source_json: String,
    pub overridden: bool,
    pub override_reason: String,
    pub overridden_by: String,
    pub overridden_at: String,
    pub rescued_product_id: i64,
    pub created_at: DateTime<Utc>,
}

/// 强类型拦截池排序字段。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RejectionSortBy {
    BlueOceanScore,
    MonthlySales,
    DealPrice,
    CreatedAt,
}

/// 拦截池列表排序方向。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RejectionSortOrder {
    Asc,
    Desc,
}

/// 允许标记为「可二次改造高潜」的搜后利润类拒因码（与前端过滤/标签共用单一事实源）。
pub const REDESIGN_REJECT_CODES: &[&str] = &[
    "below_breakeven",
    "margin_below_target",
    "profit_below_floor",
    "drop_stress_failed",
    "tier_stress_failed",
    "red_ocean_price_squeeze",
];

/// 判断拦截记录是否属于「市场分高但利润卡住的可改造高潜品」。
#[must_use]
pub fn is_redesign_candidate(
    stage: GateStage,
    reject_code: &str,
    blue_ocean_score: Option<Decimal>,
) -> bool {
    stage == GateStage::PostSource
        && REDESIGN_REJECT_CODES.contains(&reject_code)
        && blue_ocean_score.is_some_and(|s| s >= Decimal::from(72))
}

/// 强类型拦截池过滤条件（严禁 `where_sql` 字符串）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RejectionFilter {
    pub stage: Option<GateStage>,
    pub reject_code: Option<String>,
    pub overridden: Option<bool>,
    #[serde(default)]
    pub redesign_only: bool,
    pub sort_by: Option<RejectionSortBy>,
    pub sort_order: Option<RejectionSortOrder>,
}

/// 策略包仓储端口（带 `&self` 以支持依赖注入与多数据库实现切换）。
#[async_trait]
pub trait SelectionPolicyRepository: Send + Sync {
    async fn list(
        &self,
        ctx: &ExecutionContext,
        filter: &PolicyFilter,
    ) -> Result<Vec<SelectionPolicyRecord>, StoreError>;

    async fn get_by_id(
        &self,
        ctx: &ExecutionContext,
        policy_id: &str,
    ) -> Result<Option<SelectionPolicyRecord>, StoreError>;

    async fn upsert(
        &self,
        ctx: &ExecutionContext,
        policy: &SelectionPolicy,
    ) -> Result<SelectionPolicyRecord, StoreError>;

    async fn delete_custom(
        &self,
        ctx: &ExecutionContext,
        policy_id: &str,
    ) -> Result<(), StoreError>;
}

/// 选品拦截记录仓储端口（带 `&self`）。
#[async_trait]
pub trait SelectionRejectionRepository: Send + Sync {
    async fn upsert_rejection(
        &self,
        ctx: &ExecutionContext,
        record: &RejectionRecord,
    ) -> Result<i64, StoreError>;

    async fn list_for_task(
        &self,
        ctx: &ExecutionContext,
        task_id: i64,
        filter: &RejectionFilter,
        page: PageRequest,
    ) -> Result<PageResult<RejectionRecord>, StoreError>;

    async fn mark_overridden(
        &self,
        ctx: &ExecutionContext,
        rejection_id: i64,
        reason: &str,
        rescued_product_id: i64,
    ) -> Result<(), StoreError>;
}
