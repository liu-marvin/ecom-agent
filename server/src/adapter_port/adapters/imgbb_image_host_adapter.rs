//! ImgBB 图床适配器：把图片字节以 base64 上传，返回公开 URL。
use async_trait::async_trait;
use base64::Engine;
use reqwest::Client;
use serde_json::Value;

use crate::adapter_port::image_host_port::{ImageHostError, ImageHostPort};

/// ImgBB 图床适配器。
pub struct ImgbbAdapter {
    client: Client,
    api_key: String,
}

impl ImgbbAdapter {
    pub fn new(api_key: String) -> Self {
        Self {
            client: crate::egress::direct_client(),
            api_key,
        }
    }
}

#[async_trait]
impl ImageHostPort for ImgbbAdapter {
    async fn upload_image(
        &self,
        bytes: Vec<u8>,
        _filename: &str,
    ) -> Result<String, ImageHostError> {
        let b64 = base64::engine::general_purpose::STANDARD.encode(&bytes);
        let params = [("key", self.api_key.as_str()), ("image", b64.as_str())];

        let resp = self
            .client
            .post("https://api.imgbb.com/1/upload")
            .form(&params)
            .send()
            .await
            .map_err(|e| ImageHostError::UploadFailed(e.to_string()))?;

        let status = resp.status();
        let data: Value = resp
            .json()
            .await
            .map_err(|e| ImageHostError::UploadFailed(e.to_string()))?;

        if !status.is_success() {
            let msg = data["error"]["message"]
                .as_str()
                .unwrap_or("upload failed")
                .to_string();
            return Err(ImageHostError::UploadFailed(format!(
                "HTTP {}: {}",
                status.as_u16(),
                msg
            )));
        }

        data["data"]["url"]
            .as_str()
            .map(|s| s.to_string())
            .ok_or_else(|| ImageHostError::UploadFailed("响应缺少 url".to_string()))
    }
}
