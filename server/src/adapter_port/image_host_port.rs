//! 图床抽象端口：上传图片字节，返回公开 URL。
//!
//! AI 生成的图片需要先落到公开图床，再作为 `images` 提交到 Ozon。
use async_trait::async_trait;

/// 图床上传错误。
#[derive(Debug)]
pub enum ImageHostError {
    UploadFailed(String),
}

impl std::fmt::Display for ImageHostError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ImageHostError::UploadFailed(s) => write!(f, "图片上传失败: {}", s),
        }
    }
}

impl std::error::Error for ImageHostError {}

/// 图床端口。
#[async_trait]
pub trait ImageHostPort: Send + Sync {
    /// 上传图片字节，返回可公开访问的 URL。
    async fn upload_image(&self, bytes: Vec<u8>, filename: &str) -> Result<String, ImageHostError>;
}
