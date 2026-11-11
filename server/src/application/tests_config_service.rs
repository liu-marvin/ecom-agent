//! `config_service.rs` 中 `mod tests` 的测试代码。
//!
//! 从生产文件抽出，避免实现与测试混排；模块内 `use super::*;` 指向原生产模块，
//! 语义与抽出前一致。

use super::*;
use crate::config;
use serde_json::json;

/// 验证 config_set 能持久化 source.top_x（修复 bug：原先 source 段被静默丢弃，
/// 导致 source_top_x() 永远读默认 1，采集只取 1 条货源）。
/// 同时验证 config_get 能正确回读该值。DB 驱动：临时 DATA_DIR + reset_for_test 隔离。
#[test]
fn test_config_set_persists_source_top_x() {
    let _guard = crate::tests_support::CONFIG_DB_LOCK.lock().unwrap();
    crate::tests_support::setup_test_db();
    // 空库默认 1
    let before = config::source_top_x();
    // 选一个与当前不同的测试值，证明确实写入 DB（而非命中默认值）
    let test_val: usize = if before == 10 { 7 } else { 10 };

    // 存
    ConfigService::set(&json!({ "source": { "top_x": test_val } }));
    // 取：采集逻辑读取路径
    assert_eq!(
        config::source_top_x(),
        test_val,
        "config_set 应持久化 source.top_x={}",
        test_val
    );
    // 取：前端回读路径
    let got = ConfigService::get();
    assert_eq!(
        got.get("source")
            .and_then(|s| s.get("top_x"))
            .and_then(|v| v.as_u64()),
        Some(test_val as u64),
        "config_get 应回读 source.top_x={}",
        test_val
    );

    // 还原，避免污染真实配置
    ConfigService::set(&json!({ "source": { "top_x": before } }));
    assert_eq!(config::source_top_x(), before, "测试后应还原 source.top_x");
}

/// 前端「保存本地配置」会把未改动的字段以空串下发；拼多多凭据若不在敏感字段清单里，
/// 已配置的 pdd_cookie 会被空串覆盖，表现为「拼多多会话明明登录过却读不到」。
#[test]
fn test_sensitive_ozon_fields_include_pdd_credentials() {
    for k in [
        "pdd_cookie",
        "pdd_phone",
        "pdd_password",
        "a1688_cookie",
        "session_cookie",
        "client_id",
        "api_key",
        "maozi_phone",
        "maozi_password",
    ] {
        assert!(
            ConfigService::is_sensitive_ozon_field(k),
            "{} 应作为敏感字段保留旧值",
            k
        );
    }
    assert!(
        !ConfigService::is_sensitive_ozon_field("top_x"),
        "普通字段不应被当作敏感字段"
    );
}
