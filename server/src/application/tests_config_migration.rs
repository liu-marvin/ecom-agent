//! `config_migration.rs` 中 `mod tests` 的测试代码。
//!
//! 从生产文件抽出，避免实现与测试混排；模块内 `use super::*;` 指向原生产模块，
//! 语义与抽出前一致。

use super::*;
use serde_json::json;

#[test]
fn is_empty_value_classifies_correctly() {
    assert!(is_empty_value(&json!(null)));
    assert!(is_empty_value(&json!("")));
    assert!(is_empty_value(&json!("   ")));
    assert!(is_empty_value(&json!([])));
    assert!(is_empty_value(&json!({})));
    // 数字与布尔视为非空（避免把 0 / false 当空覆盖）
    assert!(!is_empty_value(&json!(0)));
    assert!(!is_empty_value(&json!(false)));
    assert!(!is_empty_value(&json!("x")));
}

#[test]
fn merge_fills_empty_scalar_fields_from_seed() {
    let base = json!({"maozi_phone": "", "maozi_password": "", "other": "keep"});
    let seed = json!({"maozi_phone": "123", "maozi_password": "pw", "other": ""});
    let merged = merge_fill_empty(base, seed);
    assert_eq!(merged["maozi_phone"], "123");
    assert_eq!(merged["maozi_password"], "pw");
    // DB 中已有的非空值必须保留，不被种子空串覆盖
    assert_eq!(merged["other"], "keep");
}

#[test]
fn merge_does_not_overwrite_nonempty_db_value() {
    let base = json!({"maozi_phone": "existing"});
    let seed = json!({"maozi_phone": "seed"});
    let merged = merge_fill_empty(base, seed);
    assert_eq!(merged["maozi_phone"], "existing");
}

#[test]
fn merge_recurses_into_nested_objects() {
    let base = json!({"ozon": {"maozi_phone": "", "nested": {"a": ""}}});
    let seed = json!({"ozon": {"maozi_phone": "123", "nested": {"a": "x", "b": "y"}}});
    let merged = merge_fill_empty(base, seed);
    assert_eq!(merged["ozon"]["maozi_phone"], "123");
    assert_eq!(merged["ozon"]["nested"]["a"], "x");
    // 种子里的嵌套新字段也应补入
    assert_eq!(merged["ozon"]["nested"]["b"], "y");
}

#[test]
fn merge_replaces_fully_empty_top_level_with_seed() {
    let base = json!(null);
    let seed = json!({"maozi_phone": "123"});
    let merged = merge_fill_empty(base, seed);
    assert_eq!(merged["maozi_phone"], "123");
}
