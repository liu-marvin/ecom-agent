//! Ozon Seller API 适配器：薄包装，委托 `crate::ozon` 现有函数（逻辑原地不变）。
use crate::adapter_port::ozon_port::{OzonError, OzonPort};
use crate::ozon;
use reqwest::Client;
use serde_json::{json, Value};

/// `/v1/description-category/tree` API 薄包装子模块。
pub mod category_tree;

/// Ozon Seller API 适配器。
///
/// 默认无状态 unit struct 用于 `factory::build_ozon()`，兼容既有 `quick_list` 等
/// 从 `shop` 参数中读取凭证的调用路径。`import_products_v3` 需要显式构造
/// `OzonApiAdapter::new(base_url, client_id, api_key)` 以携带店铺凭证。
pub struct OzonApiAdapter {
    client: Client,
    base_url: String,
    client_id: String,
    api_key: String,
}

impl Default for OzonApiAdapter {
    fn default() -> Self {
        Self {
            client: crate::egress::direct_client(),
            base_url: "https://api-seller.ozon.ru".to_string(),
            client_id: String::new(),
            api_key: String::new(),
        }
    }
}

impl OzonApiAdapter {
    /// 使用指定凭证构造适配器（用于 /v3/product/import 批量上架）。
    pub fn new(base_url: String, client_id: String, api_key: String) -> Self {
        Self {
            client: crate::egress::direct_client(),
            base_url,
            client_id,
            api_key,
        }
    }

    fn headers(&self) -> reqwest::header::HeaderMap {
        let mut h = reqwest::header::HeaderMap::new();
        if let Ok(v) = self.client_id.parse() {
            h.insert("Client-Id", v);
        }
        if let Ok(v) = self.api_key.parse() {
            h.insert("Api-Key", v);
        }
        if let Ok(v) = "application/json".parse() {
            h.insert("Content-Type", v);
        }
        h
    }

    /// 通用 POST：校验凭证 → 请求 → 非 2xx 落 error 日志并转 `OzonError::Api`。
    async fn post_json(&self, path: &str, body: &Value) -> Result<Value, OzonError> {
        if self.client_id.is_empty() || self.api_key.is_empty() {
            return Err(OzonError::Auth("client_id 或 api_key 未配置".to_string()));
        }
        let resp = self
            .client
            .post(format!("{}{}", self.base_url, path))
            .headers(self.headers())
            .json(body)
            .send()
            .await
            .map_err(|e| OzonError::Network(e.to_string()))?;
        let status = resp.status();
        let data: Value = resp
            .json()
            .await
            .map_err(|e| OzonError::Parse(e.to_string()))?;
        if !status.is_success() {
            log::error!(
                "[Ozon] {} 失败 | HTTP {} | body={}",
                path,
                status.as_u16(),
                data
            );
            return Err(OzonError::Api(data));
        }
        Ok(data)
    }

    /// v4/v5 系列接口共用的分页 filter：单批最多 100 个 offer_id。
    /// `visibility=ALL` 是必须的，否则审核中/被拒的商品会被过滤掉，
    /// 而那正是「错误 / 卡片有缺陷」最需要回写的对象。
    fn paged_filter(offer_ids: &[String]) -> Value {
        json!({
            "filter": {
                "offer_id": offer_ids,
                "product_id": [],
                "visibility": "ALL"
            },
            "limit": 100,
            "cursor": ""
        })
    }
}

#[async_trait::async_trait]
impl OzonPort for OzonApiAdapter {
    async fn quick_list(&self, product: &Value, shop: &Value) -> Value {
        ozon::ozon_quick_list(product, shop).await
    }

    async fn edit_list(&self, product: &Value, shop: &Value) -> Value {
        // 当前无调用方（未来功能），委托现有函数保持接口完整。
        ozon::ozon_edit_list(product, shop).await
    }

    async fn commission_rate(&self, category_id: i64, shop: &Value) -> Value {
        // 当前无调用方；活的佣金路径在 commission_service → tariff。
        ozon::commission_rate(category_id, shop).await
    }

    async fn ad_fee_rate(&self, category_id: i64, shop: &Value) -> Value {
        // 当前无调用方。
        ozon::ad_fee_rate(category_id, shop).await
    }

    fn extract_category_id_from_url(&self, url: &str) -> Option<i64> {
        ozon::extract_category_id_from_url(url)
    }

    /// 批量导入/更新商品（/v3/product/import）。
    ///
    /// 请求体：`{ "items": [...] }`，每个 item 需包含 offer_id / name / description_category_id 等字段。
    /// 成功响应：`{ "task_id": 123456 }`，需后续轮询 `/v1/product/import/info` 确认结果。
    async fn import_products_v3(&self, items: Vec<Value>) -> Result<Value, OzonError> {
        if self.client_id.is_empty() || self.api_key.is_empty() {
            return Err(OzonError::Auth("client_id 或 api_key 未配置".to_string()));
        }
        if items.is_empty() {
            return Err(OzonError::Other("items 为空".to_string()));
        }
        let body = json!({ "items": items });
        let resp = self
            .client
            .post(format!("{}/v3/product/import", self.base_url))
            .headers(self.headers())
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
            // 401/403 与 400 的区别必须留在日志里：前者是凭证/权限，改 payload 无济于事。
            log::error!(
                "[Ozon] /v3/product/import 失败 | HTTP {} | items={} | body={}",
                status.as_u16(),
                items.len(),
                data
            );
            return Err(OzonError::Api(data));
        }
        Ok(data)
    }

    /// 卖家主体/合同信息（POST /v1/seller/info）。
    async fn seller_info(&self) -> Result<Value, OzonError> {
        self.post_json("/v1/seller/info", &json!({})).await
    }

    /// 导入任务逐条结果（POST /v1/product/import/info）。
    async fn import_info(&self, task_id: i64) -> Result<Value, OzonError> {
        self.post_json("/v1/product/import/info", &json!({ "task_id": task_id }))
            .await
    }

    /// 类目属性 schema（POST /v1/description-category/attribute），返回 Ozon 原始响应。
    async fn category_attributes(
        &self,
        description_category_id: i64,
        type_id: i64,
    ) -> Result<Value, OzonError> {
        self.post_json(
            "/v1/description-category/attribute",
            &json!({
                "description_category_id": description_category_id,
                "type_id": type_id,
                "language": "DEFAULT"
            }),
        )
        .await
    }

    /// 调 `POST /v1/description-category/tree` 拉取 Ozon 类目树。
    ///
    /// 从 `shop_config` 提取 `client_id` / `api_key` 构造请求头，
    /// 委托 [`category_tree::fetch_description_category_tree`] 执行实际 HTTP 调用。
    /// `language` 透传给请求体 `{"language": ...}`（DEFAULT=俄文 / ZH_HANS=简体中文）。
    async fn description_category_tree(
        &self,
        shop_config: &Value,
        language: &str,
    ) -> Result<Value, OzonError> {
        let client_id = shop_config
            .get("client_id")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        let api_key = shop_config
            .get("api_key")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        if client_id.is_empty() || api_key.is_empty() {
            return Err(OzonError::Auth(
                "shop_config 中 client_id 或 api_key 未配置".to_string(),
            ));
        }
        let mut headers = reqwest::header::HeaderMap::new();
        if let Ok(v) = client_id.parse() {
            headers.insert("Client-Id", v);
        }
        if let Ok(v) = api_key.parse() {
            headers.insert("Api-Key", v);
        }
        if let Ok(v) = "application/json".parse() {
            headers.insert("Content-Type", v);
        }
        category_tree::fetch_description_category_tree(
            &self.client,
            &self.base_url,
            headers,
            language,
        )
        .await
    }

    async fn product_info_list(&self, offer_ids: &[String]) -> Result<Value, OzonError> {
        self.post_json(
            "/v3/product/info/list",
            &json!({ "offer_id": offer_ids, "product_id": [], "sku": [] }),
        )
        .await
    }

    async fn product_rating_by_sku(&self, skus: &[String]) -> Result<Value, OzonError> {
        self.post_json("/v1/product/rating-by-sku", &json!({ "skus": skus }))
            .await
    }

    async fn product_prices(&self, offer_ids: &[String]) -> Result<Value, OzonError> {
        self.post_json("/v5/product/info/prices", &Self::paged_filter(offer_ids))
            .await
    }

    async fn product_stocks(&self, offer_ids: &[String]) -> Result<Value, OzonError> {
        self.post_json("/v4/product/info/stocks", &Self::paged_filter(offer_ids))
            .await
    }

    async fn warehouse_list(&self, limit: i64, cursor: &str) -> Result<Value, OzonError> {
        self.post_json(
            "/v2/warehouse/list",
            &json!({ "limit": limit.clamp(1, 200), "cursor": cursor }),
        )
        .await
    }

    async fn update_stocks(&self, stocks: &Value) -> Result<Value, OzonError> {
        self.post_json("/v2/products/stocks", &json!({ "stocks": stocks }))
            .await
    }

    async fn carriage_delivery_list(&self, body: &Value) -> Result<Value, OzonError> {
        self.post_json("/v2/carriage/delivery/list", body).await
    }

    async fn carriage_create(&self, body: &Value) -> Result<Value, OzonError> {
        self.post_json("/v1/carriage/create", body).await
    }

    async fn carriage_approve(&self, body: &Value) -> Result<Value, OzonError> {
        self.post_json("/v1/carriage/approve", body).await
    }

    async fn carriage_cancel(&self, body: &Value) -> Result<Value, OzonError> {
        self.post_json("/v1/carriage/cancel", body).await
    }

    async fn carriage_get(&self, body: &Value) -> Result<Value, OzonError> {
        self.post_json("/v1/carriage/get", body).await
    }

    async fn carriage_pass_create(&self, body: &Value) -> Result<Value, OzonError> {
        self.post_json("/v1/carriage/pass/create", body).await
    }

    async fn carriage_container_labels(&self, body: &Value) -> Result<Value, OzonError> {
        self.post_json("/v2/posting/fbs/act/get-container-labels", body)
            .await
    }
}
