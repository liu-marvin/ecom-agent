//! 旧类目表 → 统一类目目录的一次性迁移 CLI。
//!
//! # 迁移什么
//!
//! 旧表 `ozon_categories`（Cookie 源抓取）里 3138 行有完整属性数据（285MB），
//! 但 `name_ru` / `path_ru` / `type_id` 已被旧版属性抓取的覆盖 bug 清空。
//!
//! 属性重抓很慢（每批 20 个 cid），所以**属性必须迁移**；类目名/路径/type_id
//! 由后续同步重新拉取。
//!
//! # 怎么迁
//!
//! 新表是 `(cid, type_id)` 复合主键，而旧行的 type_id 已被清空，因此属性先落到
//! `(cid, 0)` **暂存行**（`source = 'legacy_migration'`）。等同步拉回真实树结构后，
//! [`ai_tool_core::application::ozon_catalog::service::CatalogSyncService`] 会把
//! 暂存行的属性回填到该 cid 的每个 type_id 行。
//!
//! 有 `name_ru` 的 20 行按 `(cid, type_id)` 精确迁移（type_id 从 `type_ids_json` 取）。
//!
//! # 幂等
//!
//! 可重复执行：暂存行用 `ON CONFLICT DO UPDATE` 覆盖同名属性，不会产生重复数据。
//!
//! # 用法
//!
//! ```text
//! # 先在副本上验证
//! DATA_DIR=/tmp/migrate-verify cargo run --release --bin migrate-category-catalog
//! # 确认无误后跑生产库（务必先备份）
//! DATA_DIR="$PWD/data" cargo run --release --bin migrate-category-catalog
//! ```

use ai_tool_core::persistence::repositories::ozon_category_catalog_repository::OzonCategoryCatalogRepository;
use ai_tool_core::persistence::repositories::ozon_category_repository::OzonCategoryRepository;
use rusqlite::Connection;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let _ = env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info"))
        .try_init();

    let data_dir = ai_tool_core::db::data_dir();
    let db_path = data_dir.join("app.db");
    println!("[migrate] DATA_DIR={data_dir:?}");
    println!("[migrate] app.db={db_path:?}");
    if !db_path.exists() {
        return Err(format!("数据库不存在: {db_path:?}").into());
    }

    // 确保新表已建。
    let catalog = OzonCategoryCatalogRepository::from_global();
    let old = OzonCategoryRepository::from_global();

    // 读旧表全部行（直接 SQL，避免依赖已废弃的 row 结构）。
    let conn = Connection::open(&db_path)?;
    let mut stmt = conn.prepare(
        "SELECT cid, type_id, type_ids_json, name_ru, path_ru, name_zh, path_zh, \
                attribute_count, attributes_json, source \
         FROM ozon_categories",
    )?;
    let rows: Vec<(
        String,
        String,
        String,
        String,
        String,
        String,
        String,
        i64,
        String,
        String,
    )> = stmt
        .query_map([], |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                r.get(4)?,
                r.get(5)?,
                r.get(6)?,
                r.get(7)?,
                r.get(8)?,
                r.get(9)?,
            ))
        })?
        .filter_map(|r| r.ok())
        .collect();
    drop(stmt);
    println!("[migrate] 旧表行数: {}", rows.len());

    let mut tree_nodes = Vec::new();
    let mut attr_payload = Vec::new();
    let mut exact = 0usize;
    let mut staged = 0usize;
    let mut skipped = 0usize;

    for (
        cid_str,
        type_id_str,
        type_ids_json,
        name_ru,
        path_ru,
        name_zh,
        path_zh,
        attr_count,
        attrs_json,
        _source,
    ) in &rows
    {
        let Ok(cid) = cid_str.parse::<i64>() else {
            skipped += 1;
            continue;
        };
        if cid <= 0 {
            skipped += 1;
            continue;
        }

        // 解析 type_ids：优先 type_ids_json，回退单列 type_id。
        let mut type_ids: Vec<i64> = serde_json::from_str::<Vec<i64>>(type_ids_json)
            .unwrap_or_default()
            .into_iter()
            .filter(|t| *t > 0)
            .collect();
        if type_ids.is_empty() {
            if let Ok(t) = type_id_str.parse::<i64>() {
                if t > 0 {
                    type_ids.push(t);
                }
            }
        }
        type_ids.sort_unstable();
        type_ids.dedup();

        let has_name = !name_ru.trim().is_empty();

        if has_name && !type_ids.is_empty() {
            // 完整行：按 (cid, type_id) 精确迁移。
            for tid in &type_ids {
                tree_nodes.push(
                    ai_tool_core::application::ozon_catalog::model::CatalogNode {
                        description_category_id: cid,
                        type_id: *tid,
                        parent_category_id: 0,
                        depth: 0,
                        is_leaf: true,
                        disabled: false,
                        name_ru: name_ru.clone(),
                        name_zh: name_zh.clone(),
                        path_ru: path_ru.clone(),
                        path_zh: path_zh.clone(),
                        source: "legacy_migration".to_string(),
                    },
                );
                if *attr_count > 0 {
                    attr_payload.push((cid, *tid, attrs_json.clone(), *attr_count));
                }
            }
            exact += 1;
        } else {
            // 类目名/type_id 已被覆盖 bug 清空：属性先落 (cid, 0) 暂存行，
            // 等同步拉回真实树结构后回填到各 type_id 行。
            if *attr_count > 0 {
                tree_nodes.push(
                    ai_tool_core::application::ozon_catalog::model::CatalogNode {
                        description_category_id: cid,
                        type_id: 0,
                        parent_category_id: 0,
                        depth: 0,
                        is_leaf: false,
                        disabled: false,
                        name_ru: name_ru.clone(),
                        name_zh: name_zh.clone(),
                        path_ru: path_ru.clone(),
                        path_zh: path_zh.clone(),
                        source: "legacy_migration".to_string(),
                    },
                );
                attr_payload.push((cid, 0, attrs_json.clone(), *attr_count));
                staged += 1;
            } else {
                skipped += 1;
            }
        }
    }

    println!(
        "[migrate] 精确迁移 {} 行 / 暂存 {} 行 / 跳过 {} 行",
        exact, staged, skipped
    );

    let tree_written = catalog.upsert_tree_fields(&tree_nodes)?;
    println!("[migrate] 写入树字段 {} 行", tree_written);

    let attr_written = catalog.upsert_attribute_fields(&attr_payload)?;
    println!("[migrate] 写入属性字段 {} 行", attr_written);

    let (rows_total, leaves, covered, attrs) = catalog.stats()?;
    println!(
        "[migrate] 新表现状: {} 行 / {} 叶子 / {} 已抓属性 / {} 属性总数",
        rows_total, leaves, covered, attrs
    );

    // 清理脏匹配缓存：AI 错误结果（manual_confirmed=0）不应保留。
    let cache_cleaned = old.db_handle();
    {
        let conn = cache_cleaned.lock().map_err(|e| format!("lock: {e}"))?;
        let n = conn.execute(
            "DELETE FROM ozon_category_match_cache WHERE manual_confirmed = 0",
            [],
        )?;
        println!("[migrate] 清理脏匹配缓存 {} 条（仅保留人工确认）", n);
    }

    println!("[migrate] 完成。下一步：到设置页执行一次类目同步，回填类目名与 type_id。");
    Ok(())
}
