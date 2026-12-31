//! 批次 2「定价/判定一致性护栏」回归测试（先红后绿）。
//!
//! 两条独立实证（实读：日志为百分数、DB 为小数，跨层比较须 ÷100 归一）：
//! - sku=5656059296（真实 id=839）：判定 33.84% → 落库 -5.43%，intl+tail
//!   22.86 → 64.65 元，漂移 0.3927（终裁②统一生效属性修的是这一条）。
//! - id=842 / sku=1616105448 / fp=12.0：判定 35.48% → DB 31.50%，漂移
//!   0.0398（两套 dom 口径分叉，本批按裁决不改、由快照分列留痕）。
//! 报告旧表述里的「判定→入库压低」实为 proxy_dom8 与 proxy_domfp 两套口径之
//! 差，不是判定链自身压低量，已作废，本文件不再引用。
//!
//! 合成夹具（不作实证归因）：weight/dims/price 均为刻意构造的行为断言输入；
//! product.id/sku 用真实对应 839 / 5656059296，sp.freight_price=0 使 dom 回退
//! 任务默认、两套口径相等，隔离「生效属性统一」这一可达目标；842 的 fp=12.0
//! 分叉由 test_decision_snapshot_keeps_raw_values_and_null_semantics 单独覆盖。
//!
//! 断言行为契约（不断言实现细节）：三条链对同一商品+同一货源给出同一生效
//! 属性/运费/利润率；终裁③护栏破门槛时不覆盖、不删行；快照保留回填前货源
//! 原值、缺值写 Null、三套 domestic 键分列、effective.provenance 可归因。

use super::*;
use crate::application::profit_calc::SourceProfitInfo;
use crate::collectors::RawOzonItem;

/// 与任务 164 一致的核价口径（`price_basis=collection_price`）。
const RATE: f64 = 0.08;
const CCR: f64 = 0.10;
const ADR: f64 = 0.03;
const MIN_PM: f64 = 0.3;
// 提高基准价以抵消 VAT+OGL费用，使毛利率 >= 30%
// cost = 60 + 27.58 + 8 + 4.8 = 100.38, variable_rate = 0.2967
// margin = 1 - 100.38/basis_rmb - 0.2967 >= 0.3 -> basis_rmb >= 249
// 使用 3200 * 0.08 = 256
const BASIS_RUB: f64 = 3200.0;
const DOMESTIC_DEFAULT: f64 = 8.0;

/// 商品 Ozon 值（判定链生效值）与货源值（旧重算链生效值）刻意拉开：
/// 商品 0.5kg / 10×10×10cm，货源 2.0kg / 32×32×32cm（体积重 2.73kg）。
/// 两者都过「同款合理性」守卫：价比 60/240=0.25 > 0.05、重比 2.0/0.5=4 < 5。
fn fixture() -> (RawOzonItem, SourceProduct, Value) {
    let it = RawOzonItem {
        sku: 5656059296,
        price: BASIS_RUB,
        follow_lowest: BASIS_RUB,
        weight_kg: 0.5,
        length_cm: 10.0,
        width_cm: 10.0,
        height_cm: 10.0,
        ..Default::default()
    };
    let sp = SourceProduct {
        price: 60.0,
        freight_price: 0.0,
        weight_kg: 2.0,
        length_cm: 32.0,
        width_cm: 32.0,
        height_cm: 32.0,
        ..Default::default()
    };
    // 首采落库行：weight/dims 写的是判定链生效值（= 商品 Ozon 值）。
    let product = serde_json::json!({
        "id": 839,
        "sku": 5656059296i64,
        "collection_price": BASIS_RUB,
        "price_basis": "collection_price",
        "weight_kg": 0.5,
        "length_cm": 10.0,
        "width_cm": 10.0,
        "height_cm": 10.0,
        "profit_margin": 0.3384,
    });
    (it, sp, product)
}

fn task() -> Value {
    serde_json::json!({
        "min_profit_margin": MIN_PM,
        "domestic_logistics": DOMESTIC_DEFAULT,
        "price_basis": "collection_price",
        "agent_fee": 0.0,
        "other_fee": 0.0,
    })
}

/// 首采判定链：单源利润评估（生效属性 → 运费 → margin → 达标判定）。
fn decision_info(it: &RawOzonItem, sp: &SourceProduct) -> SourceProfitInfo {
    let mut logs = Vec::new();
    SourcingService::evaluate_one_source(
        it,
        sp,
        1,
        "ogl",
        "ogl_small",
        DOMESTIC_DEFAULT,
        0.0,
        0.0,
        ADR,
        RATE,
        MIN_PM,
        CCR,
        BASIS_RUB,
        0.0,
        0.0,
        0.0,
        0.1667,
        &mut logs,
    )
    .expect("有效货源应返回 SourceProfitInfo")
}

/// 红灯 1：判定链与 enrichment 重算链必须取同一个生效属性。
/// 事故根因（终裁②）：判定链「商品 Ozon 值优先」，重算链旧口径「货源值优先」，
/// 同一商品算出两套重量/尺寸 → 两套运费。
#[test]
fn test_three_chains_share_effective_attributes() {
    let (it, sp, product) = fixture();
    let decision = decision_info(&it, &sp);
    let eff = SourcingService::resolve_effective_attributes(&product, &sp);
    let d = [
        decision.weight,
        decision.length,
        decision.width,
        decision.height,
    ];
    let e = [eff.weight, eff.length, eff.width, eff.height];
    assert!(
        d.iter().zip(e.iter()).all(|(a, b)| (a - b).abs() < 1e-9),
        "判定链 {:?} 与重算链 {:?} 生效属性必须一致（商品 Ozon 值优先）",
        d,
        e
    );
}

/// 红灯 2：判定/入库两条链在生效属性统一后给出同一利润率。
/// 夹具 fp=0 → 两链 dom 均回退任务默认 8.0，可 isolates 生效属性分叉的影响；
/// fp≠默认造成的两套 dom 差值属裁决明确保留的分列口径，由快照留痕，不在本用例断言。
#[test]
fn test_decision_profit_margin_matches_insert_db_margin() {
    let (it, sp, _) = fixture();
    let decision = decision_info(&it, &sp);
    let insert = SourcingService::compute_insert_pricing(
        &task(),
        &it,
        Some(&sp),
        decision.weight,
        decision.length,
        decision.width,
        decision.height,
        decision.intl_logistics,
        decision.tail_logistics,
        decision.category_commission_rate,
        decision.ad_fee_rate,
        RATE,
    );
    let diff = (decision.profit_margin - insert.margin).abs();
    assert!(
        diff <= 0.01,
        "判定 {:.4} 与入库 {:.4} 差 {:.4} 应 ≤0.01",
        decision.profit_margin,
        insert.margin,
        diff
    );
}

/// 红灯 3：enrichment 重算链的运费与利润率必须与判定链一致，且重算后不破门槛
/// （复现「33.84% 被覆盖成 -5.43%」）。全部调用生产函数，不复制公式。
#[test]
fn test_recompute_chain_freight_and_margin_match_decision() {
    let (it, sp, product) = fixture();
    let decision = decision_info(&it, &sp);
    let eff = SourcingService::resolve_effective_attributes(&product, &sp);
    let mut logs = Vec::new();
    let intl = SourcingService::compute_intl_logistics(
        "ogl",
        "ogl_small",
        eff.weight,
        eff.length,
        eff.width,
        eff.height,
        it.price,
        &mut logs,
    );
    let tail = SourcingService::compute_tail_logistics(
        eff.weight, eff.length, eff.width, eff.height, &mut logs,
    );
    // OGL 官方费率已含尾程，重算链仅使用 intl（不再叠加 tail）
    // 计算 OGL 电子服务费（与判定链一致）：min(200, max(15, 货件价值 × 2%)) × 汇率
    let ogl_electronic_fee_rub =
        crate::profit::calc_ogl_electronic_service_fee_rub(BASIS_RUB) * RATE;
    let decision_recomputed = crate::profit::decide_pricing(
        BASIS_RUB * RATE,
        &crate::profit::PricingInput {
            source_price: sp.price,
            domestic_logistics: DOMESTIC_DEFAULT,
            intl_logistics: intl, // OGL 已含尾程
            agent_fee: 0.0,
            other_fee: 0.0,
            return_reserve_rate: 0.0,
            fx_buffer_rate: 0.0,
            packaging_fee: 0.0,
            ogl_electronic_service_fee_rub: ogl_electronic_fee_rub,
            category_commission_rate: CCR,
            ad_fee_rate: ADR,
            withdrawal_fee_rate: crate::config::withdrawal_fee_rate(),
            payment_processing_fee_rate: crate::config::payment_processing_fee_rate(),
            vat_rate: crate::config::vat_rate(),
            target_margin: MIN_PM,
        },
    );
    let recomputed_margin = decision_recomputed.actual_margin;
    let df = decision.intl_logistics + decision.tail_logistics;
    let rf = intl + tail;
    assert!(
        (df - rf).abs() < 1e-6,
        "重算链运费 {:.2} 与判定链 {:.2} 不一致（事故：22.86 → 64.65）",
        rf,
        df
    );
    let diff = (decision.profit_margin - recomputed_margin).abs();
    assert!(
        diff <= 0.01,
        "判定 {:.4} 被重算覆盖成 {:.4}（差 {:.4} >0.01）",
        decision.profit_margin,
        recomputed_margin,
        diff
    );
    assert!(
        recomputed_margin >= MIN_PM,
        "重算后 margin {:.4} 跌破门槛（事故 -5.43%）",
        recomputed_margin
    );
}

/// 绿灯 4：终裁②共享取值函数——商品 Ozon 值优先、缺值回退货源值。
#[test]
fn test_effective_dims_ozon_priority_with_source_fallback() {
    let dims = SourcingService::effective_dims([0.5, 10.0, 0.0, 0.0], [2.0, 32.0, 8.0, 5.0]);
    assert_eq!(
        dims,
        [0.5, 10.0, 8.0, 5.0],
        "商品有值优先；weight/length 取商品、width/height 缺值回退货源"
    );
}

/// 绿灯 5：终裁③护栏——破门槛时不得覆盖、不得删行（apply=false + 返回覆盖前值）。
#[test]
fn test_guard_keeps_decision_profit_margin_when_recomputed_below_threshold() {
    let guard = SourcingService::guard_recomputed_margin(0.3384, -0.0543, MIN_PM);
    assert!(!guard.apply, "破门槛不得用重算值覆盖 DB 现值");
    assert!(
        (guard.margin - 0.3384).abs() < 1e-9,
        "应保留覆盖前 0.3384 供打标告警，落库值 {} 不得变成 -0.0543",
        guard.margin
    );
}

/// 绿灯 6：终裁③护栏——重算达标时允许按重算值覆盖。
#[test]
fn test_guard_allows_qualified_recomputed_margin() {
    let guard = SourcingService::guard_recomputed_margin(0.3384, 0.41, MIN_PM);
    assert!(guard.apply, "达标重算应允许覆盖");
    assert!((guard.margin - 0.41).abs() < 1e-9);
}

/// 绿灯 7：终裁②配套① + 裁决 A——判定侧快照保留回填前货源原始值、缺值写 Null、
/// 三套 domestic 键分列、effective.provenance 可归因、pid 关联。
/// 用 842 反例的 fp=12.0 制造两套 dom 分叉，验证「分列留痕」而非合并。
#[test]
fn test_decision_snapshot_keeps_raw_values_and_null_semantics() {
    let (_, mut sp, product) = fixture();
    sp.freight_price = 12.0;
    let snap = SourcingService::build_decision_snapshot(839, &product, &sp, &task());
    let raw = &snap["source"]["raw"];
    let original = [
        raw["weight_kg"].as_f64().unwrap(),
        raw["freight_price"].as_f64().unwrap(),
        raw["length_cm"].as_f64().unwrap(),
    ];
    assert_eq!(original, [2.0, 12.0, 32.0], "快照必须保留回填前货源原始值");
    assert_eq!(snap["pid"].as_i64().unwrap(), 839, "两行日志用 pid 关联");
    assert!(
        (snap["effective"]["weight_kg"].as_f64().unwrap() - 0.5).abs() < 1e-9,
        "生效值应另记为商品 Ozon 值 0.5"
    );
    assert_eq!(snap["effective"]["provenance"]["weight"], "product");
    // 三套 dom 口径分别记录、不得合并：判定恒 8.0，入库/打印按 fp=12.0。
    assert!((snap["domestic_used"].as_f64().unwrap() - 8.0).abs() < 1e-9);
    assert!((snap["cost"]["insert_domestic_used"].as_f64().unwrap() - 12.0).abs() < 1e-9);
    assert!((snap["domestic_log_printed"].as_f64().unwrap() - 12.0).abs() < 1e-9);
    // 缺值必须 Value::Null 而非 0（对齐 product_raw.rs::null_if_zero）：
    // 实读 selected=1 的 34 行里 length/width/height 各 18 行 NULL。
    sp.length_cm = 0.0;
    let snap2 = SourcingService::build_decision_snapshot(839, &product, &sp, &task());
    assert!(
        snap2["source"]["raw"]["length_cm"].is_null(),
        "货源 length_cm 缺失必须写 Null，不得写 0（否则与真实 0 混淆）"
    );
    assert!(
        (snap2["effective"]["length_cm"].as_f64().unwrap() - 10.0).abs() < 1e-9,
        "货源缺 length 应回退商品 Ozon 值 10.0"
    );
    assert_eq!(snap2["effective"]["provenance"]["length"], "product");
    // 商品与货源两侧皆缺时才记 none（「无法归因行数=0」判据的另一分支）。
    let empty = serde_json::json!({
        "id": 839, "sku": 5656059296i64, "profit_margin": 0.3384,
        "weight_kg": 0.0, "length_cm": 0.0, "width_cm": 0.0, "height_cm": 0.0,
    });
    let snap3 = SourcingService::build_decision_snapshot(839, &empty, &sp, &task());
    assert_eq!(snap3["effective"]["provenance"]["length"], "none");
}

/// 绿灯 8：直接跑重算链纯计算（显式 rate，三链统一后），其 margin 必须与判定链
/// 一致且达标 —— 这是「新任务 profit_margin<0.3 = 0」的代码侧保证。
#[test]
fn test_recompute_pricing_matches_decision_with_unified_chains() {
    let (it, sp, product) = fixture();
    let decision = decision_info(&it, &sp);
    let eff = SourcingService::resolve_effective_attributes(&product, &sp);
    let mut logs = Vec::new();
    let intl = SourcingService::compute_intl_logistics(
        "ogl",
        "ogl_small",
        eff.weight,
        eff.length,
        eff.width,
        eff.height,
        it.price,
        &mut logs,
    );
    let tail = SourcingService::compute_tail_logistics(
        eff.weight, eff.length, eff.width, eff.height, &mut logs,
    );
    let recomputed = SourcingService::compute_recompute_pricing(
        &sp,
        &product,
        &task(),
        &eff,
        CCR,
        ADR,
        intl,
        tail,
        RATE,
    );
    let diff = (decision.profit_margin - recomputed.margin).abs();
    assert!(
        diff <= 0.01,
        "统一取值链后重算 margin {:.4} 与判定 {:.4} 差 {:.4} 应 ≤0.01",
        recomputed.margin,
        decision.profit_margin,
        diff
    );
    assert!(
        recomputed.margin >= MIN_PM,
        "重算后 margin {:.4} 不得低于门槛",
        recomputed.margin
    );
    assert!(
        (recomputed.hypothetical_price_cny - 256.0).abs() < 0.5,
        "假设售价(@挂牌基准) 应为 collection_price * rate = 256，实际 {}",
        recomputed.hypothetical_price_cny
    );
    assert!(
        recomputed.hypothetical_profit_cny.is_finite(),
        "假设利润(@挂牌基准) 必须为有限数值"
    );
    assert!(
        recomputed.hypothetical_margin.is_finite(),
        "假设利润率(@挂牌基准) 必须为有限数值"
    );
}

/// 绿灯 9：collection_price 口径下售价恒为采集价、offers 完全不参与；
/// fallback 只是「空报价分布」标记 —— 这是旧 WARN「回退平均天花板」被判误导的依据。
#[test]
fn test_collection_price_basis_price_independent_of_offers() {
    use crate::application::offer_stats::{FollowOffer, ScopeFilter};
    let offers = vec![
        FollowOffer::new(500.0, Default::default()),
        FollowOffer::new(900.0, Default::default()),
    ];
    let (ceiling, st) = crate::application::offer_stats::resolve_basis_for(
        "collection_price",
        &offers,
        BASIS_RUB,
        500.0,
        ScopeFilter::All,
    );
    assert!(
        (ceiling - BASIS_RUB).abs() < 1e-9,
        "直取口径售价应为采集价 3000₽，实际 {}",
        ceiling
    );
    assert_eq!(st.sample, 2, "offers 只用于统计留痕，不参与售价");
}

#[test]
fn test_recompute_pricing_preserves_decision_warnings_and_breakeven() {
    let (_it, mut sp, mut product) = fixture();
    // 把货源价格调高使利润低于 30% 门槛，触发 profit::decide_pricing 原生警告
    sp.price = 180.0;
    product["category_commission_rate"] = serde_json::json!(CCR);
    product["ad_fee_rate"] = serde_json::json!(ADR);
    let eff = SourcingService::resolve_effective_attributes(&product, &sp);
    let mut logs = Vec::new();
    let intl = SourcingService::compute_intl_logistics(
        "ogl",
        "ogl_small",
        eff.weight,
        eff.length,
        eff.width,
        eff.height,
        BASIS_RUB,
        &mut logs,
    );
    let recomputed = SourcingService::compute_recompute_pricing(
        &sp,
        &product,
        &task(),
        &eff,
        CCR,
        ADR,
        intl,
        0.0,
        RATE,
    );
    assert!(
        !recomputed.warnings.is_empty(),
        "低毛利时原生预警不得被清空"
    );
    assert!(!recomputed.decision.is_empty(), "pricing_decision 不得为空");
    assert!(recomputed.breakeven_price > 0.0, "breakeven_price 应为正数");
}
