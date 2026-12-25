//! 应用配置表 Repository：存储运行时/敏感配置，替代部分 config.json。
use crate::persistence::blocking;
use crate::persistence::error::PersistenceError;
use async_trait::async_trait;
use serde_json::Value;

#[async_trait]
pub trait AppConfigRepository: Send + Sync {
    async fn get(key: &str) -> Result<Option<Value>, PersistenceError>;
    async fn set(key: &str, value: &Value, is_encrypted: bool) -> Result<(), PersistenceError>;
    async fn list() -> Result<Vec<Value>, PersistenceError>;
}

pub struct RusqliteAppConfigRepository;

#[async_trait]
impl AppConfigRepository for RusqliteAppConfigRepository {
    async fn get(key: &str) -> Result<Option<Value>, PersistenceError> {
        let rows = blocking::query_vals(
            "SELECT * FROM app_config WHERE key=?".to_string(),
            vec![serde_json::json!(key)],
        )
        .await?;
        Ok(rows.into_iter().next())
    }

    async fn set(key: &str, value: &Value, is_encrypted: bool) -> Result<(), PersistenceError> {
        let now = chrono::Local::now().to_rfc3339();
        blocking::execute_vals_result(
            "INSERT INTO app_config (key, value, is_encrypted, updated_at) VALUES (?,?,?,?) \
             ON CONFLICT(key) DO UPDATE SET value=excluded.value, is_encrypted=excluded.is_encrypted, updated_at=excluded.updated_at".to_string(),
            vec![serde_json::json!(key), value.clone(), serde_json::json!(is_encrypted as i32), serde_json::json!(now)],
        ).await?;
        Ok(())
    }

    async fn list() -> Result<Vec<Value>, PersistenceError> {
        let rows =
            blocking::query_vals("SELECT * FROM app_config ORDER BY key".to_string(), vec![])
                .await?;
        Ok(rows)
    }
}

// —— 同步通道（T1）：供 config::load/save 等同步上下文直读 app_config 表，不走 tokio ——
//
// 这些函数直接调用 `crate::db::query_vals/execute_vals`（同步、`db().lock()` 拿
// Mutex<Connection>），可在非 async 上下文安全调用。现有 async `get/set/list`
// 保持不变（仅供 /api/app-config/* 等 async 路径使用）。

impl RusqliteAppConfigRepository {
    /// 读取 app_config 全段；每行形如
    /// `{"key":..,"value":<段JSON>,"is_encrypted":..,"updated_at":..}`。
    /// `value` 由 `db::to_json` 还原为对应 JSON 值（对象/数组），可直接拼回 config。
    pub fn list_all_blocking() -> Vec<Value> {
        crate::db::query_vals(
            "SELECT key, value, is_encrypted, updated_at FROM app_config",
            vec![],
        )
    }

    /// 读取单个段的值（已是 JSON 值，非字符串）；不存在返回 None。
    pub fn get_blocking(key: &str) -> Option<Value> {
        let rows = crate::db::query_vals(
            "SELECT key, value, is_encrypted, updated_at FROM app_config WHERE key=?",
            vec![serde_json::json!(key)],
        );
        rows.into_iter().next().map(|row| {
            let raw = row.get("value").cloned().unwrap_or(Value::Null);
            match raw {
                Value::String(s) => serde_json::from_str(&s).unwrap_or(Value::String(s)),
                other => other,
            }
        })
    }

    /// 插入或更新单段配置（幂等：冲突时仅覆盖 value/is_encrypted/updated_at）。
    /// `updated_at` 用本地 RFC3339 时间戳，与现有 async `set` 保持一致。
    pub fn upsert_blocking(key: &str, value: &Value, is_encrypted: bool) {
        let now = chrono::Local::now().to_rfc3339();
        crate::db::execute_vals(
            "INSERT INTO app_config (key, value, is_encrypted, updated_at) VALUES (?,?,?,?) \
             ON CONFLICT(key) DO UPDATE SET value=excluded.value, is_encrypted=excluded.is_encrypted, updated_at=excluded.updated_at",
            vec![
                serde_json::json!(key),
                value.clone(),
                serde_json::json!(is_encrypted as i32),
                serde_json::json!(now),
            ],
        );
    }

    /// 返回所有已存在段的 key 列表，供补种时判断“缺失段”。
    pub fn keys_existing_blocking() -> Vec<String> {
        let rows = crate::db::query_vals("SELECT key FROM app_config", vec![]);
        rows.into_iter()
            .filter_map(|r| r.get("key").and_then(|k| k.as_str()).map(|s| s.to_string()))
            .collect()
    }

    /// 段是否属敏感段（llm/ozon 标记 `is_encrypted=1`）。
    /// 供 `config::save` 与补种逻辑统一判定，避免标记位规则分散漂移。
    pub fn is_encrypted_for(key: &str) -> bool {
        matches!(key, "llm" | "ozon")
    }
}
