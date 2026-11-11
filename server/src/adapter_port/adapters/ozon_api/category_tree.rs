//! Ozon `/v1/description-category/tree` API 薄包装。
//!
//! 设计依据：AI 模块一键优化设计 §1.3 / §7.6。
//! 官方契约：https://docs.ozon.ru/api/seller/zh/#operation/DescriptionCategoryAPI_GetTree
//!
//! 本模块只负责 HTTP 调用与响应透传，不做任何业务逻辑。
//! 返回 Ozon 原始 JSON（`{result: [{description_category_id, category_name, disabled, children: [...]}]}`），
//! 由 [`crate::application::ozon_category_sync_service::OzonCategorySyncService`] 递归遍历并落库。
//!
//! # 语言参数
//!
//! 官方支持 `language` 请求体字段：
//! - `"DEFAULT"` 返回俄文类目名（`category_name`）；
//! - `"ZH_HANS"` 返回简体中文类目名。
//!
//! 同步服务会分别拉取两次并按 `description_category_id` 合并，避免 AI 翻译成本。

use reqwest::header::HeaderMap;
use reqwest::Client;
use serde_json::{json, Value};

use crate::adapter_port::ozon_port::OzonError;

/// 调 Ozon `POST /v1/description-category/tree`，返回原始 JSON。
///
/// `client` / `base_url` / `headers` 由调用方（`OzonApiAdapter`）提供，
/// 本函数不构造凭证，保持纯粹的可测边界。`language` 为请求体 `{"language": ...}`。
pub async fn fetch_description_category_tree(
    client: &Client,
    base_url: &str,
    headers: HeaderMap,
    language: &str,
) -> Result<Value, OzonError> {
    let url = format!("{}/v1/description-category/tree", base_url);
    let body = json!({ "language": language });
    let resp = client
        .post(&url)
        .headers(headers)
        .json(&body)
        .send()
        .await
        .map_err(|e| OzonError::Network(e.to_string()))?;
    let status = resp.status();
    let data: Value = resp
        .json()
        .await
        .map_err(|e| OzonError::Parse(e.to_string()))?;
    if !status.is_success() {
        return Err(OzonError::Api(data));
    }
    Ok(data)
}

#[cfg(test)]
#[path = "tests_category_tree.rs"]
mod tests_category_tree;
