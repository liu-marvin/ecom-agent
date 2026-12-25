//! 对象存储图床适配器（S3 / OSS / COS 主用，ImgBB 兜底）。
//!
//! # 铁律：不引入任何新依赖
//!
//! AWS SigV4 需要 HMAC-SHA256（本仓未带 `hmac` / `sha2`），因此**不手写签名**，
//! 改用设计文档 §4.4 的方案 (a)：运营在 `image_host` 配置里直接下发一个
//! **预签名 PUT URL 模板**（含 `{key}` 占位符）。本适配器只做两件事：
//!
//! 1. 用 `reqwest` 直接 `PUT` 图片字节到模板替换后的 URL（预签名 URL 自带鉴权，
//!    无需本地签名）；
//! 2. 把同一 `key` 套到 `public_url_template` 上，得到给 Ozon 用的公开 URL 并返回。
//!
//! 这样对象存储成了「主用」通道（配置下发预签名模板即可），ImgBB 仍是兜底
//! （`factory::build_image_host` 在未配置对象存储时回落）。

use async_trait::async_trait;
use reqwest::Client;
use std::time::Duration;

use crate::adapter_port::image_host_port::{ImageHostError, ImageHostPort};

/// 对象存储适配器。
pub struct ObjectStoreAdapter {
    client: Client,
    /// 预签名 PUT URL 模板，含 `{key}` 占位符。
    put_url_template: String,
    /// 返回给 Ozon 的公开 URL 模板，含 `{key}` 占位符；缺省时回落为 put 模板。
    public_url_template: String,
}

impl ObjectStoreAdapter {
    /// 构造。
    ///
    /// - `put_url_template`：含 `{key}` 的预签名 PUT 地址（必填，否则 `factory` 会回落 ImgBB）。
    /// - `public_url_template`：图片公开可读地址模板（含 `{key}`）；为空时复用 `put_url_template`。
    pub fn new(put_url_template: String, public_url_template: String) -> Self {
        // 先算好回落值再构造，避免 `put_url_template` 被 move 后再次使用。
        let public = if public_url_template.trim().is_empty() {
            put_url_template.clone()
        } else {
            public_url_template
        };
        Self {
            client: crate::egress::direct_client(),
            put_url_template,
            public_url_template: public,
        }
    }

    /// 配置是否足以启用对象存储通道（`factory` 用它决定主用还是回落 ImgBB）。
    pub fn is_configured(put_url_template: &str) -> bool {
        !put_url_template.trim().is_empty() && put_url_template.contains("{key}")
    }

    /// 由进程级 trace_id 派生一个对象 key（避免引入 uuid 依赖）。
    fn make_key(&self, filename: &str) -> String {
        let trace = crate::ai::capability::new_trace_id();
        let prefix = &trace[..trace.len().min(8)];
        let ext = std::path::Path::new(filename)
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("jpg");
        format!("ai/{}/{}.{}", prefix, trace, ext)
    }
}

#[async_trait]
impl ImageHostPort for ObjectStoreAdapter {
    async fn upload_image(&self, bytes: Vec<u8>, filename: &str) -> Result<String, ImageHostError> {
        let key = self.make_key(filename);
        let put_url = self.put_url_template.replace("{key}", &key);
        let public_url = self.public_url_template.replace("{key}", &key);

        let resp = self
            .client
            .put(&put_url)
            .header("Content-Type", "application/octet-stream")
            .timeout(Duration::from_secs(60))
            .body(bytes)
            .send()
            .await
            .map_err(|e| ImageHostError::UploadFailed(e.to_string()))?;

        if !resp.status().is_success() {
            let status = resp.status().as_u16();
            let detail = resp.text().await.unwrap_or_else(|_| String::new());
            return Result::Err(ImageHostError::UploadFailed(format!(
                "HTTP {}: {}",
                status,
                if detail.is_empty() {
                    "upload failed".to_string()
                } else {
                    detail
                }
            )));
        }

        Result::Ok(public_url)
    }
}

#[cfg(test)]
#[path = "tests_object_store_image_host_adapter.rs"]
mod tests_object_store_image_host_adapter;
