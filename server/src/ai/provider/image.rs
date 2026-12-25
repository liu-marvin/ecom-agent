//! 图像 Provider：在 [`OpenAiCompatProvider`] 之上封装图像生成 / 编辑能力。
//!
//! # P4 · `edit` 已做实
//!
//! P1–P3 期间 `edit` 一律委托到 `images/generations`，`image_urls` /
//! `reference_image_urls` / `mode` 三字段接了但未使用（现状缺口 §1.2#2）。
//! P4 把这条链路补完：
//!
//! | 入参 | P1–P3 | P4 |
//! |------|-------|-----|
//! | 有 `image_urls` / `reference_image_urls` | 忽略，走 generations | 下载字节 → `images/edits`（multipart） |
//! | 一张图都没有 | 走 generations | 走 generations（**行为不变**） |
//!
//! 因此外部行为对「纯文生图」调用方零变化，对「带图」调用方才真正生效——
//! 这正是 P4「新能力不回归旧行为」的要求。
//!
//! multipart 体由 [`crate::ai::provider::multipart`] 手写编码（reqwest 的
//! `multipart` feature 未启用，打开它会引入新 crate，违反零新依赖铁律）。

use async_trait::async_trait;
use base64::Engine;
use serde_json::json;
use std::time::Duration;

use crate::ai::config::ProviderConfig;
use crate::ai::error::AiError;
use crate::ai::provider::multipart::{guess_image_mime, MultipartForm};
use crate::ai::provider::{
    extract_image_urls, ImageEditRequest, ImageGenRequest, ImageProvider, OpenAiCompatProvider,
};

/// 单张待编辑图片的下载上限（10 MB）。
///
/// 与 `application::ai_service::download_and_upload` 的阈值一致：
/// 两处都是「防止把超大图塞进内存/请求体」，阈值不一致会让用户看到自相矛盾的报错。
const MAX_IMAGE_BYTES: usize = 10 * 1024 * 1024;

/// 下载单图的超时（秒）。图床通常很快，卡住时不应拖垮整个编辑请求。
const IMAGE_FETCH_TIMEOUT_SECS: u64 = 30;

/// `images/edits` 最多携带的图片数。
///
/// OpenAI 的 `image[]` 允许多图，但每多一张就多一份体积与失败面；
/// 编辑语义上真正起作用的也就是主图 + 少量参考图。
const MAX_EDIT_IMAGES: usize = 4;

/// OpenAI 兼容图像 Provider（dall-e-3 / gpt-image-1 等）。
pub struct OpenAiImageProvider {
    inner: OpenAiCompatProvider,
}

impl OpenAiImageProvider {
    /// 基于底层 OpenAI 兼容 Provider 构造。
    pub fn new(inner: OpenAiCompatProvider) -> Self {
        Self { inner }
    }

    /// 只读访问图像通道配置。
    pub fn config(&self) -> &ProviderConfig {
        self.inner.config()
    }

    /// 计算实际请求张数。
    ///
    /// DALL-E 3 仅支持 `n=1`；其余模型钳制在 1..=4（与改造前逐字对齐）。
    pub fn resolve_count(&self, requested: usize) -> usize {
        if self.inner.config().model.starts_with("dall-e-3") {
            1
        } else {
            requested.clamp(1, 4)
        }
    }

    /// 校验该供应商是否具备图像能力。
    fn ensure_supported(&self) -> Result<(), AiError> {
        let cfg = self.inner.config();
        if !cfg.supports_image_generation() {
            // 文案与改造前 `DeepSeekTextAdapter::edit_image` 保持一致，避免前端提示回归。
            return Err(AiError::Config(format!(
                "{} 暂不支持图片生成，请将 image_provider 配置为 openai",
                cfg.provider_display()
            )));
        }
        Ok(())
    }

    /// 本次编辑请求实际要携带的图片列表（原图优先，参考图补位，去重并截断）。
    ///
    /// 抽成纯函数是为了让「哪些图会被发出去」可被单测直接断言，
    /// 而不必真的发一次 HTTP。
    pub fn collect_edit_sources(req: &ImageEditRequest) -> Vec<String> {
        let mut out: Vec<String> = Vec::with_capacity(MAX_EDIT_IMAGES);
        for url in req.image_urls.iter().chain(req.reference_image_urls.iter()) {
            let trimmed = url.trim();
            if trimmed.is_empty() || out.iter().any(|u| u == trimmed) {
                continue;
            }
            out.push(trimmed.to_string());
            if out.len() >= MAX_EDIT_IMAGES {
                break;
            }
        }
        out
    }

    /// 是否应走 `images/edits`：有任何一张可用的图就走编辑，否则回落生成。
    pub fn should_use_edits(req: &ImageEditRequest) -> bool {
        !Self::collect_edit_sources(req).is_empty()
    }

    /// 取图片字节。支持 `data:` 内联图与 `http(s)://` 远程图。
    ///
    /// 返回 `(bytes, filename)`——filename 只用于推断 MIME 与占位，不参与鉴权。
    async fn fetch_image_bytes(&self, url: &str) -> Result<(Vec<u8>, String), AiError> {
        if let Some(rest) = url.strip_prefix("data:") {
            return Self::decode_data_url(rest);
        }
        if !(url.starts_with("http://") || url.starts_with("https://")) {
            return Err(AiError::Config(format!(
                "不支持的图片地址（仅支持 http/https/data URL）: {}",
                truncate_for_log(url)
            )));
        }

        let resp = self
            .inner
            .client()
            .get(url)
            .timeout(Duration::from_secs(IMAGE_FETCH_TIMEOUT_SECS))
            .send()
            .await
            .map_err(|e| AiError::Network(format!("下载待编辑图片失败: {}", e)))?;

        let status = resp.status();
        if !status.is_success() {
            return Err(AiError::Network(format!(
                "下载待编辑图片失败: HTTP {} ({})",
                status.as_u16(),
                truncate_for_log(url)
            )));
        }

        let bytes = resp
            .bytes()
            .await
            .map_err(|e| AiError::Network(format!("读取图片字节失败: {}", e)))?;
        if bytes.len() > MAX_IMAGE_BYTES {
            return Err(AiError::Config(format!(
                "待编辑图片过大: {:.1} MB（上限 {} MB）",
                bytes.len() as f64 / 1_048_576.0,
                MAX_IMAGE_BYTES / 1_048_576
            )));
        }

        Ok((bytes.to_vec(), filename_from_url(url)))
    }

    /// 解析 `data:image/png;base64,xxxx` 形式的内联图。
    fn decode_data_url(rest: &str) -> Result<(Vec<u8>, String), AiError> {
        let comma = rest
            .find(',')
            .ok_or_else(|| AiError::Config("data URL 缺少 ',' 分隔符".to_string()))?;
        let meta = &rest[..comma];
        let payload = &rest[comma + 1..];
        if !meta.contains("base64") {
            return Err(AiError::Config(
                "data URL 仅支持 base64 编码形式".to_string(),
            ));
        }
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(payload.trim())
            .map_err(|e| AiError::Config(format!("data URL base64 解码失败: {}", e)))?;
        if bytes.len() > MAX_IMAGE_BYTES {
            return Err(AiError::Config(format!(
                "待编辑图片过大: {:.1} MB（上限 {} MB）",
                bytes.len() as f64 / 1_048_576.0,
                MAX_IMAGE_BYTES / 1_048_576
            )));
        }
        // `data:image/webp;base64` → 后缀 webp；无 MIME 时按 png 处理。
        let ext = meta
            .split(';')
            .next()
            .and_then(|m| m.rsplit('/').next())
            .filter(|e| !e.is_empty() && e.chars().all(|c| c.is_ascii_alphanumeric()))
            .unwrap_or("png");
        Ok((bytes, format!("inline.{}", ext)))
    }

    /// 组装 `images/edits` 的 multipart 表单。
    ///
    /// 字段名遵循 OpenAI 规范：`image[]`（多图）/ `image`（单图）、`prompt`、
    /// `model`、`n`、`size`。`mode` 作为附加字段传给兼容网关——OpenAI 官方会
    /// 忽略未知字段，而自建网关正需要它来区分「主体替换 / 图内文字翻译」。
    fn build_edit_form(
        &self,
        req: &ImageEditRequest,
        images: Vec<(Vec<u8>, String)>,
    ) -> MultipartForm {
        let cfg = self.inner.config();
        let mut form = MultipartForm::new();
        form.text("model", &cfg.model);
        form.text("prompt", &req.prompt);
        form.text("n", &self.resolve_count(req.count).to_string());
        form.text("size", &req.size);
        if !req.mode.trim().is_empty() {
            form.text("mode", req.mode.trim());
        }

        let multi = images.len() > 1;
        for (bytes, filename) in &images {
            let field = if multi { "image[]" } else { "image" };
            form.file(field, filename, guess_image_mime(filename), bytes);
        }
        form
    }
}

#[async_trait]
impl ImageProvider for OpenAiImageProvider {
    async fn generate(&self, req: ImageGenRequest) -> Result<Vec<String>, AiError> {
        self.ensure_supported()?;
        let cfg = self.inner.config();
        let payload = json!({
            "model": cfg.model,
            "prompt": req.prompt,
            "n": self.resolve_count(req.count),
            "size": req.size,
        });

        log::info!(
            "[AI] image 请求开始 | provider={} model={} prompt_len={}",
            cfg.provider,
            cfg.model,
            req.prompt.chars().count()
        );

        let data = self.inner.image_generations(payload).await?;
        Ok(extract_image_urls(&data))
    }

    async fn edit(&self, req: ImageEditRequest) -> Result<Vec<String>, AiError> {
        // 能力校验前置：DeepSeek 这类无图像能力的通道必须拿到明确文案，
        // 而不是先把几 MB 图片下载完再失败。
        self.ensure_supported()?;

        let sources = Self::collect_edit_sources(&req);
        if sources.is_empty() {
            // 无图 → 与 P1–P3 完全等价地回落 images/generations。
            log::debug!(
                "[AI] image edit 无输入图，回落 generations | mode={}",
                req.mode
            );
            return self
                .generate(ImageGenRequest {
                    prompt: req.prompt,
                    count: req.count,
                    size: req.size,
                })
                .await;
        }

        let cfg = self.inner.config();
        log::info!(
            "[AI] image edit 请求开始 | provider={} model={} mode={} images={} refs={} 实际携带={}",
            cfg.provider,
            cfg.model,
            req.mode,
            req.image_urls.len(),
            req.reference_image_urls.len(),
            sources.len()
        );

        let mut images: Vec<(Vec<u8>, String)> = Vec::with_capacity(sources.len());
        for url in &sources {
            images.push(self.fetch_image_bytes(url).await?);
        }

        let form = self.build_edit_form(&req, images);
        // 摘要只记 prompt 与元信息——绝不能把图片字节写进 ai_prompt_logs。
        let digest = format!(
            "[images/edits] mode={} n={} size={} images={}\nprompt: {}",
            req.mode,
            self.resolve_count(req.count),
            req.size,
            sources.len(),
            req.prompt
        );

        let data = self.inner.image_edits_multipart(&form, &digest).await?;
        Ok(extract_image_urls(&data))
    }
}

/// 由 URL 推断文件名（去掉 query / fragment），无法推断时给个安全默认值。
fn filename_from_url(url: &str) -> String {
    let no_frag = url.split('#').next().unwrap_or(url);
    let no_query = no_frag.split('?').next().unwrap_or(no_frag);
    let last = no_query.rsplit('/').next().unwrap_or("");
    if last.is_empty() || !last.contains('.') {
        return "source.png".to_string();
    }
    last.chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '.' || *c == '-' || *c == '_')
        .collect::<String>()
}

/// 日志/错误里截断超长 URL（data URL 可能几 MB）。
fn truncate_for_log(s: &str) -> String {
    const MAX: usize = 120;
    if s.chars().count() <= MAX {
        return s.to_string();
    }
    let head: String = s.chars().take(MAX).collect();
    format!("{}…", head)
}

#[cfg(test)]
#[path = "tests_image.rs"]
mod tests_image;
