use super::*;
use serde_json::json;

fn row(cid: &str, name: &str, path: &str, tids: &[i64]) -> Value {
    json!({
        "cid": cid,
        "name_stem": stem_ru(&normalize_ru(name)),
        "path_stem": stem_path(path),
        "name_ru": name,
        "path_ru": path,
        "type_ids_json": serde_json::to_string(tids).unwrap(),
    })
}

#[test]
fn normalize_ru_folds_yo_case_and_spaces() {
    assert_eq!(normalize_ru("  БАбочка  Ёлка "), "бабочка елка");
    assert_eq!(normalize_ru("ЁЛКА"), "елка");
    // ё → е
    assert_eq!(normalize_ru("ёлка"), "елка");
    // 幂等
    let once = normalize_ru("Шерсть Ёжика");
    assert_eq!(once, normalize_ru(&once));
}

#[test]
fn stem_ru_and_stem_path_produce_stems() {
    // 俄语词干化：复数/格变化应归一到同一词干
    assert_eq!(
        stem_ru(&normalize_ru("Бабочки")),
        stem_ru(&normalize_ru("Бабочка"))
    );
    let p = stem_path("Одежда > Аксессуары > Бабочки");
    assert!(p.contains(' '), "路径词干应以空格连接: {p}");
    assert!(!p.contains('>'), "路径分隔符应被移除: {p}");
}

#[test]
fn score_weights_leaf_070_path_030() {
    // 末级完全相同、路径完全相同 → 1.0
    assert!(
        (score(
            "бабочка",
            "одежда аксессуар бабочка",
            "бабочка",
            "одежда аксессуар бабочка"
        ) - 1.0)
            .abs()
            < 1e-9
    );
    // 末级相同、路径为空 → 0.7
    assert!((score("бабочка", "", "бабочка", "") - 0.7).abs() < 1e-9);
    // 全不同（无公共前缀）→ 得分明显低于完全匹配
    let s = score("бабочка", "одежда", "перчатка", "обувь");
    assert!(s < 0.7, "无关词得分应明显低于匹配: {s}");
}

#[test]
fn recall_top_returns_sorted_candidates_with_type_ids() {
    let rows = vec![
        row("111", "Бабочка", "Одежда > Аксессуары > Бабочка", &[93037]),
        row(
            "222",
            "Бейсболка",
            "Одежда > Аксессуары > Бейсболка",
            &[93040, 93041],
        ),
    ];
    let q_leaf = stem_ru(&normalize_ru("Бабочка"));
    let q_path = stem_path("Одежда > Аксессуары > Бабочка");
    let top = recall_top(&q_leaf, &q_path, &rows, 15);
    assert_eq!(top.len(), 2);
    assert_eq!(top[0].cid, "111");
    assert!(top[0].score >= top[1].score);
    assert_eq!(top[1].type_ids, vec![93040, 93041]);
}

#[test]
fn direct_decide_pass_boundary() {
    let mk = |s| MatchCandidate {
        cid: format!("c{s}"),
        type_ids: vec![1],
        name_ru: String::new(),
        path_ru: String::new(),
        score: s,
    };
    // top1=0.95, top2=0.84 → margin=0.11 ≥ 0.10 → pass
    let pass = direct_decide(&[mk(0.95), mk(0.84)]);
    assert!(matches!(pass, DirectDecision::Pass(ref c) if c.cid == "c0.95"));

    // 恰好等于阈值 0.90 / 0.10 → pass
    let boundary = direct_decide(&[mk(0.90), mk(0.80)]);
    assert!(matches!(boundary, DirectDecision::Pass(_)));

    // margin 差 0.099 < 0.10 → NeedAi
    let need_ai = direct_decide(&[mk(0.95), mk(0.851)]);
    assert!(matches!(need_ai, DirectDecision::NeedAi(_)));

    // top1 分数不足 0.90 → NeedAi
    let low = direct_decide(&[mk(0.89), mk(0.10)]);
    assert!(matches!(low, DirectDecision::NeedAi(_)));

    // 空 → NeedAi(空)
    assert!(matches!(direct_decide(&[]), DirectDecision::NeedAi(v) if v.is_empty()));
}

#[test]
fn fuzzy_threshold_is_088() {
    assert!((FUZZY_MIN_SCORE - 0.88).abs() < 1e-9);
    assert!(strsim::jaro_winkler("цвет", "цвет") >= FUZZY_MIN_SCORE);
}

/// 回归：复合词「插座 Электророзетки」不得被一堆 Электро- 前缀类目淹没。
///
/// 实测事故：采集 `Электророзетки`（插座），纯 JW 召回 Top15 全是 Электроточило/
/// Электрогрелка/Электронный замок 等同前缀类目，正确的 `Розетка` 被挤出候选集，
/// AI 精排只能从错误候选里挑，最终匹配到「电子锁」。
#[test]
fn compound_word_substring_beats_shared_prefix() {
    let rows = vec![
        // 一堆共享「электро」前缀的无关类目（按纯 JW 会排在前面）
        row(
            "c1",
            "Электроточило",
            "Строительство и ремонт > Шлифовальные машины > Электроточило",
            &[1],
        ),
        row(
            "c2",
            "Электрогрелка",
            "Аптека > Массажеры > Электрогрелка",
            &[2],
        ),
        row(
            "c3",
            "Электронный замок",
            "Электроника > Охранные системы > Электронный замок",
            &[3],
        ),
        // 正确类目：名「Розетка」是查询「Электророзетки」的子串核心词
        row(
            "correct",
            "Розетка",
            "Строительство и ремонт > Электроустановочные изделия > Розетка",
            &[94814, 94815],
        ),
    ];
    let q_leaf = stem_ru(&normalize_ru("Электророзетки"));
    let q_path = stem_path(
        "Строительство и ремонт > Электрика > Розетки, вилки и выключатели > Электророзетки",
    );
    let top = recall_top(&q_leaf, &q_path, &rows, 15);

    assert_eq!(
        top[0].cid, "correct",
        "正确类目 Розетка 应排第一，实际 Top1={}",
        top[0].name_ru
    );
    assert!(
        top[0].score >= DIRECT_MIN_SCORE,
        "子串强匹配应达到直通分，实际 {:.4}",
        top[0].score
    );
}

/// 子串加分仅对足够长的词生效，避免短词误伤。
#[test]
fn substring_bonus_requires_min_length() {
    // 「розетк」(6 字符 ≥ 4) 是子串 → 加分；path 为空时 score = 0.7 * leaf
    let with_bonus = score("электророзетк", "", "розетк", "");
    let jw_only = 0.7 * strsim::jaro_winkler("электророзетк", "розетк");
    assert!(
        with_bonus > jw_only,
        "长子串应加分: {with_bonus} vs {jw_only}"
    );

    // 短于阈值的子串不加分：score = 0.7 * JW
    let short = score("электророзетк", "", "роз", "");
    let expected = 0.7 * strsim::jaro_winkler("электророзетк", "роз");
    assert!(
        (short - expected).abs() < 1e-9,
        "短子串不应加分: {short} vs {expected}"
    );
}

/// 反向不成立：查询是候选的子串时不加分。
#[test]
fn substring_bonus_only_when_candidate_is_substring() {
    // name_stem「электророзетк」不是 leaf_stem「розетк」的子串 → 仅 0.7 * JW
    let s = score("розетк", "", "электророзетк", "");
    let expected = 0.7 * strsim::jaro_winkler("розетк", "электророзетк");
    assert!(
        (s - expected).abs() < 1e-9,
        "反向子串不应加分: {s} vs {expected}"
    );
}
