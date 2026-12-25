//! Ozon 提交日志 Repository。
use async_trait::async_trait;
use serde_json::{json, Value};

use crate::persistence::blocking;
use crate::persistence::error::PersistenceError;

#[async_trait]
pub trait ListingUploadLogRepository: Send + Sync {
    async fn insert(log: &Value) -> Result<i64, PersistenceError>;
}

pub struct RusqliteListingUploadLogRepository;

#[async_trait]
impl ListingUploadLogRepository for RusqliteListingUploadLogRepository {
    async fn insert(log: &Value) -> Result<i64, PersistenceError> {
        let now = chrono::Local::now().to_rfc3339();
        let params = vec![
            log.get("draft_id").cloned().unwrap_or(json!(0)),
            log.get("shop_id").cloned().unwrap_or(json!(0)),
            log.get("offer_id").cloned().unwrap_or(json!("")),
            log.get("request_payload").cloned().unwrap_or(json!({})),
            log.get("response_payload").cloned().unwrap_or(json!({})),
            log.get("status").cloned().unwrap_or(json!("")),
            log.get("error_code").cloned().unwrap_or(json!("")),
            json!(now),
        ];
        blocking::execute_vals_result(
            "INSERT INTO listing_upload_logs (draft_id,shop_id,offer_id,request_payload,response_payload,status,error_code,created_at) VALUES (?,?,?,?,?,?,?,?)".to_string(),
            params,
        ).await
    }
}
