//! 配置迁移：把 `data/config.json` 一次性补种到 `app_config` 表。
//!
//! 设计要点（docs/config_db_migration_design.md §3/§4/§7）：
//! - `config.json` 仅作一次性种子，迁移后不再读盘；文件保留不删。
//! - 补种**幂等**：仅对 DB 中**缺失**的段 upsert，已存在段不碰，不覆盖用户后续在 DB 的修改。
//! - 损坏/缺失的 `config.json` 直接跳过（返回 0），不 panic、不回退空默认吞数据。
use std::collections::HashSet;

use serde_json::Value;

use crate::config;
use crate::persistence::repositories::app_config_repository::RusqliteAppConfigRepository;

/// 判断 JSON 值是否“为空”（用于字段级回填的判定）：
/// null / 空字符串(去空格) / 空数组 / 空对象 视为空；数字与布尔视为非空。
fn is_empty_value(v: &Value) -> bool {
    match v {
        Value::Null => true,
        Value::String(s) => s.trim().is_empty(),
        Value::Array(a) => a.is_empty(),
        Value::Object(o) => o.is_empty(),
        _ => false,
    }
}

/// 字段级回填合并：`base`(DB) 优先保留非空值，`seed`(config.json) 仅填补 `base` 为空的字段，
/// 嵌套对象递归处理。绝不覆盖 `base` 中用户已写入的非空值。
///
/// 这是修复「配置源错位」的关键：旧逻辑对**已存在段**整段跳过，导致段内空字段（如
/// `ozon.maozi_phone/maozi_password`）永远无法从种子 `data/config.json` 补回 DB，
/// 表现为“配置文件里有账号密码，但运行时读不到”。
fn merge_fill_empty(base: Value, seed: Value) -> Value {
    match (base, seed) {
        (Value::Object(mut bmap), Value::Object(smap)) => {
            for (k, sval) in smap {
                match bmap.get(&k) {
                    None => {
                        bmap.insert(k, sval);
                    }
                    Some(bval) => {
                        if is_empty_value(bval) && !is_empty_value(&sval) {
                            // DB 字段为空且种子非空 → 用种子填补
                            bmap.insert(k, sval);
                        } else if bval.is_object() && sval.is_object() {
                            // 两侧都是对象 → 递归填补嵌套空字段
                            let merged = merge_fill_empty(bval.clone(), sval);
                            bmap.insert(k, merged);
                        }
                        // 其余情况：DB 非空值优先，保留不动
                    }
                }
            }
            Value::Object(bmap)
        }
        // 顶层非对象：base 为空则用 seed，否则保留 base
        (b, s) => {
            if is_empty_value(&b) {
                s
            } else {
                b
            }
        }
    }
}

/// 幂等补种核心：遍历 `cfg` 的全部顶层段。
/// - **段缺失** → 整段 upsert（原有行为，不覆盖用户后续在 DB 的修改）。
/// - **段已存在** → 做**字段级回填**：仅用种子里非空字段填补 DB 中为空（null/空串/空对象）
///   的字段，不覆盖用户在 DB 的非空值。修复“段存在但内部字段为空时，种子凭据进不了 DB”的错位。
///
/// 供 `AppConfigService::migrate_from_file`（手动触发的 `/api/app-config/migrate`）
/// 与启动自动补种 `seed_missing_from_file` 复用。
pub fn seed_sections(cfg: &Value) {
    let existing: HashSet<String> = RusqliteAppConfigRepository::keys_existing_blocking()
        .into_iter()
        .collect();
    if let Some(obj) = cfg.as_object() {
        for (key, seed_val) in obj {
            let is_enc = RusqliteAppConfigRepository::is_encrypted_for(key);
            if !existing.contains(key) {
                // 段缺失：整段补种（原有行为）
                RusqliteAppConfigRepository::upsert_blocking(key, seed_val, is_enc);
                continue;
            }
            // 段已存在：读出现有 DB 段，字段级回填后写回（仅填补空字段，保留用户非空值）
            if let Some(existing_val) = RusqliteAppConfigRepository::get_blocking(key) {
                let merged = merge_fill_empty(existing_val, seed_val.clone());
                RusqliteAppConfigRepository::upsert_blocking(key, &merged, is_enc);
            }
        }
    }
}

/// 启动自动补种：读取 `config.json`，对缺失段补种，返回补种段数。
///
/// - `config::read_file()` 返回 `Some` → 统计缺失段数并执行补种，返回缺失段数。
/// - 文件缺失/解析失败返回 `None` → 返回 `0`（跳过，不 panic、不吞数据）。
///
/// 该函数在 `main.rs::async_main` 启动期经 `spawn_blocking` 调用（不阻塞启动、忽略错误）。
pub fn seed_missing_from_file() -> usize {
    match config::read_file() {
        Some(cfg) => {
            let existing: HashSet<String> = RusqliteAppConfigRepository::keys_existing_blocking()
                .into_iter()
                .collect();
            let missing = cfg
                .as_object()
                .map(|o| o.keys().filter(|k| !existing.contains(*k)).count())
                .unwrap_or(0);
            seed_sections(&cfg);
            missing
        }
        None => 0,
    }
}

#[cfg(test)]
#[path = "tests_config_migration.rs"]
mod tests_config_migration;
