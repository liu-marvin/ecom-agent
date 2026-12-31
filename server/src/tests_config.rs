//! `config.rs` 中 `mod tests` 的测试代码。
//!
//! 从生产文件抽出，避免实现与测试混排；模块内 `use super::*;` 指向原生产模块，
//! 语义与抽出前一致。

use super::*;
use crate::tests_support::{setup_test_db, CONFIG_DB_LOCK};
use serde_json::json;

/// source.top_x = 0 → 应被收敛为 1（防 1688 采集 0 条）。
/// 缺失 source 键 → 应返回 1（沿用原行为）。
#[test]
fn source_top_x_zero_or_missing_returns_one() {
    let _guard = CONFIG_DB_LOCK.lock().unwrap();
    setup_test_db();
    // 1) top_x = 0 → 收敛为 1
    save(&json!({ "source": { "top_x": 0 } }));
    let v0 = source_top_x();
    // 2) 缺失 source 键 → 空库落默认 1
    setup_test_db();
    let v_missing = source_top_x();

    assert_eq!(v0, 1, "source.top_x=0 应被收敛为 1，实际 {}", v0);
    assert_eq!(v_missing, 1, "缺失 source 键应返回 1，实际 {}", v_missing);
}

/// source.top_x = N（N>=1）→ 原样透传，不截断、不默认。
#[test]
fn source_top_x_positive_passthrough() {
    let _guard = CONFIG_DB_LOCK.lock().unwrap();
    setup_test_db();
    save(&json!({ "source": { "top_x": 5 } }));
    let v = source_top_x();
    assert_eq!(v, 5, "source.top_x=5 应原样返回，实际 {}", v);
}

/// withdrawal_fee_rate() 不变量——费率不应为负，确保未回归。
#[test]
fn withdrawal_fee_rate_invariant_ge_zero() {
    let _guard = CONFIG_DB_LOCK.lock().unwrap();
    setup_test_db();
    let r = withdrawal_fee_rate();
    assert!(r >= 0.0, "withdrawal_fee_rate 不应为负，实际 {}", r);
}

/// 回归：config_set 应合并 source / pricing / browser 段并真实入库，
/// 使 `config::source_top_x()` 读取前端写入的 top_x（修复"只采 1 条" bug）；
/// 同时 `config_get` 应回显已保存的 source/pricing/browser 真实值，
/// 让前端设置页能正确回显，避免回退默认 1。
#[test]
fn config_set_persists_source_pricing_browser() {
    let _guard = CONFIG_DB_LOCK.lock().unwrap();
    setup_test_db();

    // 模拟前端保存 source.top_x=10 / pricing / browser
    let r = crate::config_set(&json!({
        "source": { "top_x": 10 },
        "pricing": { "withdrawal_fee_rate": 0.0123 },
        "browser": { "electron_app_path": "/tmp/electron-app" }
    }));
    assert_eq!(
        r.get("ok").and_then(|v| v.as_bool()),
        Some(true),
        "config_set 应返回 ok"
    );

    // 1) 核心 bug 验证：source_top_x() 应返回 10
    let top_x = source_top_x();

    // 2) DB 持久化验证：app_config 表 source/pricing/browser 已入库
    let cfg = load();
    let src = cfg.get("source").cloned().unwrap_or(json!({}));
    let prc = cfg.get("pricing").cloned().unwrap_or(json!({}));
    let brw = cfg.get("browser").cloned().unwrap_or(json!({}));

    // 3) config_get 回显验证
    let g = crate::config_get();

    assert_eq!(top_x, 10, "source_top_x() 应返回 10，实际 {}", top_x);
    assert_eq!(
        src.get("top_x").and_then(|v| v.as_u64()),
        Some(10),
        "DB 中 source.top_x 应为 10"
    );
    assert_eq!(
        prc.get("withdrawal_fee_rate").and_then(|v| v.as_f64()),
        Some(0.0123),
        "DB 中 pricing.withdrawal_fee_rate 应为 0.0123"
    );
    // Phase 2 起 browser.driver 字段已删除，不再断言。
    assert_eq!(
        brw.get("electron_app_path").and_then(|v| v.as_str()),
        Some("/tmp/electron-app"),
        "DB 中 browser.electron_app_path 应被持久化"
    );
    assert_eq!(
        g["source"]["top_x"].as_u64(),
        Some(10),
        "config_get 应回显 source.top_x=10"
    );
    assert_eq!(
        g["pricing"]["withdrawal_fee_rate"].as_f64(),
        Some(0.0123),
        "config_get 应回显 pricing.withdrawal_fee_rate"
    );
    // Phase 2 起 browser.driver 字段已删除，不再断言。
    assert_eq!(
        g["browser"]["electron_app_path"].as_str(),
        Some("/tmp/electron-app"),
        "config_get 应回显 browser.electron_app_path"
    );
}

/// PDP 面板并发数：默认 1（实测并发>1 时毛子扩展注入失败率极高），可经 /api/config 后台配置，并收敛到 1..=5。
#[test]
fn source_pdp_panel_concurrency_default_and_clamp() {
    let _guard = CONFIG_DB_LOCK.lock().unwrap();
    setup_test_db();
    assert_eq!(source_pdp_panel_concurrency(), 2, "默认并发数应为 2");
    save(&json!({ "source": { "pdp_panel_concurrency": 3 } }));
    assert_eq!(source_pdp_panel_concurrency(), 3, "后台配置应生效");
    save(&json!({ "source": { "pdp_panel_concurrency": 0 } }));
    assert_eq!(source_pdp_panel_concurrency(), 1, "下限应为 1");
    save(&json!({ "source": { "pdp_panel_concurrency": 99 } }));
    assert_eq!(
        source_pdp_panel_concurrency(),
        3,
        "上限应为 3（受 page budget 约束）"
    );
}

/// 每屏毛子面板等待策略的纯收敛：默认启用，超时/间隔受上下界且不高于超时。
#[test]
fn maozi_wait_clamp_bounds() {
    assert_eq!(clamp_maozi_wait(true, 10000, 500), (true, 10000, 500));
    let (enabled, timeout, interval) = clamp_maozi_wait(false, 1, 999999);
    assert!(!enabled, "maozi_wait_all=false 应可关闭等待");
    assert_eq!(timeout, 1000, "超时下限应为 1000ms");
    assert!(interval <= timeout, "轮询间隔不得大于超时");
    assert!(interval <= 5000, "轮询间隔上限应为 5000ms");
}
