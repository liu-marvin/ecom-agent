//! `image.rs` 中 `mod tests` 的测试代码。
//!
//! 从生产文件抽出，避免实现与测试混排；模块内 `use super::*;` 指向原生产模块，
//! 语义与抽出前一致。

use super::*;
use crate::ai::config::Capability;
use reqwest::Client;
use serde_json::Value;

fn image_with(section: Value) -> OpenAiImageProvider {
    let cfg = ProviderConfig::from_value(&section, Capability::Image);
    OpenAiImageProvider::new(OpenAiCompatProvider::new(Client::new(), cfg))
}

fn openai_provider() -> OpenAiImageProvider {
    image_with(json!({ "provider": "openai", "image_model": "gpt-image-1" }))
}

fn edit_req(images: &[&str], refs: &[&str]) -> ImageEditRequest {
    ImageEditRequest {
        mode: "replace".to_string(),
        prompt: "make it pop".to_string(),
        image_urls: images.iter().map(|s| s.to_string()).collect(),
        reference_image_urls: refs.iter().map(|s| s.to_string()).collect(),
        count: 1,
        size: "1024x1024".to_string(),
    }
}

fn form_text(form: &MultipartForm) -> String {
    String::from_utf8_lossy(&form.finish()).to_string()
}

#[test]
fn test_dalle3_count_clamped_to_one() {
    let p = image_with(json!({ "provider": "openai", "image_model": "dall-e-3" }));
    assert_eq!(p.resolve_count(5), 1);
}

#[test]
fn test_dalle2_count_clamped_to_four_and_min_one() {
    let p = image_with(json!({ "provider": "openai", "image_model": "dall-e-2" }));
    assert_eq!(p.resolve_count(5), 4);
    assert_eq!(p.resolve_count(0), 1);
}

#[tokio::test]
async fn test_deepseek_image_rejected_with_legacy_wording() {
    let p = image_with(json!({ "provider": "deepseek" }));
    let err = p
        .generate(ImageGenRequest::new("a red mug", 1))
        .await
        .unwrap_err();
    assert!(
        err.message().contains("DeepSeek 暂不支持图片生成"),
        "应保留改造前的提示文案: {}",
        err.message()
    );
}

/// 能力校验必须在下载图片**之前**发生：带图的 DeepSeek 请求同样要拿到明确文案。
#[tokio::test]
async fn test_deepseek_edit_rejected_before_downloading() {
    let p = image_with(json!({ "provider": "deepseek" }));
    let err = p
        .edit(edit_req(&["https://a/1.png"], &[]))
        .await
        .unwrap_err();
    assert!(
        err.message().contains("暂不支持图片生成"),
        "{}",
        err.message()
    );
}

// ── P4：走 images/edits 还是回落 generations ──

#[test]
fn test_should_use_edits_only_when_images_present() {
    assert!(!OpenAiImageProvider::should_use_edits(&edit_req(&[], &[])));
    assert!(
        !OpenAiImageProvider::should_use_edits(&edit_req(&["  "], &[])),
        "空白 URL 不算图"
    );
    assert!(OpenAiImageProvider::should_use_edits(&edit_req(
        &["https://a/1.png"],
        &[]
    )));
    assert!(
        OpenAiImageProvider::should_use_edits(&edit_req(&[], &["https://a/ref.png"])),
        "只有参考图也应走 edits"
    );
}

#[test]
fn test_collect_edit_sources_dedups_and_puts_primary_first() {
    let req = edit_req(
        &["https://a/1.png", "https://a/1.png", "https://a/2.png"],
        &["https://a/2.png", "https://a/ref.png"],
    );
    assert_eq!(
        OpenAiImageProvider::collect_edit_sources(&req),
        vec![
            "https://a/1.png".to_string(),
            "https://a/2.png".to_string(),
            "https://a/ref.png".to_string()
        ]
    );
}

#[test]
fn test_collect_edit_sources_truncates_at_limit() {
    let urls: Vec<String> = (0..10).map(|i| format!("https://a/{}.png", i)).collect();
    let req = ImageEditRequest {
        mode: String::new(),
        prompt: "p".to_string(),
        image_urls: urls,
        reference_image_urls: vec![],
        count: 1,
        size: "1024x1024".to_string(),
    };
    assert_eq!(
        OpenAiImageProvider::collect_edit_sources(&req).len(),
        MAX_EDIT_IMAGES
    );
}

/// 无图时必须走 generations——这是 P1–P3 调用方的既有行为，不得回归。
#[tokio::test]
async fn test_edit_without_images_falls_back_to_generations() {
    let p = image_with(json!({ "provider": "deepseek" }));
    let err = p.edit(edit_req(&[], &[])).await.unwrap_err();
    // DeepSeek 通道下 generate 与 edit 报同一个能力错误，证明回落链路仍然贯通。
    assert!(err.message().contains("暂不支持图片生成"));
    assert!(!OpenAiImageProvider::should_use_edits(&edit_req(&[], &[])));
}

// ── multipart 表单组装 ──

#[test]
fn test_build_edit_form_carries_openai_fields() {
    let p = openai_provider();
    let req = edit_req(&["https://a/1.png"], &[]);
    let form = p.build_edit_form(&req, vec![(vec![1, 2, 3], "1.png".to_string())]);
    let text = form_text(&form);

    assert!(
        text.contains("name=\"model\"\r\n\r\ngpt-image-1"),
        "{}",
        text
    );
    assert!(
        text.contains("name=\"prompt\"\r\n\r\nmake it pop"),
        "{}",
        text
    );
    assert!(text.contains("name=\"n\"\r\n\r\n1"), "{}", text);
    assert!(text.contains("name=\"size\"\r\n\r\n1024x1024"), "{}", text);
    assert!(text.contains("name=\"mode\"\r\n\r\nreplace"), "{}", text);
    assert!(
        text.contains("name=\"image\"; filename=\"1.png\""),
        "单图应用 image 字段: {}",
        text
    );
    assert!(text.contains("Content-Type: image/png"), "{}", text);
}

#[test]
fn test_build_edit_form_uses_array_field_for_multiple_images() {
    let p = openai_provider();
    let req = edit_req(&["https://a/1.png", "https://a/2.jpg"], &[]);
    let form = p.build_edit_form(
        &req,
        vec![
            (vec![1], "1.png".to_string()),
            (vec![2], "2.jpg".to_string()),
        ],
    );
    let text = form_text(&form);
    assert_eq!(text.matches("name=\"image[]\"").count(), 2, "{}", text);
    assert!(text.contains("Content-Type: image/jpeg"), "{}", text);
}

#[test]
fn test_build_edit_form_omits_blank_mode() {
    let p = openai_provider();
    let mut req = edit_req(&["https://a/1.png"], &[]);
    req.mode = "   ".to_string();
    let text = form_text(&p.build_edit_form(&req, vec![(vec![1], "a.png".to_string())]));
    assert!(
        !text.contains("name=\"mode\""),
        "空 mode 不应发出: {}",
        text
    );
}

#[test]
fn test_build_edit_form_respects_dalle3_count_clamp() {
    let p = image_with(json!({ "provider": "openai", "image_model": "dall-e-3" }));
    let mut req = edit_req(&["https://a/1.png"], &[]);
    req.count = 4;
    let text = form_text(&p.build_edit_form(&req, vec![(vec![1], "a.png".to_string())]));
    assert!(
        text.contains("name=\"n\"\r\n\r\n1"),
        "dall-e-3 必须钳到 1: {}",
        text
    );
}

// ── 图片字节获取 ──

#[tokio::test]
async fn test_fetch_data_url_decodes_base64() {
    let p = openai_provider();
    // "hi" 的 base64 是 aGk=
    let (bytes, name) = p
        .fetch_image_bytes("data:image/webp;base64,aGk=")
        .await
        .unwrap();
    assert_eq!(bytes, b"hi".to_vec());
    assert_eq!(name, "inline.webp");
    assert_eq!(guess_image_mime(&name), "image/webp");
}

#[tokio::test]
async fn test_fetch_data_url_rejects_non_base64() {
    let p = openai_provider();
    let err = p
        .fetch_image_bytes("data:image/png,rawtext")
        .await
        .unwrap_err();
    assert!(err.message().contains("base64"), "{}", err.message());
}

#[tokio::test]
async fn test_fetch_rejects_unsupported_scheme() {
    let p = openai_provider();
    let err = p.fetch_image_bytes("ftp://a/1.png").await.unwrap_err();
    assert_eq!(err.code(), "CONFIG");
    assert!(
        err.message().contains("不支持的图片地址"),
        "{}",
        err.message()
    );
}

#[test]
fn test_filename_from_url_strips_query_and_fragment() {
    assert_eq!(
        filename_from_url("https://a/b/cover.png?x=1#y"),
        "cover.png"
    );
    assert_eq!(filename_from_url("https://a/b/"), "source.png");
    assert_eq!(filename_from_url("https://a/noext"), "source.png");
    assert_eq!(filename_from_url("https://a/a b.png"), "ab.png");
}

#[test]
fn test_truncate_for_log_bounds_data_urls() {
    let long = format!("data:image/png;base64,{}", "A".repeat(5000));
    let out = truncate_for_log(&long);
    assert!(out.chars().count() <= 121, "长度应受限: {}", out.len());
    assert!(out.ends_with('…'));
}
