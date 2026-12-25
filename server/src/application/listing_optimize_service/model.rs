//! 数据模型与常量：段状态、入参/出参、run 表 DDL。

use serde_json::{json, Value};

use crate::ai::error::{AiError, AiResult};
use crate::application::now_str;

// ─────────────────────────── 常量 ───────────────────────────

/// 段状态：尚未执行。
pub const STATUS_PENDING: &str = "pending";
/// 段状态：正在执行。
pub const STATUS_IN_PROGRESS: &str = "in_progress";
/// 段状态：成功。
pub const STATUS_SUCCESS: &str = "success";
/// 段状态：部分成功（attributes 段 schema 不全但仍产出部分属性）。
pub const STATUS_PARTIAL: &str = "partial";
/// 段状态：失败（`*_error` 列有原因）。
pub const STATUS_FAILED: &str = "failed";

/// 4 段在 `ai_prompt_logs.field` 里的业务字段名。
pub(crate) const FIELD_VISION: &str = "listing_optimize_vision";
pub(crate) const FIELD_CATEGORY: &str = "listing_optimize_category";
pub(crate) const FIELD_ATTRIBUTES: &str = "listing_optimize_attributes";
pub(crate) const FIELD_PARAMS: &str = "listing_optimize_params";

/// vision_enabled=false 时的降级策略标记。
pub const STRATEGY_VISION: &str = "vision";
pub const STRATEGY_TEXT_FALLBACK: &str = "text_fallback";

/// run 表建表 DDL（测试用 :memory: 初始化 + 生产幂等创建）。
pub const CREATE_TABLE_SQL: &str = r#"
CREATE TABLE IF NOT EXISTS ai_listing_optimization_runs (
  run_id TEXT PRIMARY KEY,
  product_id INTEGER DEFAULT 0,
  draft_id INTEGER DEFAULT 0,
  shop_id INTEGER DEFAULT 0,
  trace_id TEXT DEFAULT '',
  optimization_strategy TEXT DEFAULT '',
  vision_status TEXT DEFAULT 'pending',
  vision_json TEXT DEFAULT '{}',
  vision_error TEXT DEFAULT '',
  category_status TEXT DEFAULT 'pending',
  category_output TEXT DEFAULT '{}',
  category_error TEXT DEFAULT '',
  attributes_status TEXT DEFAULT 'pending',
  attributes_output TEXT DEFAULT '{}',
  attributes_error TEXT DEFAULT '',
  params_status TEXT DEFAULT 'pending',
  params_output TEXT DEFAULT '{}',
  params_error TEXT DEFAULT '',
  complete_status TEXT DEFAULT 'pending',
  complete_output TEXT DEFAULT '{}',
  complete_error TEXT DEFAULT '',
  validate_status TEXT DEFAULT 'pending',
  validate_output TEXT DEFAULT '{}',
  validate_error TEXT DEFAULT '',
  created_at TEXT,
  updated_at TEXT,
  finished_at TEXT
);
CREATE INDEX IF NOT EXISTS idx_listing_opt_runs_product ON ai_listing_optimization_runs(product_id);
CREATE INDEX IF NOT EXISTS idx_listing_opt_runs_draft ON ai_listing_optimization_runs(draft_id);
CREATE INDEX IF NOT EXISTS idx_listing_opt_runs_trace ON ai_listing_optimization_runs(trace_id);
"#;

// ─────────────────────────── 段状态 ───────────────────────────

/// 段状态枚举（§7.2）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StageStatus {
    Pending,
    InProgress,
    Success,
    Partial,
    Failed,
}

impl StageStatus {
    /// 落库字符串。
    pub fn to_db_str(&self) -> &'static str {
        match self {
            StageStatus::Pending => STATUS_PENDING,
            StageStatus::InProgress => STATUS_IN_PROGRESS,
            StageStatus::Success => STATUS_SUCCESS,
            StageStatus::Partial => STATUS_PARTIAL,
            StageStatus::Failed => STATUS_FAILED,
        }
    }

    /// 由字符串解析；无法识别时回落 Pending。
    pub fn from_db_str(s: &str) -> Self {
        match s {
            STATUS_IN_PROGRESS => StageStatus::InProgress,
            STATUS_SUCCESS => StageStatus::Success,
            STATUS_PARTIAL => StageStatus::Partial,
            STATUS_FAILED => StageStatus::Failed,
            _ => StageStatus::Pending,
        }
    }
}

// ─────────────────────────── 入参 / 出参 ───────────────────────────

/// 一键优化请求（§3.3）。
#[derive(Debug, Clone)]
pub struct ListingOptimizeRequest {
    pub product_id: i64,
    pub draft_id: i64,
    pub shop_id: i64,
    /// true：忽略已有未完成 run 强制新建；false：存在未完成 run 时返回该 run_id。
    pub force_rerun: bool,
}

impl ListingOptimizeRequest {
    /// 从 HTTP body 解析（容忍字段缺失）。
    pub fn from_value(body: &Value) -> Self {
        Self {
            product_id: body.get("product_id").and_then(|v| v.as_i64()).unwrap_or(0),
            draft_id: body.get("draft_id").and_then(|v| v.as_i64()).unwrap_or(0),
            shop_id: body.get("shop_id").and_then(|v| v.as_i64()).unwrap_or(0),
            force_rerun: body
                .get("force_rerun")
                .and_then(|v| v.as_bool())
                .unwrap_or(false),
        }
    }

    /// 校验必填项。
    pub(crate) fn validate(&self) -> AiResult<()> {
        if self.product_id <= 0 && self.draft_id <= 0 {
            return Err(AiError::Config(
                "product_id 与 draft_id 至少提供一个".to_string(),
            ));
        }
        Ok(())
    }
}

/// 一次优化 run（表 `ai_listing_optimization_runs` 的内存映射）。
#[derive(Debug, Clone)]
pub struct ListingOptimizeRun {
    pub run_id: String,
    pub product_id: i64,
    pub draft_id: i64,
    pub shop_id: i64,
    pub trace_id: String,
    pub optimization_strategy: String,
    // ① Vision
    pub vision_status: String,
    pub vision_json: Value,
    pub vision_error: String,
    // ② Category
    pub category_status: String,
    pub category_output: Value,
    pub category_error: String,
    // ③ Attributes
    pub attributes_status: String,
    pub attributes_output: Value,
    pub attributes_error: String,
    // ④ Params
    pub params_status: String,
    pub params_output: Value,
    pub params_error: String,
    // ⑤ Complete（商业开关/价格策略默认值 + keywords 落库）
    pub complete_status: String,
    pub complete_output: Value,
    pub complete_error: String,
    // ⑥ Validate（发布就绪度：本地严格校验结果）
    pub validate_status: String,
    pub validate_output: Value,
    pub validate_error: String,
    pub created_at: String,
    pub updated_at: String,
    pub finished_at: String,
}

impl ListingOptimizeRun {
    /// 由请求初始化一份 4 段全 pending 的 run。
    pub fn new(run_id: String, req: &ListingOptimizeRequest, trace_id: String) -> Self {
        let now = now_str();
        Self {
            run_id,
            product_id: req.product_id,
            draft_id: req.draft_id,
            shop_id: req.shop_id,
            trace_id,
            optimization_strategy: STRATEGY_VISION.to_string(),
            vision_status: STATUS_PENDING.to_string(),
            vision_json: json!({}),
            vision_error: String::new(),
            category_status: STATUS_PENDING.to_string(),
            category_output: json!({}),
            category_error: String::new(),
            attributes_status: STATUS_PENDING.to_string(),
            attributes_output: json!({}),
            attributes_error: String::new(),
            params_status: STATUS_PENDING.to_string(),
            params_output: json!({}),
            params_error: String::new(),
            complete_status: STATUS_PENDING.to_string(),
            complete_output: json!({}),
            complete_error: String::new(),
            validate_status: STATUS_PENDING.to_string(),
            validate_output: json!({}),
            validate_error: String::new(),
            created_at: now.clone(),
            updated_at: now,
            finished_at: String::new(),
        }
    }

    /// 对外 JSON 形态（§3.5 GET 响应）。
    pub fn to_value(&self) -> Value {
        json!({
            "run_id": self.run_id,
            "product_id": self.product_id,
            "draft_id": self.draft_id,
            "shop_id": self.shop_id,
            "trace_id": self.trace_id,
            "optimization_strategy": self.optimization_strategy,
            "stages": {
                "vision": {
                    "status": self.vision_status,
                    "output": self.vision_json,
                    "error": self.vision_error,
                },
                "category": {
                    "status": self.category_status,
                    "output": self.category_output,
                    "error": self.category_error,
                },
                "attributes": {
                    "status": self.attributes_status,
                    "output": self.attributes_output,
                    "error": self.attributes_error,
                },
                "params": {
                    "status": self.params_status,
                    "output": self.params_output,
                    "error": self.params_error,
                },
                "complete": {
                    "status": self.complete_status,
                    "output": self.complete_output,
                    "error": self.complete_error,
                },
                "validate": {
                    "status": self.validate_status,
                    "output": self.validate_output,
                    "error": self.validate_error,
                },
            },
            "created_at": self.created_at,
            "updated_at": self.updated_at,
            "finished_at": self.finished_at,
        })
    }
}
