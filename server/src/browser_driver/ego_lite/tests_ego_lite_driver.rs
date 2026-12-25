//! EgoLiteDriver 返回格式适配单测：桥接器裸结果 → Electron 契约格式。

use super::*;
use crate::browser_driver::ego_lite::session_exec::{
    SessionRequest, SessionResponse, SessionTransport,
};
use async_trait::async_trait;
use serde_json::json;
use std::sync::Arc;

/// 按 cmd 返回预设的裸结果，用于验证 EgoLiteDriver 的包装逻辑。
struct ScriptedTransport {
    result: serde_json::Value,
}

#[async_trait]
impl SessionTransport for ScriptedTransport {
    async fn send_and_recv(&self, req: &SessionRequest) -> Result<SessionResponse> {
        Ok(SessionResponse {
            id: req.id,
            ok: true,
            result: self.result.clone(),
            error: None,
        })
    }
    async fn restart(&self) -> Result<()> {
        Ok(())
    }
    async fn close(&self) -> Result<()> {
        Ok(())
    }
}

fn driver_returning(result: serde_json::Value) -> EgoLiteDriver {
    let exec = Arc::new(SessionExecutor::new(
        Arc::new(ScriptedTransport { result }),
        1000,
    ));
    EgoLiteDriver::with_executor(BrowserDriverConfig::default(), exec)
}

#[tokio::test]
async fn collect_once_wraps_bare_array_into_items() {
    // 桥接器返回裸数组（stage1_collect.js 的求值结果）
    let driver = driver_returning(json!([
        { "sku": 123, "title": "t", "price": 10.0 },
        { "sku": 456, "title": "t2", "price": 20.0 }
    ]));
    let out = driver.collect_once().await.unwrap();
    assert_eq!(out["count"].as_u64().unwrap(), 2);
    assert_eq!(out["items"].as_array().unwrap().len(), 2);
    assert_eq!(out["items"][0]["sku"].as_u64().unwrap(), 123);
}

#[tokio::test]
async fn collect_once_passes_through_prewrapped_items() {
    let driver = driver_returning(json!({ "items": [{"sku": 1}], "count": 1 }));
    let out = driver.collect_once().await.unwrap();
    assert_eq!(out["count"].as_u64().unwrap(), 1);
}

#[tokio::test]
async fn enrich_maozi_panel_wraps_bare_object_into_panel_data() {
    let driver = driver_returning(json!({ "sku-1": { "monthly_sales": 10 } }));
    let out = driver.enrich_maozi_panel().await.unwrap();
    assert!(
        out.get("panelData").is_some(),
        "必须包成 panelData，实际 {}",
        out
    );
    assert_eq!(
        out["panelData"]["sku-1"]["monthly_sales"].as_u64().unwrap(),
        10
    );
}

#[tokio::test]
async fn source_extract_detail_passes_through_bare_object() {
    // ElectronDriver 已解包 result，trait 返回裸探针对象；再包一层 {result} 会让
    // from_detail_json 读不到 price_text → 误判空壳。故必须原样透传。
    let driver = driver_returning(json!({ "sku": "x", "price_text": "¥5.00" }));
    let out = driver.source_extract_detail().await.unwrap();
    assert!(out.get("result").is_none(), "不能再包 result，实际 {}", out);
    assert_eq!(out["price_text"].as_str().unwrap(), "¥5.00");
}

#[tokio::test]
async fn pdd_extract_detail_passes_through_bare_object() {
    let driver = driver_returning(json!({ "sku": "p", "price_text": "¥7.00" }));
    let out = driver.pdd_source_extract_detail().await.unwrap();
    assert!(out.get("result").is_none(), "不能再包 result，实际 {}", out);
    assert_eq!(out["price_text"].as_str().unwrap(), "¥7.00");
}
