//! Ozon 俄罗斯跨境防腐层：官方预置策略、毛子 ERP 情报翻译器与 Ozon 费率适配器。

pub mod fee_engine;
pub mod policies;
pub mod translator;

#[cfg(test)]
mod tests;

pub use fee_engine::{
    compute_zero_source_breakeven_cny, evaluate_dual_basis, DualBasisResult, OzonCostContext,
    OzonRussiaFeeEngine,
};
pub use policies::{
    builtin_policies, builtin_policy_by_id, default_balanced_policy, resolve_task_policy,
    BUILTIN_BALANCED_POLICY_ID,
};
pub use translator::OzonMaoziTranslator;
