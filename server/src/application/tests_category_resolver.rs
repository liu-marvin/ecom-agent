//! `category_resolver.rs` 中 `mod tests` 的测试代码。
//!
//! 从生产文件抽出，避免实现与测试混排；模块内 `use super::*;` 指向原生产模块，
//! 语义与抽出前一致。

use super::*;

fn row(id: i64, type_id: i64, name_zh: &str) -> Value {
    json!({ "id": id, "type_id": type_id, "name_zh": name_zh, "path_zh": "", "is_leaf": 1 })
}

#[test]
fn test_leaf_of() {
    assert_eq!(leaf_of("电子产品/可充电电池"), "可充电电池");
    assert_eq!(leaf_of("帽子"), "帽子");
    assert_eq!(leaf_of(""), "");
    assert_eq!(leaf_of("服装/手套/"), "手套");
}

#[test]
fn test_score_match_levels() {
    assert_eq!(score_match("帽子", "帽子"), 100);
    assert_eq!(score_match("电池", "笔记本电池"), 60);
    assert_eq!(score_match("电池", "AA 充电电池（5 号）"), 60);
    assert_eq!(score_match("可充电电池", "AA 充电电池（5 号）"), 0);
    assert_eq!(score_match("", "帽子"), 0);
}

/// 查询词比官方名更具体时（"可充电电池" vs "电池"）应命中 50 分档。
#[test]
fn test_score_query_contains_name() {
    assert_eq!(score_match("可充电电池", "电池"), 50);
}

/// 唯一候定时可直接采用。
#[test]
fn test_decide_unique() {
    let rows = vec![row(1, 111, "显微镜")];
    let out = resolve_from_rows("电子产品/显微镜", &rows);
    assert!(out.is_unique());
    let c = out.unique().unwrap();
    assert_eq!(c.id, 1);
    assert_eq!(c.type_id, 111);
}

/// 泛词「电池」命中多个 → 必须交人工选，绝不自动挑一个。
#[test]
fn test_decide_ambiguous_for_generic_word() {
    let rows = vec![
        row(1, 91886, "AA 充电电池（5 号）"),
        row(2, 91881, "笔记本电池"),
        row(3, 94679, "摩托车电池"),
    ];
    let out = resolve_from_rows("电子产品/电池", &rows);
    match out {
        ResolveOutcome::Ambiguous(list) => assert_eq!(list.len(), 3),
        _ => panic!("「电池」有 3 个候选，应为 Ambiguous"),
    }
}

/// 精确命中(100) 必须压过包含命中(60) —— 否则模糊项会顶掉正确答案。
#[test]
fn test_exact_beats_contains() {
    let rows = vec![row(1, 100, "摩托车电池"), row(2, 200, "电池")];
    let out = resolve_from_rows("电池", &rows);
    assert!(out.is_unique(), "精确命中应压过包含命中");
    assert_eq!(out.unique().unwrap().type_id, 200);
}

/// type_id=0 的中间节点必须被剔除（拿去拉属性词典会失败）。
#[test]
fn test_drops_non_leaf_nodes() {
    let rows = vec![row(1, 0, "电子产品"), row(2, 999, "电池")];
    let out = resolve_from_rows("电池", &rows);
    assert!(out.is_unique());
    assert_eq!(out.unique().unwrap().id, 2);
}

#[test]
fn test_not_found() {
    let rows = vec![row(1, 111, "显微镜")];
    assert_eq!(resolve_from_rows("袜子", &rows), ResolveOutcome::NotFound);
}

/// 面包屑优先于毛子面板类目名（前者是 Ozon 官方名，更准）。
#[test]
fn test_pick_query_prefers_breadcrumbs() {
    let bc = vec![
        json!({ "title": "中国商品" }),
        json!({ "title": "汽车用品" }),
        json!({ "title": "电机轮胎" }),
    ];
    assert_eq!(pick_query(&bc, "汽车/轮胎"), "电机轮胎");
    // 面包屑为空时回退
    assert_eq!(pick_query(&[], "电子产品/电池"), "电池");
}

#[test]
fn test_to_value_shapes() {
    let rows = vec![row(1, 111, "显微镜")];
    let v = resolve_from_rows("显微镜", &rows).to_value();
    assert_eq!(v["status"], "unique");
    assert_eq!(v["description_category_id"], 1);
    assert_eq!(v["type_id"], 111);

    let nf = ResolveOutcome::NotFound.to_value();
    assert_eq!(nf["status"], "not_found");
    assert!(nf["candidates"].as_array().unwrap().is_empty());
}
