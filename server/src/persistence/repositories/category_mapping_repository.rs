//! 类目映射 Repository。
use async_trait::async_trait;
use serde_json::{json, Value};

use crate::persistence::blocking;
use crate::persistence::error::PersistenceError;

#[async_trait]
pub trait CategoryMappingRepository: Send + Sync {
    async fn upsert(mapping: &Value) -> Result<(), PersistenceError>;
    async fn find_by_source(source: &str) -> Result<Option<Value>, PersistenceError>;
    async fn list() -> Result<Vec<Value>, PersistenceError>;
}

pub struct RusqliteCategoryMappingRepository;

#[async_trait]
impl CategoryMappingRepository for RusqliteCategoryMappingRepository {
    async fn upsert(mapping: &Value) -> Result<(), PersistenceError> {
        let source = mapping
            .get("source_category")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        let cat_id = mapping
            .get("description_category_id")
            .and_then(|v| v.as_i64())
            .unwrap_or(0);
        let type_id = mapping.get("type_id").and_then(|v| v.as_i64()).unwrap_or(0);
        let confidence = mapping
            .get("confidence")
            .and_then(|v| v.as_f64())
            .unwrap_or(0.0);
        let manual = mapping
            .get("manual_confirmed")
            .and_then(|v| v.as_bool())
            .unwrap_or(false) as i32;
        blocking::execute_vals_result(
            "INSERT INTO category_mappings (source_category,description_category_id,type_id,confidence,manual_confirmed) VALUES (?,?,?,?,?) ON CONFLICT(source_category) DO UPDATE SET description_category_id=excluded.description_category_id, type_id=excluded.type_id, confidence=excluded.confidence, manual_confirmed=excluded.manual_confirmed".to_string(),
            vec![
                json!(source),
                json!(cat_id),
                json!(type_id),
                json!(confidence),
                json!(manual),
            ],
        ).await?;
        Ok(())
    }

    async fn find_by_source(source: &str) -> Result<Option<Value>, PersistenceError> {
        Ok(blocking::get_one_vals(
            "SELECT * FROM category_mappings WHERE source_category=?".to_string(),
            vec![json!(source)],
        )
        .await?)
    }

    async fn list() -> Result<Vec<Value>, PersistenceError> {
        Ok(blocking::query_vals(
            "SELECT * FROM category_mappings ORDER BY source_category".to_string(),
            vec![],
        )
        .await?)
    }
}
