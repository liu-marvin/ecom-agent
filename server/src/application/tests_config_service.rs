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

#[test]
fn test_config_set_persists_selection_weights_and_rejects_invalid() {
    let _guard = crate::tests_support::CONFIG_DB_LOCK.lock().unwrap();
    crate::tests_support::setup_test_db();
    let before = config::selection_blue_ocean_weights();

    // 非法权重（全 0 / 负数）应返回校验错误
    let err_zero = ConfigService::set(&json!({
        "selection": {
            "blue_ocean_weights": {
                "demand": 0, "price_space": 0, "competition": 0, "fulfillment": 0, "risk_health": 0
            }
        }
    }));
    assert!(err_zero.get("error").is_some(), "全 0 权重应被拒绝");

    let err_neg = ConfigService::set(&json!({
        "selection": {
            "blue_ocean_weights": { "demand": -5 }
        }
    }));
    assert!(err_neg.get("error").is_some(), "负权重应被拒绝");

    // 合法权重应持久写入并从 get() 与 config 读取同步返回
    let ok = ConfigService::set(&json!({
        "selection": {
            "blue_ocean_weights": {
                "demand": 30, "price_space": 30, "competition": 20, "fulfillment": 10, "risk_health": 10
            }
        }
    }));
    assert_eq!(ok["ok"].as_bool(), Some(true));
    assert_eq!(
        config::selection_blue_ocean_weights()["demand"].as_u64(),
        Some(30)
    );
    let got = ConfigService::get();
    assert_eq!(
        got["selection"]["blue_ocean_weights"]["competition"].as_u64(),
        Some(20)
    );

    ConfigService::set(&json!({ "selection": { "blue_ocean_weights": before } }));
}

#[test]
fn test_config_set_and_get_persists_egolite_browser_fields() {
    let _guard = crate::tests_support::CONFIG_DB_LOCK.lock().unwrap();
    crate::tests_support::setup_test_db();
    let before = ConfigService::get()["browser"].clone();

    let res = ConfigService::set(&json!({
        "browser": {
            "driver": "egolite",
            "egolite_profile_id": "prof-custom",
            "egolite_space_name": "  my-custom-space  ",
            "egolite_timeout_ms": 90_000,
            "egolite_keep_pages": true,
            "egolite_handoff_wait_secs": 180
        }
    }));
    assert_eq!(res["ok"].as_bool(), Some(true));

    let got_browser = ConfigService::get()["browser"].clone();
    assert_eq!(got_browser["driver"].as_str(), Some("egolite"));
    assert_eq!(
        got_browser["egolite_profile_id"].as_str(),
        Some("prof-custom")
    );
    assert_eq!(
        got_browser["egolite_space_name"].as_str(),
        Some("my-custom-space")
    );
    assert_eq!(got_browser["egolite_timeout_ms"].as_u64(), Some(90_000));
    assert_eq!(got_browser["egolite_keep_pages"].as_bool(), Some(true));
    assert_eq!(got_browser["egolite_handoff_wait_secs"].as_u64(), Some(180));

    let driver_cfg = config::browser_driver_config();
    assert_eq!(driver_cfg.egolite_profile_id, "prof-custom");
    assert_eq!(driver_cfg.egolite_space_name, "my-custom-space");
    assert_eq!(driver_cfg.egolite_timeout_ms, 90_000);
    assert!(driver_cfg.egolite_keep_pages);
    assert_eq!(driver_cfg.egolite_handoff_wait_secs, 180);

    // 提交纯空白 space_name 时自动回落默认值
    let blank_res = ConfigService::set(&json!({
        "browser": { "egolite_space_name": "   " }
    }));
    assert_eq!(blank_res["ok"].as_bool(), Some(true));
    assert_eq!(
        ConfigService::get()["browser"]["egolite_space_name"].as_str(),
        Some("ai-product-tool-collect")
    );

    ConfigService::set(&json!({ "browser": before }));
}
