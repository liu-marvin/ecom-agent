//! 物流数据同步合并规则测试。
//!
//! 核心契约：源数据负责「结构与揽收点」，商业费率以用户已填值为准；
//! 源里没有的用户自建条目不能被同步抹掉。

use super::{merge_carriers, sync_from_source, MergeStats};
use serde_json::json;

fn empty_stats() -> MergeStats {
    MergeStats {
        carriers_added: 0,
        methods_added: 0,
        rates_kept: 0,
    }
}

fn carrier(id: &str, method: serde_json::Value) -> serde_json::Value {
    json!({ "id": id, "name": id, "methods": [method], "drop_off_points": [] })
}

/// 同名档位：用户已填的非零费率必须保留，展示名跟随源。
#[test]
fn user_rates_are_not_overwritten() {
    let current = vec![carrier(
        "atc",
        json!({"id":"std","name":"旧名","fixed_fee_rmb":99.0,"per_kg_rate_rmb":88.0}),
    )];
    let source = vec![carrier(
        "atc",
        json!({"id":"std","name":"新名","fixed_fee_rmb":3.37,"per_kg_rate_rmb":28.1}),
    )];

    let mut stats = empty_stats();
    let merged = merge_carriers(&current, &source, &mut stats);
    let m = &merged[0]["methods"][0];
    assert_eq!(m["fixed_fee_rmb"], json!(99.0));
    assert_eq!(m["per_kg_rate_rmb"], json!(88.0));
    assert_eq!(m["name"], json!("新名"));
    assert_eq!(stats.rates_kept, 2);
}

/// 用户没填（0）的费率：用源数据补齐。
#[test]
fn zero_rate_is_filled_from_source() {
    let current = vec![carrier(
        "atc",
        json!({"id":"std","fixed_fee_rmb":0,"per_kg_rate_rmb":0}),
    )];
    let source = vec![carrier(
        "atc",
        json!({"id":"std","fixed_fee_rmb":3.37,"per_kg_rate_rmb":28.1}),
    )];

    let mut stats = empty_stats();
    let merged = merge_carriers(&current, &source, &mut stats);
    let m = &merged[0]["methods"][0];
    assert_eq!(m["fixed_fee_rmb"], json!(3.37));
    assert_eq!(m["per_kg_rate_rmb"], json!(28.1));
    assert_eq!(stats.rates_kept, 0);
}

/// 源新增的物流商与档位：直接并入，并计数。
#[test]
fn new_carriers_and_methods_are_appended() {
    let current = vec![carrier("atc", json!({"id":"std","fixed_fee_rmb":3.37}))];
    let source = vec![
        carrier("atc", json!({"id":"std","fixed_fee_rmb":3.37})),
        carrier("guoo", json!({"id":"air","fixed_fee_rmb":15.0})),
    ];

    let mut stats = empty_stats();
    let merged = merge_carriers(&current, &source, &mut stats);
    assert_eq!(merged.len(), 2);
    assert_eq!(stats.carriers_added, 1);
    // 同 id 档位不算新增。
    assert_eq!(stats.methods_added, 0);
}

/// 用户自建、源里没有的物流商/档位不能被删。
#[test]
fn custom_entries_are_preserved() {
    let current = vec![
        carrier("atc", json!({"id":"std","fixed_fee_rmb":3.37})),
        carrier("my_carrier", json!({"id":"my_method","fixed_fee_rmb":12.0})),
    ];
    let source = vec![carrier("atc", json!({"id":"std","fixed_fee_rmb":3.37}))];

    let mut stats = empty_stats();
    let merged = merge_carriers(&current, &source, &mut stats);
    assert_eq!(merged.len(), 2);
    assert!(merged.iter().any(|c| c["id"] == json!("my_carrier")));
}

/// 源文件没有 carriers：拒绝覆盖，避免空数据把现有配置清空。
#[test]
fn empty_source_is_rejected() {
    let dir = std::env::temp_dir().join(format!("logistics_sync_test_{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    let path = dir.join("empty.json");
    std::fs::write(&path, r#"{"carriers":[]}"#).expect("write temp source");

    let r = sync_from_source(&path);
    assert_eq!(r["ok"], json!(false));
    assert!(r["error"].as_str().unwrap_or("").contains("carriers"));

    let _ = std::fs::remove_file(&path);
    let _ = std::fs::remove_dir(&dir);
}
