//! AI provider / ImgBB 适配器构造与基础行为测试（不触发真实网络请求）。
//!
//! **P1（抽象收敛）更新**：原 `OpenAiAdapter` / `DeepSeekTextAdapter` 两套重复的
//! HTTP 适配器已删除，实现统一收敛到 `ai::AiModule` + `ai::provider::*`。
//! 本测试相应改为直接验证新 provider，断言语义与改造前保持一致：
//! - DALL-E 3 的 `n` 钳位为 1；
//! - DeepSeek 配置下图片接口明确拒绝，且错误文案仍点名 DeepSeek；
//! - 无有效 Key 时返回 Err 而非 panic。
use ai_tool_core::adapter_port::adapters::imgbb_image_host_adapter::ImgbbAdapter;
use ai_tool_core::adapter_port::ai_port::{AiPort, ImageEditRequest, TextOptimizeRequest};
use ai_tool_core::adapter_port::image_host_port::ImageHostPort;
use ai_tool_core::ai::AiModule;
use serde_json::json;

/// 验证 OpenAI 通道可被构造，且 DALL-E 3 的张数钳位逻辑保持不变。
#[tokio::test]
async fn test_openai_provider_construction_and_image_count() {
    let module = AiModule::from_legacy_section(&json!({
        "provider": "openai",
        "api_key": "sk-test",
        "base_url": "https://api.openai.com/v1",
        "model": "gpt-4o-mini",
        "image_model": "dall-e-3"
    }));

    // DALL-E 3 只能 n=1，因此即使请求 5 张，内部也钳位为 1。
    assert_eq!(
        module.image().resolve_count(5),
        1,
        "dall-e-3 应把张数钳位为 1"
    );

    // 发起请求会失败（key 无效），但请求体能正常构造、不应 panic。
    let req = ImageEditRequest {
        mode: "generate".to_string(),
        image_urls: vec![],
        reference_image_urls: vec![],
        prompt: "a red mug on white background".to_string(),
        count: 5,
    };
    let res = module.edit_image(req).await;
    assert!(res.is_err());
}

/// 验证 DeepSeek 配置由工厂正确分派：文本可进，图片会明确拒绝。
#[tokio::test]
async fn test_factory_deepseek_text_only() {
    let cfg = json!({
        "provider": "deepseek",
        "api_key": "sk-test",
        "base_url": "https://api.deepseek.com/v1",
        "text_model": "deepseek-chat"
    });
    let ai = ai_tool_core::adapter_port::factory::build_ai(&cfg);
    let req = TextOptimizeRequest {
        original: "无线蓝牙耳机".to_string(),
        field: "title".to_string(),
        context: json!({"category": "耳机"}),
        system: None,
    };
    // 无真实 key，预期网络/鉴权错误。
    let res = ai.optimize_text(req).await;
    assert!(res.is_err());

    let img_req = ImageEditRequest {
        mode: "generate".to_string(),
        image_urls: vec![],
        reference_image_urls: vec![],
        prompt: "a red mug".to_string(),
        count: 1,
    };
    let img_res = ai.edit_image(img_req).await;
    assert!(img_res.is_err());
    let err = img_res.unwrap_err().to_string();
    assert!(
        err.contains("DeepSeek"),
        "DeepSeek 应明确返回不支持图片生成的错误: {}",
        err
    );
}

/// ImgBB 适配器构造正常，且空 key 上传会失败（不触发真实网络亦可验证路径）。
#[tokio::test]
async fn test_imgbb_adapter_construction() {
    let host = ImgbbAdapter::new("".to_string());
    let res = host.upload_image(vec![0x89, 0x50], "test.png").await;
    assert!(res.is_err());
}
