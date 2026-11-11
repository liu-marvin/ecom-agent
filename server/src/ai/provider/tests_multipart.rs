//! `multipart.rs` 中 `mod tests` 的测试代码。
//!
//! 从生产文件抽出，避免实现与测试混排；模块内 `use super::*;` 指向原生产模块，
//! 语义与抽出前一致。

use super::*;

fn as_text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).to_string()
}

#[test]
fn test_text_part_wire_format() {
    let mut f = MultipartForm::with_boundary("BOUND");
    f.text("model", "gpt-image-1");
    assert_eq!(
        as_text(&f.finish()),
        "--BOUND\r\nContent-Disposition: form-data; name=\"model\"\r\n\r\ngpt-image-1\r\n--BOUND--\r\n"
    );
}

#[test]
fn test_file_part_carries_filename_and_type() {
    let mut f = MultipartForm::with_boundary("B");
    f.file("image", "src.png", "image/png", &[0x89, 0x50]);
    let out = f.finish();
    let text = as_text(&out);
    assert!(
        text.contains("name=\"image\"; filename=\"src.png\""),
        "{}",
        text
    );
    assert!(text.contains("Content-Type: image/png"), "{}", text);
    // 二进制字节必须原样落在体内（不做 base64）。
    assert!(out.windows(2).any(|w| w == [0x89, 0x50]));
}

#[test]
fn test_multiple_parts_and_counts() {
    let mut f = MultipartForm::with_boundary("B");
    assert!(f.is_empty());
    f.text("model", "m");
    f.text("prompt", "p");
    f.file("image", "a.jpg", "image/jpeg", b"xx");
    assert_eq!(f.len(), 3);
    let text = as_text(&f.finish());
    assert_eq!(
        text.matches("--B\r\n").count(),
        3,
        "每个 part 一个前置分隔符"
    );
    assert!(text.ends_with("--B--\r\n"), "必须有收尾分隔符");
}

/// `finish` 不消费 self，重试时可重复取用且结果一致。
#[test]
fn test_finish_is_repeatable() {
    let mut f = MultipartForm::with_boundary("B");
    f.text("a", "1");
    assert_eq!(f.finish(), f.finish());
}

#[test]
fn test_sanitize_blocks_header_injection() {
    let mut f = MultipartForm::with_boundary("B");
    f.file("image", "a\r\nX-Evil: 1.png", "image/png", b"z");
    let text = as_text(&f.finish());
    assert!(!text.contains("X-Evil: 1\r\n"), "换行必须被剥离: {}", text);
    assert!(text.contains("filename=\"aX-Evil: 1.png\""), "{}", text);
}

#[test]
fn test_content_type_header_includes_boundary() {
    let f = MultipartForm::with_boundary("XYZ");
    assert_eq!(f.content_type(), "multipart/form-data; boundary=XYZ");
}

#[test]
fn test_random_boundaries_do_not_collide() {
    assert_ne!(
        MultipartForm::new().boundary().to_string(),
        MultipartForm::new().boundary().to_string()
    );
}

#[test]
fn test_guess_image_mime() {
    assert_eq!(guess_image_mime("a.png"), "image/png");
    assert_eq!(guess_image_mime("a.JPG"), "image/jpeg");
    assert_eq!(guess_image_mime("a.jpeg"), "image/jpeg");
    assert_eq!(guess_image_mime("a.webp"), "image/webp");
    assert_eq!(guess_image_mime("noext"), "image/png");
}
