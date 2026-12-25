//! 排查用：给定俄语类目名/路径，打印本地召回 Top15 与分数。
//!
//! 用法：DATA_DIR="$PWD/data" cargo run --bin debug-category-match -- "Электророзетки" "Строительство и ремонт > Электрика > Розетки, вилки и выключатели > Электророзетки"

use serde_json::Value;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    use ai_tool_core::application::category_name_matcher::{
        normalize_ru, recall_top, stem_path, stem_ru,
    };
    use ai_tool_core::persistence::repositories::ozon_category_catalog_repository::OzonCategoryCatalogRepository;

    let args: Vec<String> = std::env::args().collect();
    let leaf = args
        .get(1)
        .cloned()
        .unwrap_or_else(|| "Электророзетки".to_string());
    let full_path = args.get(2).cloned().unwrap_or_else(|| {
        "Строительство и ремонт > Электрика > Розетки, вилки и выключатели > Электророзетки"
            .to_string()
    });

    let repo = OzonCategoryCatalogRepository::from_global();
    let rows: Vec<Value> = repo.all_for_match()?;

    let leaf_stem = stem_ru(&normalize_ru(&leaf));
    let path_stem = stem_path(&full_path);
    println!("查询: leaf={leaf} path={full_path}");
    println!("词干: leaf_stem={leaf_stem} path_stem={path_stem}");
    println!("候选总数: {}\n", rows.len());

    let top = recall_top(&leaf_stem, &path_stem, &rows, 15);
    println!("=== 本地召回 Top15 ===");
    for (i, c) in top.iter().enumerate() {
        println!(
            "{:2}. score={:.4} cid={} tids={:?} name={} | {}",
            i + 1,
            c.score,
            c.cid,
            c.type_ids,
            c.name_ru,
            c.path_ru
        );
    }

    // 单独看正确类目 Розетка 的分数与排名
    println!("\n=== 正确类目 Розетка(cid=17031814) 的得分 ===");
    for c in top.iter().filter(|c| c.cid == "17031814") {
        println!("  score={:.4} name={} | {}", c.score, c.name_ru, c.path_ru);
    }
    let rank = top.iter().position(|c| c.cid == "17031814");
    match rank {
        Some(r) => println!("  排名: 第 {} 位", r + 1),
        None => println!("  未进入 Top15（被淘汰）"),
    }

    Ok(())
}
