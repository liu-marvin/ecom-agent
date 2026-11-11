//! Ozon /v3/product/import 适配器测试。
use ai_tool_core::adapter_port::adapters::ozon_api::OzonApiAdapter;
use ai_tool_core::adapter_port::ozon_port::OzonPort;
use serde_json::json;

#[tokio::test]
async fn test_import_products_v3_without_auth_returns_error() {
    let port = OzonApiAdapter::default();
    let res = port
        .import_products_v3(vec![json!({"offer_id": "APT1"})])
        .await;
    assert!(res.is_err(), "未配置凭证时应返回错误");
    let err = res.unwrap_err().to_string();
    assert!(
        err.contains("client_id") || err.contains("api_key"),
        "错误信息应提示凭证未配置: {}",
        err
    );
}
