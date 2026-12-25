//! SelectionPolicyService 单元测试
//!
//! 覆盖：导入导出 round-trip、非法插件名/版本拦截、禁止修改/删除内置策略。
//! 测试策略统一从官方内置模板克隆并改写标识，确保 JSON 结构与生产契约完全一致。

use crate::adapters::ozon_russia::builtin_policies;
use crate::application::selection_policy_service::SelectionPolicyService;
use platform_spi::ExecutionContext;
use selection_core::{GradeThresholds, SelectionPolicy};

/// 内置均衡策略中实际使用的门禁插件白名单（与 `GateEngine` 注册表一致）。
const KNOWN_PLUGINS: &[&str] = &[
    "zero_source_breakeven_floor",
    "cross_border_followable_gate",
    "red_ocean_price_squeeze",
];

/// 从官方均衡模板派生一个合法的自定义策略（结构天然满足生产 Schema）。
fn valid_policy(id: &str) -> SelectionPolicy {
    let mut policy = builtin_policies()
        .expect("内置策略应可解析")
        .into_iter()
        .find(|p| p.policy_id == "ozon-balanced-v1")
        .expect("均衡策略模板应存在");
    policy.policy_id = id.to_string();
    policy.name = "Test Policy".to_string();
    policy.builtin = false;
    policy
}

/// 确保内置策略已补种（幂等，多次调用安全）。
async fn ensure_builtins_seeded() {
    let service = SelectionPolicyService::instance().expect("service init");
    let builtins = builtin_policies().expect("内置策略应可解析");
    let ctx = ExecutionContext::local_default();
    let _ = service.seed_builtins(&ctx, &builtins).await;
}

#[tokio::test]
async fn test_import_export_roundtrip() {
    ensure_builtins_seeded().await;
    let service = SelectionPolicyService::instance().expect("service init");
    let ctx = ExecutionContext::local_default();

    let source = valid_policy("test-roundtrip-1");
    let raw = source.to_json_pretty().expect("序列化策略");

    // 导入一个新策略
    let imported = service
        .import(&ctx, &raw, KNOWN_PLUGINS)
        .await
        .expect("import should succeed");

    assert!(
        !imported.policy.builtin,
        "imported policy should not be builtin"
    );
    assert_eq!(imported.policy.policy_id, "test-roundtrip-1");

    // 导出并验证字段一致
    let exported = service
        .export(&ctx, "test-roundtrip-1")
        .await
        .expect("export should succeed");
    assert_eq!(exported.policy_id, "test-roundtrip-1");
    assert_eq!(exported.name, "Test Policy");
    assert_eq!(exported.platform.as_str(), "ozon");
    assert!(!exported.builtin);
    assert_eq!(exported.pricing_basis_chain, source.pricing_basis_chain);
    assert_eq!(exported.gates.len(), source.gates.len());
    assert_eq!(exported.scoring.dimensions.len(), 5);
}

#[tokio::test]
async fn test_import_rejects_unknown_plugin() {
    ensure_builtins_seeded().await;
    let service = SelectionPolicyService::instance().expect("service init");
    let ctx = ExecutionContext::local_default();

    // 把一个门禁插件替换为未注册插件名
    let mut policy = valid_policy("test-unknown-plugin");
    let gate = policy
        .gates
        .iter_mut()
        .find(|g| g.plugin.is_some())
        .expect("均衡策略应包含插件门禁");
    gate.plugin = Some("nonexistent_plugin".to_string());
    let raw = policy.to_json_pretty().expect("序列化策略");

    let err = service
        .import(&ctx, &raw, KNOWN_PLUGINS)
        .await
        .expect_err("import should fail for unknown plugin");

    let err_msg = err.to_string();
    assert!(
        err_msg.contains("未注册") || err_msg.contains("插件") || err_msg.contains("plugin"),
        "error should mention unknown plugin: {}",
        err_msg
    );
}

#[tokio::test]
async fn test_import_rejects_invalid_schema_version() {
    ensure_builtins_seeded().await;
    let service = SelectionPolicyService::instance().expect("service init");
    let ctx = ExecutionContext::local_default();

    let mut policy = valid_policy("test-bad-version");
    policy.schema_version = "2.0".to_string();
    let raw = policy.to_json_pretty().expect("序列化策略");

    let err = service
        .import(&ctx, &raw, KNOWN_PLUGINS)
        .await
        .expect_err("import should fail for invalid schema version");

    let err_msg = err.to_string();
    assert!(
        err_msg.contains("schema_version") || err_msg.contains("版本"),
        "error should mention schema version: {}",
        err_msg
    );
}

#[tokio::test]
async fn test_import_rejects_invalid_weight_sum() {
    ensure_builtins_seeded().await;
    let service = SelectionPolicyService::instance().expect("service init");
    let ctx = ExecutionContext::local_default();

    let mut policy = valid_policy("test-zero-weight");
    for dimension in &mut policy.scoring.dimensions {
        dimension.weight = 0;
    }
    let raw = policy.to_json_pretty().expect("序列化策略");

    let err = service
        .import(&ctx, &raw, KNOWN_PLUGINS)
        .await
        .expect_err("import should fail for zero weight sum");

    let err_msg = err.to_string();
    assert!(
        err_msg.contains("权重") || err_msg.contains("总和"),
        "error should mention weight issue: {}",
        err_msg
    );
}

#[tokio::test]
async fn test_import_rejects_invalid_grade_thresholds() {
    ensure_builtins_seeded().await;
    let service = SelectionPolicyService::instance().expect("service init");
    let ctx = ExecutionContext::local_default();

    // 阈值不满足 S > A > B > 0
    let mut policy = valid_policy("test-bad-thresholds");
    policy.scoring.grade_thresholds = GradeThresholds {
        s: 50,
        a: 70,
        b: 85,
    };
    let raw = policy.to_json_pretty().expect("序列化策略");

    let err = service
        .import(&ctx, &raw, KNOWN_PLUGINS)
        .await
        .expect_err("import should fail for invalid grade thresholds");

    let err_msg = err.to_string();
    assert!(
        err_msg.contains("阈值") || err_msg.contains("S > A > B"),
        "error should mention threshold issue: {}",
        err_msg
    );
}

#[tokio::test]
async fn test_forbid_update_builtin_policy() {
    ensure_builtins_seeded().await;
    let service = SelectionPolicyService::instance().expect("service init");
    let ctx = ExecutionContext::local_default();

    // 先获取内置策略
    let builtins = service
        .list(&ctx, Some("ozon"))
        .await
        .expect("list builtins");
    let balanced = builtins
        .iter()
        .find(|r| r.policy.policy_id == "ozon-balanced-v1")
        .expect("balanced policy should exist");
    assert!(balanced.policy.builtin, "should be builtin");

    // 尝试修改内置策略（直接调用 update）
    let mut policy = balanced.policy.clone();
    policy.name = "Modified Balanced".to_string();

    let err = service
        .update(&ctx, policy)
        .await
        .expect_err("update builtin should fail");
    let err_msg = err.to_string();
    assert!(
        err_msg.contains("禁止") || err_msg.contains("内置") || err_msg.contains("预置"),
        "error should forbid builtin modification: {}",
        err_msg
    );
}

#[tokio::test]
async fn test_forbid_delete_builtin_policy() {
    ensure_builtins_seeded().await;
    let service = SelectionPolicyService::instance().expect("service init");
    let ctx = ExecutionContext::local_default();

    // 尝试删除内置策略
    let err = service
        .delete(&ctx, "ozon-balanced-v1")
        .await
        .expect_err("delete builtin should fail");
    let err_msg = err.to_string();
    assert!(
        err_msg.contains("禁止") || err_msg.contains("内置") || err_msg.contains("预置"),
        "error should forbid builtin deletion: {}",
        err_msg
    );
}

#[tokio::test]
async fn test_create_forbids_builtin_flag() {
    ensure_builtins_seeded().await;
    let service = SelectionPolicyService::instance().expect("service init");
    let ctx = ExecutionContext::local_default();

    // 尝试创建带 builtin=true 的策略
    let mut policy = valid_policy("test-forbid-builtin");
    policy.builtin = true;

    let err = service
        .create(&ctx, policy)
        .await
        .expect_err("create with builtin=true should fail");
    let err_msg = err.to_string();
    assert!(
        err_msg.contains("builtin") || err_msg.contains("false") || err_msg.contains("伪造"),
        "error should forbid builtin flag: {}",
        err_msg
    );
}

#[tokio::test]
async fn test_list_includes_builtin_and_custom() {
    ensure_builtins_seeded().await;
    let service = SelectionPolicyService::instance().expect("service init");
    let ctx = ExecutionContext::local_default();

    // 导入一个自定义策略
    let raw = valid_policy("test-list-custom")
        .to_json_pretty()
        .expect("序列化策略");
    let _ = service
        .import(&ctx, &raw, KNOWN_PLUGINS)
        .await
        .expect("import custom");

    // 列出所有策略（内置 + 自定义）
    let all = service.list(&ctx, Some("ozon")).await.expect("list all");
    let builtin_count = all.iter().filter(|r| r.policy.builtin).count();
    let custom_count = all.iter().filter(|r| !r.policy.builtin).count();

    assert!(
        builtin_count >= 3,
        "should have at least 3 builtin policies"
    );
    assert!(custom_count >= 1, "should have at least 1 custom policy");
}

#[tokio::test]
async fn test_export_nonexistent_returns_error() {
    ensure_builtins_seeded().await;
    let service = SelectionPolicyService::instance().expect("service init");
    let ctx = ExecutionContext::local_default();

    let err = service
        .export(&ctx, "nonexistent-policy-id")
        .await
        .expect_err("export should fail");
    let err_msg = err.to_string();
    assert!(
        err_msg.contains("不存在") || err_msg.contains("not found"),
        "error should mention not found: {}",
        err_msg
    );
}

#[tokio::test]
async fn test_delete_nonexistent_returns_error() {
    ensure_builtins_seeded().await;
    let service = SelectionPolicyService::instance().expect("service init");
    let ctx = ExecutionContext::local_default();

    let err = service
        .delete(&ctx, "nonexistent-policy-id")
        .await
        .expect_err("delete should fail");
    let err_msg = err.to_string();
    assert!(
        err_msg.contains("不存在") || err_msg.contains("not found"),
        "error should mention not found: {}",
        err_msg
    );
}

#[tokio::test]
async fn test_create_duplicate_custom_policy_returns_conflict() {
    ensure_builtins_seeded().await;
    let service = SelectionPolicyService::instance().expect("service init");
    let ctx = ExecutionContext::local_default();

    let id = format!("test-dup-custom-{}", std::process::id());
    let _ = service.delete(&ctx, &id).await;
    let policy = valid_policy(&id);
    service
        .create(&ctx, policy.clone())
        .await
        .expect("首次创建应成功");
    let err = service
        .create(&ctx, policy)
        .await
        .expect_err("重复创建同 ID 应返回冲突");
    assert!(matches!(err, selection_core::StoreError::Conflict(_)));
    let _ = service.delete(&ctx, &id).await;
}

#[tokio::test]
async fn test_seed_builtin_ozon_policies_is_idempotent() {
    let first = SelectionPolicyService::seed_builtin_ozon_policies()
        .await
        .expect("首次补种不应失败");
    let second = SelectionPolicyService::seed_builtin_ozon_policies()
        .await
        .expect("幂等二次补种不应失败");
    assert!(first <= 4);
    assert_eq!(second, 0, "重复补种官方模板不应产生额外写入");
}
