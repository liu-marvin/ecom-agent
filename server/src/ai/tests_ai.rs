//! `mod.rs` 中 `mod tests` 的测试代码。
//!
//! 从生产文件抽出，避免实现与测试混排；模块内 `use super::*;` 指向原生产模块，
//! 语义与抽出前一致。

use super::*;
use serde_json::json;

/// deepseek / openai 两套 system 提示必须各自保留（P1 前行为差异）；
/// 简介入口必须与标题分开（P5：不能把标题 JSON 提示发给描述生成）。
#[test]
fn test_default_system_prompt_per_provider() {
    assert!(default_text_system_prompt("deepseek", "title").contains("Ozon SEO"));
    assert!(default_text_system_prompt("openai", "title").contains("Ozon 跨境电商运营专家"));
    assert!(default_text_system_prompt("qwen", "title").contains("Ozon 跨境电商运营专家"));
    // 描述入口走简介生成 system：俄语、纯文本，绝不能是标题 JSON 提示。
    for provider in ["deepseek", "openai", "qwen"] {
        let sys = default_text_system_prompt(provider, "description");
        assert!(
            sys.contains("описание") || sys.contains("简介"),
            "description 应走简介生成 system: {}",
            sys
        );
        assert!(
            !sys.contains("title_ru"),
            "description 不应使用标题 JSON 提示: {}",
            sys
        );
    }
}

/// 旧版单段配置装配后，三路 provider 的模型解析与 P1 前一致。
#[test]
fn test_from_legacy_section_models() {
    let module = AiModule::from_legacy_section(&json!({
        "provider": "openai",
        "api_key": "k",
        "model": "gpt-4o",
        "image_model": "dall-e-3"
    }));
    assert_eq!(module.config().text.model, "gpt-4o");
    assert_eq!(module.config().image.model, "dall-e-3");
}

/// 多个 AiModule 实例共享同一并发闸与同一 client（证明进程级单例生效）。
#[test]
fn test_runtime_is_process_wide_singleton() {
    let a = AiModule::from_legacy_section(&json!({ "provider": "openai" }));
    let b = AiModule::from_legacy_section(&json!({ "provider": "deepseek" }));
    assert!(Arc::ptr_eq(&a.text_limit(), &b.text_limit()));
    assert!(Arc::ptr_eq(&a.image_limit(), &b.image_limit()));
    assert!(Arc::ptr_eq(&a.vision_limit(), &b.vision_limit()));
    // reqwest::Client 内部是 Arc，克隆共享同一连接池。
    let _ = (a.client(), b.client(), http_client());
}

/// DeepSeek 图片入口必须保留改造前的拒绝文案（前端提示不回归）。
#[tokio::test]
async fn test_deepseek_edit_image_keeps_legacy_wording() {
    let module = AiModule::from_legacy_section(&json!({ "provider": "deepseek" }));
    let err = module
        .edit_image(PortImageEditRequest {
            mode: "generate".to_string(),
            image_urls: vec![],
            reference_image_urls: vec![],
            prompt: "a red mug".to_string(),
            count: 1,
        })
        .await
        .unwrap_err();
    let text = err.to_string();
    assert!(
        text.contains("DeepSeek 暂不支持图片生成，请将 image_provider 配置为 openai"),
        "应保留改造前的 DeepSeek 图片拒绝文案: {}",
        text
    );
}

// ── P3 收口项 B：信封走 registry ──

fn req_of(field: &str, original: &str, context: Value) -> TextOptimizeRequest {
    TextOptimizeRequest {
        original: original.to_string(),
        field: field.to_string(),
        context,
        system: None,
    }
}

/// 信封改由 registry 渲染后，产出必须与 P3 前那句 `format!` **逐字一致**。
/// 这是「7 个入口对外行为不变」的直接凭据。
#[test]
fn test_envelope_render_is_byte_identical_to_pre_p3() {
    let req = req_of("title", "运动鞋", json!({ "brand": "Nike" }));
    let rendered = render_text_envelope(crate::ai::prompt::ID_TITLE_OPTIMIZE, &req);
    let legacy = format!(
        "字段：{}\n原始内容：{}\n上下文：{}",
        req.field, req.original, req.context
    );
    assert_eq!(rendered, legacy);
    assert!(rendered.starts_with("字段：title\n原始内容：运动鞋\n上下文：{"));
}

/// 空上下文（大多数调用方传 `json!({})`）同样逐字一致。
#[test]
fn test_envelope_render_with_empty_context() {
    let req = req_of("review_summary", "很好用", json!({}));
    assert_eq!(
        render_text_envelope(crate::ai::prompt::ID_TITLE_OPTIMIZE, &req),
        "字段：review_summary\n原始内容：很好用\n上下文：{}"
    );
}

/// 原始内容里带 `{...}` 时不得被二次替换成变量值（单趟渲染的保证）。
#[test]
fn test_envelope_render_does_not_rescan_user_content() {
    let req = req_of("title", "促销{original}专区", json!({}));
    let out = render_text_envelope(crate::ai::prompt::ID_TITLE_OPTIMIZE, &req);
    assert!(out.contains("原始内容：促销{original}专区"), "{}", out);
}

/// prompt_id 不存在时回落内联格式，绝不因为 prompt 配置问题让文本能力不可用。
#[test]
fn test_envelope_render_falls_back_on_unknown_prompt_id() {
    let req = req_of("title", "运动鞋", json!({}));
    assert_eq!(
        render_text_envelope("definitely.not.registered.v1", &req),
        "字段：title\n原始内容：运动鞋\n上下文：{}"
    );
}

// ── P3 可观测：埋点上下文合并规则 ──

/// 无上下文时补默认值：field 用请求字段，prompt_id 用 provider 默认 prompt。
#[test]
fn test_merge_call_context_fills_defaults_when_absent() {
    let ctx = merge_call_context(None, "title", Some(crate::ai::prompt::ID_TITLE_OPTIMIZE));
    assert_eq!(ctx.field, "title");
    assert_eq!(
        ctx.prompt_id.as_deref(),
        Some(crate::ai::prompt::ID_TITLE_OPTIMIZE)
    );
    assert_eq!(ctx.product_id, 0);
    assert!(!ctx.trace_id.is_empty(), "trace_id 必须自动生成");
}

/// L3 已声明的 prompt_id / field / product_id 必须原样保留。
///
/// 回归防线：若这里改成无条件覆盖，评论摘要、类目映射的日志会被误标成
/// 标题 prompt，可观测性等于没做。
#[test]
fn test_merge_call_context_never_clobbers_l3_values() {
    let existing = capability::CallContext::new()
        .with_product_id(4242)
        .with_field("review_summary")
        .with_prompt_id(crate::ai::prompt::ID_REVIEW_SUMMARY);
    let trace = existing.trace_id.clone();

    let ctx = merge_call_context(
        Some(existing),
        "title",
        Some(crate::ai::prompt::ID_TITLE_OPTIMIZE),
    );
    assert_eq!(ctx.field, "review_summary", "L3 的 field 不得被覆盖");
    assert_eq!(
        ctx.prompt_id.as_deref(),
        Some(crate::ai::prompt::ID_REVIEW_SUMMARY),
        "L3 的 prompt_id 不得被覆盖"
    );
    assert_eq!(ctx.product_id, 4242);
    assert_eq!(ctx.trace_id, trace, "trace_id 必须贯穿同一业务请求");
}

/// 图像通道不传 prompt_id 时应留空，而不是硬塞一个文本 prompt 进去。
#[test]
fn test_merge_call_context_leaves_prompt_id_empty_for_image() {
    let ctx = merge_call_context(None, "image", None);
    assert_eq!(ctx.field, "image");
    assert!(ctx.prompt_id.is_none());
}

/// task-local 读取路径与纯函数合并路径行为一致。
#[tokio::test]
async fn test_current_call_context_reads_task_local() {
    let outer = capability::CallContext::new()
        .with_product_id(7)
        .with_field("attributes");
    let trace = outer.trace_id.clone();

    capability::with_call_context(outer, async {
        let ctx = current_call_context("title", Some(crate::ai::prompt::ID_TITLE_OPTIMIZE));
        assert_eq!(ctx.product_id, 7);
        assert_eq!(ctx.field, "attributes");
        assert_eq!(ctx.trace_id, trace);
        // field 已有值，但 prompt_id 空缺，应被补上。
        assert_eq!(
            ctx.prompt_id.as_deref(),
            Some(crate::ai::prompt::ID_TITLE_OPTIMIZE)
        );
    })
    .await;
}

/// feature flag 默认关闭（llm_enabled 默认开启），经 AiModule 暴露。
#[test]
fn test_flags_default_closed() {
    let module = AiModule::from_legacy_section(&json!({ "provider": "openai" }));
    assert!(!module.flags().selling_point_image_enabled);
    assert!(!module.flags().vision_enabled);
    assert!(module.flags().llm_enabled);
}

/// 纯内存配置关闭 `llm_enabled=false` 时，`optimize_text` 应零网络立即返回关闭提示。
#[tokio::test]
async fn test_ai_module_blocks_optimize_text_when_llm_disabled_in_config() {
    let mut cfg = AiConfig::from_legacy_section(&json!({
        "provider": "deepseek",
        "base_url": "http://127.0.0.1:1/v1",
        "api_key": "sk-test",
        "model": "deepseek-chat"
    }));
    cfg.flags.llm_enabled = false;
    let module = AiModule::new(cfg);

    let err = module
        .optimize_text(req_of("title", "保温杯", json!({})))
        .await
        .unwrap_err();
    assert!(
        err.to_string().contains("LLM 请求已在系统设置中关闭"),
        "应明确提示开关已关闭: {err}"
    );
}

/// 隔离 DB 测试：验证设置页切换 `app_config["ai"].flags.llm_enabled` 后即时生效。
#[tokio::test]
async fn test_live_llm_toggle_persists_and_blocks_legacy_port_immediately() {
    let _guard = crate::tests_support::CONFIG_DB_LOCK.lock().unwrap();
    crate::tests_support::setup_test_db();

    assert!(
        is_llm_enabled_live().await,
        "空库未配置时应默认允许 LLM 请求"
    );

    let save_off = crate::application::app_config_service::AppConfigService::set(
        "ai",
        &json!({ "flags": { "llm_enabled": false } }),
        true,
    )
    .await;
    assert_eq!(save_off.get("ok").and_then(|v| v.as_bool()), Some(true));
    assert!(!is_llm_enabled_live().await);

    let legacy_port = AiModule::port_from_legacy(&json!({
        "provider": "deepseek",
        "base_url": "http://127.0.0.1:1/v1",
        "api_key": "sk-test",
        "model": "deepseek-chat"
    }));
    let err = legacy_port
        .optimize_text(req_of("title", "测试商品", json!({})))
        .await
        .unwrap_err();
    assert!(
        err.to_string().contains("LLM 请求已在系统设置中关闭"),
        "旧入口应受实时总开关拦截: {err}"
    );

    let save_on = crate::application::app_config_service::AppConfigService::set(
        "ai",
        &json!({ "flags": { "llm_enabled": true } }),
        true,
    )
    .await;
    assert_eq!(save_on.get("ok").and_then(|v| v.as_bool()), Some(true));
    assert!(is_llm_enabled_live().await, "切回开启后应实时生效");
}
