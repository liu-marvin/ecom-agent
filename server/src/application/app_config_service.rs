//! 应用配置服务：读取 app_config 表，并支持从 config.json 迁移。
use crate::persistence::repositories::app_config_repository::{
    AppConfigRepository, RusqliteAppConfigRepository,
};
use serde_json::{json, Value};

pub struct AppConfigService;

impl AppConfigService {
    /// 读取指定 key，不存在则返回 Null。
    /// value 在数据库中以 JSON 字符串存储，读取时尝试反序列化为 Value。
    pub async fn get(key: &str) -> Value {
        match RusqliteAppConfigRepository::get(key).await {
            Ok(Some(v)) => {
                let raw = v.get("value").cloned().unwrap_or(Value::Null);
                match raw {
                    Value::String(s) => serde_json::from_str(&s).unwrap_or(Value::String(s)),
                    other => other,
                }
            }
            _ => Value::Null,
        }
    }

    /// 写入配置；敏感字段标记 is_encrypted=true（实际加密在调用方或更底层实现）。
    pub async fn set(key: &str, value: &Value, is_encrypted: bool) -> Value {
        match RusqliteAppConfigRepository::set(key, value, is_encrypted).await {
            Ok(_) => json!({"ok": true}),
            Err(e) => json!({"ok": false, "error": e.to_string()}),
        }
    }

    /// 将 config.json 全部顶层段迁移到数据库：遍历 config 的每一段，
    /// 仅对 DB 中**缺失**的段 upsert（幂等补种），不覆盖已存在段。
    /// 委托 `config_migration::seed_sections` 复用启动补种逻辑。
    pub async fn migrate_from_file(config: &Value) -> Value {
        crate::application::config_migration::seed_sections(config);
        json!({"ok": true})
    }
}
