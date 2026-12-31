//! 选品核心领域层：绝对零 I/O、零具体平台硬编码、零动态字典透传。

pub mod deal_price;
pub mod gate;
pub mod policy;
pub mod policy_overrides;
pub mod ports;
pub mod scoring;
pub mod unit_quote;
pub mod watch_match;

pub use deal_price::{resolve_deal_price, DealPriceAnomaly, DealPriceResolution, DealPriceSource};
pub use gate::{
    GateContext, GateEngine, GatePlugin, GateVerdict, PluginRegistry, PostSourceMetrics,
};
pub use policy::{
    DimensionWeight, GateOp, GateRuleSpec, GateStage, GradeThresholds, PolicyValidationError,
    ScoringSpec, SelectionPolicy,
};
pub use policy_overrides::PolicyOverrides;
pub use ports::{
    is_redesign_candidate, PageRequest, PageResult, PolicyFilter, RejectionFilter, RejectionRecord,
    RejectionSortBy, RejectionSortOrder, SelectionPolicyRecord, SelectionPolicyRepository,
    SelectionRejectionRepository, StoreError, REDESIGN_REJECT_CODES,
};
pub use scoring::{
    BlueOceanDimension, BlueOceanGrade, BlueOceanReport, BlueOceanScorer, ScoreInput, ScorePenalty,
};
