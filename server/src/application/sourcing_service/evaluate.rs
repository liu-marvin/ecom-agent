//! 单条货源利润评估：生效尺寸 → 运费 → 利润 → 达标判定（纯计算 + 日志，无 DB 副作用）。

use crate::application::now_str;
use crate::application::profit_calc::SourceProfitInfo;
use crate::collectors;
use crate::source_collector::SourceProduct;

use super::SourcingService;

/// 采购价下限：低于商品人民币价的该比例，判定为「疑似非同款」。
const MIN_SOURCE_PRICE_RATIO: f64 = 0.05;
/// 重量偏差倍数上限：货源与商品重量相差超过该倍数，判定为「疑似非同款」。
const MAX_WEIGHT_DEVIATION: f64 = 5.0;

impl SourcingService {
    /// 「同款合理性」守卫：判断一条图搜货源是否明显不是同款。
    ///
    /// 1688 拍立淘对带文案的主图常返回配件/周边（笔记本 → 塑料袋、屏幕挂灯），
    /// 这类货源成本极低、利润率高得离谱，若不拦截会被当成同款自动选中，
    /// 采购价、我的定价、竞品利润会连锁失真（真实事故：¥0.1 塑料袋当笔记本货源）。
    ///
    /// 返回 `Some(原因)` 表示疑似非同款；返回 `None` 表示通过。
    /// 判据只用「价格量级」与「重量量级」两个稳定信号，避免引入脆弱的标题匹配。
    ///
    /// 与 `relevance*` 闸门的分工：闸门在**入库前**按品类/型号/双向 5 倍价差丢弃
    /// 不相关货源（含拒因日志）；本函数是**利润判定阶段**的更宽松兜底，
    /// 只拦极端离谱的配件（20 倍价差 / 5 倍重量），且不丢弃货源，仅判不达标。
    /// 两者方向一致、阈值不同，闸门已丢弃的货源不会走到这里。
    pub(crate) fn source_mismatch_reason(
        it: &collectors::RawOzonItem,
        sp: &SourceProduct,
        basis_rmb: f64,
    ) -> Option<String> {
        if basis_rmb > 0.0 && sp.price > 0.0 && sp.price < basis_rmb * MIN_SOURCE_PRICE_RATIO {
            return Some(format!(
                "采购价 ¥{:.2} 不足商品人民币价 ¥{:.2} 的 {:.0}%，疑似非同款",
                sp.price,
                basis_rmb,
                MIN_SOURCE_PRICE_RATIO * 100.0
            ));
        }
        if it.weight_kg > 0.0 && sp.weight_kg > 0.0 {
            let ratio = sp.weight_kg / it.weight_kg;
            if ratio > MAX_WEIGHT_DEVIATION || ratio < 1.0 / MAX_WEIGHT_DEVIATION {
                return Some(format!(
                    "货源重量 {:.2}kg 与商品 {:.2}kg 相差 {:.1} 倍，疑似非同款",
                    sp.weight_kg, it.weight_kg, ratio
                ));
            }
        }
        None
    }

    /// 单条 1688 货源的利润评估（纯计算 + 必要日志，无 DB 副作用）。
    ///
    /// 把 `select_profitable_source` 主循环里的「生效尺寸 → 运费 → 利润 → 达标判定」抽成
    /// 单一职责的深模块：入参是商品、单条货源与已解析好的链路上下文（佣金率/广告费率/
    /// 物流商/汇率），返回 `SourceProfitInfo`；数据无效（价格或尺寸非法）时返回 `None` 由
    /// 调用方跳过。佣金率与广告费率在循环外解析一次后透传，避免每条货源重复计算。
    pub(crate) fn evaluate_one_source(
        it: &collectors::RawOzonItem,
        sp: &SourceProduct,
        rank: usize,
        provider: &str,
        method: &str,
        domestic: f64,
        agent: f64,
        other: f64,
        adr: f64,
        rate: f64,
        min_pm: f64,
        ccr: f64,
        // 按任务「核价方式」解析出的基准售价（卢布），与入库定价共用同一个 P。
        basis_rub: f64,
        logs: &mut Vec<String>,
    ) -> Option<SourceProfitInfo> {
        println!(
            "[{}][详细] sku={} 第{}条货源: 价格={}元, 运费={}元, 重量={}kg, 尺寸={}x{}x{}cm, MOQ={}",
            sp.platform,
            it.sku,
            rank,
            sp.price,
            sp.freight_price,
            sp.weight_kg,
            sp.length_cm,
            sp.width_cm,
            sp.height_cm,
            sp.moq
        );
        // 生效列最终值：优先商品已有值，否则货源侧值
        let weight = if it.weight_kg > 0.0 {
            it.weight_kg
        } else {
            sp.weight_kg
        };
        let l = if it.length_cm > 0.0 {
            it.length_cm
        } else {
            sp.length_cm
        };
        let w = if it.width_cm > 0.0 {
            it.width_cm
        } else {
            sp.width_cm
        };
        let h = if it.height_cm > 0.0 {
            it.height_cm
        } else {
            sp.height_cm
        };
        println!(
            "[{}][详细] sku={} 生效尺寸: 重量={}kg, 长={}cm, 宽={}cm, 高={}cm",
            sp.platform,it.sku, weight, l, w, h
        );
        if sp.price <= 0.0 || weight <= 0.0 || l < 0.0 || w < 0.0 || h < 0.0 {
            log::info!(
                "[{}] sku={}, 第{}条货源价格={}元, 生效尺寸: 重量={}kg, 长={}cm, 宽={}cm, 高={}cm 数据有误，跳过........ 🔙",
                sp.platform,it.sku, rank, sp.price, weight, l, w, h
            );
            return None;
        }
        // 国际/尾程运费（体积重量模型）；货值取采集价，供 OGL 按货值×重量自动选档
        let intl = Self::compute_intl_logistics(
            provider, method, weight, l, w, h, it.price, logs,
        );
        let tail = Self::compute_tail_logistics(weight, l, w, h, logs);
        println!(
            "[{}][详细] sku={} 运费计算: 国际={}元, 尾程={}元, 合计={}元",
            sp.platform,it.sku,
            intl,
            tail,
            intl + tail
        );
        // 基准售价由调用方按任务「核价方式」解析后传入，与入库定价共用同一个 P。
        // 首采没有逐卖家报价分布时 resolve_basis_for 回退平均天花板，此处不再另算。
        let basis_rmb = if Self::rate_valid(rate) && basis_rub > 0.0 {
            basis_rub * rate
        } else {
            0.0
        };
        println!(
            "[{}][详细] sku={} 利润计算: 汇率={}, 基准价(卢布)={}, 基准价(人民币)={}, 采购价={}元",
            sp.platform,it.sku, rate, basis_rub, basis_rmb, sp.price
        );
        // 同款合理性守卫：配件/周边必须先被拦掉，否则「廉价 → 利润率爆表 → 自动选中」，
        // 采购价与定价会一起失真。命中时仍返回该货源（selected=0 留档），但不参与达标。
        if let Some(reason) = Self::source_mismatch_reason(it, sp, basis_rmb) {
            println!("[{}][货源][非同款] sku={} 第{}条货源被拦截: {}", sp.platform,it.sku, rank, reason);
            logs.push(format!(
                "[{}] [{}]非同款 ❎ 第{}条货源（{}）: {}",
                now_str(),
                sp.platform,
                rank,
                sp.spec,
                reason
            ));
            return Some(SourceProfitInfo {
                source: sp.clone(),
                weight,
                length: l,
                width: w,
                height: h,
                intl_logistics: intl,
                tail_logistics: tail,
                category_commission_rate: ccr,
                ad_fee_rate: adr,
                profit_margin: 0.0,
                qualifies: false,
            });
        }
        let new_domestic = if sp.freight_price > 0.0 {
            sp.freight_price
        } else {
            domestic
        };
        let total_cost = sp.price + intl + tail + new_domestic + agent + other;
        let commission_amount = basis_rmb * ccr;
        let ad_amount = basis_rmb * adr;
        // 日志口径必须与 evaluate_profit 的 profit_at_price 一致：扣提现费、用生效国内运费。
        let withdrawal_rate = crate::config::withdrawal_fee_rate();
        let withdrawal_amount = basis_rmb * withdrawal_rate;
        let profit =
            basis_rmb - total_cost - commission_amount - ad_amount - withdrawal_amount;
        println!(
            "[{}][利润公式] sku={} 基准价(卢布)={:.2} 售价(人民币)={:.2} - 采购价={:.2} - 国际运费={:.2} - 尾程运费={:.2} - 国内运费={:.2} - 代理费={:.2} - 其他费用={:.2} - 佣金({:.1}%)={:.2} - 广告费({:.1}%)={:.2} - 提现费({:.1}%)={:.2} = 利润={:.2}",
            sp.platform,it.sku, basis_rub, basis_rmb, sp.price, intl, tail, new_domestic, agent, other, ccr * 100.0, commission_amount, adr * 100.0, ad_amount, withdrawal_rate * 100.0, withdrawal_amount, profit
        );
        let dec = Self::evaluate_profit(
            basis_rmb,
            sp.price,
            intl + tail,
            domestic,
            agent,
            other,
            ccr,
            adr,
            min_pm,
        );
        println!(
            "[{}][详细] sku={} 第{}条货源利润判定: 利润率={:.2}%, 要求={:.2}%, 是否达标={}",
            sp.platform,it.sku,
            rank,
            dec.margin * 100.0,
            min_pm * 100.0,
            dec.qualifies
        );

        Some(SourceProfitInfo {
            source: sp.clone(),
            weight,
            length: l,
            width: w,
            height: h,
            intl_logistics: intl,
            tail_logistics: tail,
            category_commission_rate: ccr,
            ad_fee_rate: adr,
            profit_margin: dec.margin,
            qualifies: dec.qualifies,
        })
    }
}
