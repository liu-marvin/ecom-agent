//! `logistics_auto`（国际运费自动匹配档位）单测。
//!
//! 只测纯函数：档位推断、准入判定、单候选运费、最便宜档位选择。
//! 不读真实 `data/logistics.json`（测试进程的 DATA_DIR 会被其它用例改成临时目录），
//! 所有配置都用合成 JSON 传入。
use super::*;
use serde_json::json;

fn atc_cfg() -> Value {
    json!({
        "volumetric_coeff": 12000,
        "tiers": {
            "extra_small": {"max_side_cm": 22.0, "max_weight_kg": 1.5},
            "small": {"max_side_cm": 40.0, "max_weight_kg": 10.0},
            "big": {"max_side_cm": null, "max_weight_kg": null}
        },
        "carriers": [{
            "id": "atc", "name": "ATC",
            "methods": [
                {"id":"all_methods","name":"所有配送方式 (All Methods)","fixed_fee_rmb":27.33,"per_kg_rate_rmb":33.69},
                {"id":"atc_economy_extra_small","name":"ATC Economy Extra Small","fixed_fee_rmb":3.37,"per_kg_rate_rmb":28.1},
                {"id":"atc_standard_extra_small","name":"ATC Standard Extra Small","fixed_fee_rmb":3.37,"per_kg_rate_rmb":39.3},
                {"id":"atc_economy_small","name":"ATC Economy Small","fixed_fee_rmb":17.97,"per_kg_rate_rmb":28.1},
                {"id":"atc_standard_small","name":"ATC Standard Small","fixed_fee_rmb":17.97,"per_kg_rate_rmb":39.3},
                {"id":"atc_economy_big","name":"ATC Economy Big","fixed_fee_rmb":40.44,"per_kg_rate_rmb":19.1},
                {"id":"atc_standard_big","name":"ATC Standard Big","fixed_fee_rmb":40.44,"per_kg_rate_rmb":28.1},
                {"id":"atc_standard_budget","name":"ATC Standard Budget","fixed_fee_rmb":25.83,"per_kg_rate_rmb":28.1}
            ]
        }]
    })
}

#[test]
fn parse_tier_prefers_extra_small_and_ignores_non_tier_methods() {
    assert_eq!(
        parse_tier("atc_economy_extra_small", ""),
        Some(Tier::ExtraSmall)
    );
    assert_eq!(
        parse_tier("atc_standard_premium_small", ""),
        Some(Tier::Small)
    );
    assert_eq!(parse_tier("atc_economy_premium_big", ""), Some(Tier::Big));
    assert_eq!(
        parse_tier("all_methods", "所有配送方式 (All Methods)"),
        None
    );
    assert_eq!(
        parse_tier("atc_standard_budget", "ATC Standard Budget"),
        None
    );
}

#[test]
fn explicit_tier_field_wins_over_name_inference() {
    let cfg = json!({"carriers":[{"id":"x","methods":[
        {"id":"weird-1","name":"神秘渠道","tier":"extra_small","fixed_fee_rmb":1.0,"per_kg_rate_rmb":1.0}
    ]}]});
    let cs = candidates(&cfg, "x");
    assert_eq!(cs.len(), 1);
    assert_eq!(cs[0].tier, Tier::ExtraSmall);
}

#[test]
fn eligibility_requires_dims_for_limited_tiers() {
    let xs = default_rule(Tier::ExtraSmall);
    assert!(
        is_eligible(&xs, 0.12, 16.0, 15.0, 11.0),
        "16×15×11 / 120g 应属于 Extra Small"
    );
    assert!(
        !is_eligible(&xs, 0.12, 25.0, 15.0, 11.0),
        "最长边 25cm 超出 Extra Small"
    );
    assert!(
        !is_eligible(&xs, 0.0, 16.0, 15.0, 11.0),
        "缺重量时不得判入有限重档位"
    );
    assert!(
        !is_eligible(&xs, 0.12, 0.0, 0.0, 0.0),
        "缺尺寸时不得判入有限边档位"
    );
    assert!(
        is_eligible(&default_rule(Tier::Big), 0.0, 0.0, 0.0, 0.0),
        "Big 档无上限，永远合格"
    );
}

#[test]
fn freight_matches_manual_formula() {
    let all = Candidate {
        id: "all_methods".into(),
        name: "所有配送方式".into(),
        tier: Tier::Big,
        fixed_fee: 27.33,
        per_kg: 33.69,
        coeff: 12000.0,
        limits: Limits::default(),
    };
    // 体积重 16*15*11/12000 = 0.22kg > 实重 0.12kg → 27.33 + 0.22*33.69 = 34.74
    assert!((freight_value(&all, 0.12, 16.0, 15.0, 11.0) - 34.74).abs() < 0.005);
    let econ = Candidate {
        id: "atc_economy_extra_small".into(),
        name: "Economy Extra Small".into(),
        tier: Tier::ExtraSmall,
        fixed_fee: 3.37,
        per_kg: 28.1,
        coeff: 12000.0,
        limits: Limits::default(),
    };
    // 3.37 + 0.22*28.1 = 9.55
    assert!((freight_value(&econ, 0.12, 16.0, 15.0, 11.0) - 9.55).abs() < 0.005);
}

#[test]
fn best_method_picks_cheapest_eligible_tier_for_small_parcel() {
    let cfg = atc_cfg();
    let pick = best_method(&cfg, "atc", 0.12, 16.0, 15.0, 11.0, 1000.0).expect("应有合格档位");
    assert_eq!(pick.candidate.id, "atc_economy_extra_small");
    assert_eq!(pick.candidate.tier, Tier::ExtraSmall);
    assert!(
        (pick.freight - 9.55).abs() < 0.005,
        "运费应为 9.55，实际 {}",
        pick.freight
    );
    // all_methods 不是档位方法，必须不参与比较，否则又会把 ¥34.74 算进来。
    assert!(!pick.considered.iter().any(|c| c.contains("all_methods")));
}

#[test]
fn best_method_falls_back_to_small_tier_when_parcel_is_bigger() {
    let cfg = atc_cfg();
    // 最长边 35cm 超出 Extra Small(22) 但仍在 Small(40) 内；0.8kg 轻抛件（体积重 1.46kg 主导）
    // → Small 档 ¥58.95 优于 Big 档 ¥68.29。
    let pick = best_method(&cfg, "atc", 0.8, 35.0, 25.0, 20.0, 1000.0).expect("应有合格档位");
    assert_eq!(pick.candidate.id, "atc_economy_small");
    assert_eq!(pick.candidate.tier, Tier::Small);
}

#[test]
fn best_method_minimizes_freight_not_tier_size() {
    // 3kg 重货：Big 档固定费高但每公斤费率低（¥19.1 vs ¥28.1），最终更便宜 → 必须选 Big。
    let cfg = atc_cfg();
    let pick = best_method(&cfg, "atc", 3.0, 35.0, 25.0, 20.0, 1000.0).expect("应有合格档位");
    assert_eq!(
        pick.candidate.id, "atc_economy_big",
        "应按总运费最小化，而不是按档位最小化"
    );
    assert!((pick.freight - 97.74).abs() < 0.01, "实际 {}", pick.freight);
}

#[test]
fn best_method_uses_big_tier_for_oversize_or_unknown_dims() {
    let cfg = atc_cfg();
    let oversize = best_method(&cfg, "atc", 5.0, 70.0, 20.0, 20.0, 1000.0).expect("应有合格档位");
    assert_eq!(oversize.candidate.id, "atc_economy_big");
    let unknown =
        best_method(&cfg, "atc", 5.0, 0.0, 0.0, 0.0, 1000.0).expect("缺尺寸时应只剩无上限档位");
    assert_eq!(unknown.candidate.id, "atc_economy_big");
    assert!(unknown.rejected.iter().any(|r| r.contains("extra_small")));
}

#[test]
fn best_method_errors_when_provider_has_no_tier_methods() {
    let cfg = json!({"carriers":[{"id":"guoo","methods":[
        {"id":"air","name":"空运标准","fixed_fee_rmb":15.0,"per_kg_rate_rmb":32.0},
        {"id":"land","name":"陆运标准","fixed_fee_rmb":10.0,"per_kg_rate_rmb":22.0}
    ]}]});
    let err = best_method(&cfg, "guoo", 0.5, 20.0, 15.0, 10.0, 1000.0).unwrap_err();
    assert!(
        err.contains("没有可识别的档位方法"),
        "错误信息应指明档位规则缺失，实际: {}",
        err
    );
}

/// OGL 六档合成配置：档位由【货值 × 重量】决定，weight_basis 区分实重/体积重。
fn ogl_cfg() -> Value {
    json!({
        "volumetric_coeff": 12000,
        "carriers": [{
            "id": "ogl", "name": "OGL", "auto_match": true,
            "methods": [
                {"id":"ogl_extra_small","name":"OGL 特小件","fixed_fee_rmb":2.9,"per_kg_rate_rmb":24.7,"weight_basis":"physical","max_weight_kg":0.5,"max_value_rub":1500},
                {"id":"ogl_budget","name":"OGL 经济","fixed_fee_rmb":22.25,"per_kg_rate_rmb":16.4,"weight_basis":"physical","max_weight_kg":35,"max_value_rub":1500},
                {"id":"ogl_small","name":"OGL 标准小件","fixed_fee_rmb":15.48,"per_kg_rate_rmb":24.2,"weight_basis":"physical","max_weight_kg":2,"min_value_rub":1500,"max_value_rub":7000},
                {"id":"ogl_big","name":"OGL 标准大件","fixed_fee_rmb":34.82,"per_kg_rate_rmb":16.4,"weight_basis":"max","max_weight_kg":35,"min_value_rub":1500,"max_value_rub":7000},
                {"id":"ogl_premium_small","name":"OGL 高端小件","fixed_fee_rmb":21.28,"per_kg_rate_rmb":24.2,"weight_basis":"physical","max_weight_kg":5,"min_value_rub":7000},
                {"id":"ogl_premium_big","name":"OGL 高端大件","fixed_fee_rmb":59.97,"per_kg_rate_rmb":22.2,"weight_basis":"max","max_weight_kg":35,"min_value_rub":7000}
            ]
        }]
    })
}

#[test]
fn ogl_picks_tier_by_value_and_weight() {
    let cfg = ogl_cfg();
    let pick = |w: f64, v: f64| {
        best_method(&cfg, "ogl", w, 20.0, 15.0, 10.0, v)
            .expect("应有合格档位")
            .candidate
            .id
    };
    assert_eq!(pick(0.3, 1000.0), "ogl_extra_small", "0.3kg / 1000₽");
    assert_eq!(pick(1.0, 1000.0), "ogl_budget", "1kg / 1000₽");
    assert_eq!(pick(1.0, 5000.0), "ogl_small", "1kg / 5000₽");
    assert_eq!(pick(3.0, 5000.0), "ogl_big", "3kg / 5000₽");
    assert_eq!(pick(1.0, 9000.0), "ogl_premium_small", "1kg / 9000₽");
    assert_eq!(pick(6.0, 9000.0), "ogl_premium_big", "6kg / 9000₽");
}

/// 货值未知时只允许无货值上限的档位（保守：按最高货值档计费），绝不落进低货值档。
#[test]
fn ogl_unknown_value_never_uses_cheap_value_band() {
    let cfg = ogl_cfg();
    let cheap = best_method(&cfg, "ogl", 1.0, 20.0, 15.0, 10.0, 0.0).expect("应有兜底档位");
    assert_eq!(cheap.candidate.id, "ogl_premium_small");
    assert!(
        cheap.rejected.iter().any(|r| r.contains("ogl_budget")),
        "低货值档必须被排除，实际 {:?}",
        cheap.rejected
    );
}

/// physical 档只按实重计费：泡货不会把 Extra Small 抬成体积重价。
#[test]
fn ogl_physical_tier_ignores_volumetric_weight() {
    let cfg = ogl_cfg();
    let pick = best_method(&cfg, "ogl", 0.3, 30.0, 30.0, 30.0, 1000.0).expect("应有合格档位");
    assert_eq!(pick.candidate.id, "ogl_extra_small");
    assert!(
        (pick.freight - 10.31).abs() < 0.01,
        "按实重应为 10.31，实际 {}",
        pick.freight
    );
}

/// 真实配置冒烟：OGL 已开启自动匹配且能按货值选到档位。
/// ```text
/// DATA_DIR=$PWD/data cargo test --release --lib ogl_auto_on_real_config -- --ignored
/// ```
#[test]
#[ignore]
fn ogl_auto_on_real_config() {
    let res = crate::logistics::calculate_with_value("ogl", "auto", 1.0, 20.0, 15.0, 10.0, 5000.0);
    assert_eq!(
        res.get("ok").and_then(|v| v.as_bool()),
        Some(true),
        "实际: {}",
        res
    );
    assert_eq!(
        res.get("method").and_then(|v| v.as_str()),
        Some("ogl_small"),
        "实际: {}",
        res
    );
}

#[test]
fn ogl_boundary_stress_detects_470g_jump_and_skips_300g() {
    let cfg = ogl_cfg();
    // 470g / 1000₽：落在 OGL 特小件 500g 上限的 94% -> 跳档至 OGL 经济
    let stress =
        next_tier_shipping_stress_with_cfg(&cfg, "ogl", "auto", 0.47, [15.0, 10.0, 5.0], 1000.0)
            .expect("470g 贴近 500g 上限应触发压线涨档提示");
    assert_eq!(stress.current_tier, "OGL 特小件");
    assert_eq!(stress.next_tier, "OGL 经济");
    assert!(
        stress.next_freight > stress.current_freight + 10.0,
        "跳档运费应显著抬升：{} -> {}",
        stress.current_freight,
        stress.next_freight
    );

    // 300g / 1000₽：处于 60% 安全区 -> 不触发
    let safe =
        next_tier_shipping_stress_with_cfg(&cfg, "ogl", "auto", 0.30, [15.0, 10.0, 5.0], 1000.0);
    assert!(safe.is_none(), "300g 安全区不应触发压线");
}
