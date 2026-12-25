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
/// 尺寸偏差倍数上限：逐维比较的最大比值超过该倍数，判定为「疑似非同款」。
const MAX_SIZE_DEVIATION: f64 = 5.0;

/// 货源与商品逐维尺寸比较，取最大偏差比。任一维缺失（<=0）只跳过该维。
fn max_size_ratio(it: &collectors::RawOzonItem, sp: &SourceProduct) -> f64 {
    [
        (it.length_cm, sp.length_cm),
        (it.width_cm, sp.width_cm),
        (it.height_cm, sp.height_cm),
    ]
    .iter()
    .map(|(a, b)| super::relevance_text::ratio(*a, *b))
    .fold(0.0, f64::max)
}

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
        // 尺寸量级复核（零依赖）：两侧都有尺寸时，逐维比较取最大偏差。
        // 典型命中：耳机(10x10x3cm) vs 连衣裙(120x0x0cm)。
        // 口径不可比时跳过——货源标「整箱/套装/多件」时其尺寸是整包值，
        // 与 Ozon 单件净尺寸对比会误杀同款（历史 51.6% 误杀教训）。
        let src_text = [
            sp.spec.as_str(),
            sp.product_name.as_str(),
            sp.description.as_str(),
        ]
        .join(" ");
        if !super::relevance_rules::bulk_pack_marker(&src_text) {
            let size_ratio = max_size_ratio(it, sp);
            if size_ratio > MAX_SIZE_DEVIATION {
                return Some(format!(
                    "货源尺寸与商品尺寸相差 {:.1} 倍，疑似非同款",
                    size_ratio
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
        // 随售价流失的损耗准备金/汇损缓冲与固定包材费，与入库定价同口径。
        return_reserve_rate: f64,
        fx_buffer_rate: f64,
        packaging_fee: f64,
        vat_rate: f64,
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
        // 生效列最终值：商品 Ozon 值优先，缺值回退货源值。
        // 判定 / 入库 / 重算三条定价链共用 `effective_dims`（主理人终裁②），
        // 杜绝各算一套生效尺寸 → 各算一套运费 → 判定 margin 与落库 margin 分叉。
        let [weight, l, w, h] = Self::effective_dims(
            [it.weight_kg, it.length_cm, it.width_cm, it.height_cm],
            [sp.weight_kg, sp.length_cm, sp.width_cm, sp.height_cm],
        );
        println!(
            "[{}][详细] sku={} 生效尺寸: 重量={}kg, 长={}cm, 宽={}cm, 高={}cm",
            sp.platform, it.sku, weight, l, w, h
        );
        if sp.price <= 0.0 || weight <= 0.0 || l < 0.0 || w < 0.0 || h < 0.0 {
            log::info!(
                "[{}] sku={}, 第{}条货源价格={}元, 生效尺寸: 重量={}kg, 长={}cm, 宽={}cm, 高={}cm 数据有误，跳过........ 🔙",
                sp.platform,it.sku, rank, sp.price, weight, l, w, h
            );
            return None;
        }
        // 国际运费（体积重量模型）；货值取采集价，供 OGL 按货值×重量自动选档
        // OGL 官方费率已为门到门全含，包含俄罗斯境内尾程派送费用，不再单独计算 tail_logistics
        let intl = Self::compute_intl_logistics(provider, method, weight, l, w, h, it.price, logs);
        let tail = 0.0;
        println!(
            "[{}][详细] sku={} 运费计算: 国际={}元 (已含尾程), 合计={}元",
            sp.platform, it.sku, intl, intl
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
            sp.platform, it.sku, rate, basis_rub, basis_rmb, sp.price
        );
        // 同款合理性守卫：配件/周边必须先被拦掉，否则「廉价 → 利润率爆表 → 自动选中」，
        // 采购价与定价会一起失真。命中时仍返回该货源（selected=0 留档），但不参与达标。
        if let Some(reason) = Self::source_mismatch_reason(it, sp, basis_rmb) {
            println!(
                "[{}][货源][非同款] sku={} 第{}条货源被拦截: {}",
                sp.platform, it.sku, rank, reason
            );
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
                tail_logistics: 0.0, // OGL 已含尾程
                category_commission_rate: ccr,
                ad_fee_rate: adr,
                profit_margin: 0.0,
                qualifies: false,
            });
        }
        // 判定链使用任务默认 domestic(8.0)；入库 / 重算链使用 fp>0?fp:8.0。
        // 两套口径由 [decision_snapshot] 的 .domestic_used 与 .cost.insert_domestic_used
        // 分别留痕，不在此合并（终裁②只统一生效属性，未授权改定价口径）。
        //
        // 利润公式日志必须与判定口径完全一致：复用 build_eval_pricing_input + profit_at_price
        // （与 decide_pricing 共享 fixed_cost/variable_rate），包含 VAT / OGL 电子服务费 /
        // 支付手续费 / 退货准备金 / 汇损缓冲 / 包材费。此前手抄公式漏掉这些项，导致
        // 「日志利润为正但判定利润率为负」的误导。
        let log_input = Self::build_eval_pricing_input(
            basis_rub,
            rate,
            sp.price,
            intl + tail,
            domestic,
            agent,
            other,
            ccr,
            adr,
            min_pm,
            return_reserve_rate,
            fx_buffer_rate,
            packaging_fee,
            vat_rate,
        );
        // 基准价缺失（Ozon 未采到售价）时，售价=0 下的"利润公式"会算出 -采购价 这种
        // 无意义数字（如 -70136），误导排查。此时明确日志说明无法测算，跳过公式行；
        // 判定仍照常调用 evaluate_profit（它会在无天花板时返回 qualifies=false 纳入人工）。
        if basis_rmb <= 0.0 {
            println!(
                "[{}][利润公式] sku={} 基准价缺失（采集价/跟卖价均未取到），无法测算利润，跳过判定（采购价={:.2}元）",
                sp.platform, it.sku, sp.price
            );
        } else {
            let bd = crate::profit::profit_at_price(basis_rmb, &log_input);
            let g = |k: &str| -> f64 { bd.get(k).and_then(|v| v.as_f64()).unwrap_or(0.0) };
            println!(
                "[{}][利润公式] sku={} 基准价(卢布)={:.2} 售价(人民币)={:.2} - 采购价={:.2} - 国际运费={:.2}(已含尾程) - 国内运费={:.2} - 代理费={:.2} - 其他费用={:.2} - 佣金={:.2} - 广告费={:.2} - 提现费={:.2} - 支付手续费={:.2} - 退货准备金={:.2} - 汇损缓冲={:.2} - 包材费={:.2} - VAT={:.2} - OGL电子服务费={:.2} = 利润={:.2}（利润率={:.2}%，固定成本={:.2}，变动费率={:.2}）",
                sp.platform, it.sku, basis_rub, basis_rmb, sp.price, intl, domestic, agent, other,
                g("commission_amt"), g("ad_amt"), g("withdrawal_amt"), g("payment_processing_amt"),
                g("return_reserve_amt"), g("fx_buffer_amt"), log_input.packaging_fee, g("vat_amt"),
                g("ogl_electronic_service_fee"), g("profit"), g("profit_margin") * 100.0,
                g("cost_fixed"), g("variable_rate")
            );
        }
        let dec = Self::evaluate_profit_with_vat(
            basis_rmb,
            basis_rub, // 基准售价（卢布），用于计算 OGL 电子服务费
            rate,      // 汇率，用于将 OGL 电子服务费从卢布折算为人民币
            sp.price,
            intl + tail,
            domestic,
            agent,
            other,
            ccr,
            adr,
            min_pm,
            return_reserve_rate,
            fx_buffer_rate,
            packaging_fee,
            vat_rate,
        );
        println!(
            "[{}][详细] sku={} 第{}条货源利润判定: 利润率={:.2}%, 要求={:.2}%, 是否达标={}",
            sp.platform,
            it.sku,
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
            tail_logistics: 0.0, // OGL 已含尾程
            category_commission_rate: ccr,
            ad_fee_rate: adr,
            profit_margin: dec.margin,
            qualifies: dec.qualifies,
        })
    }
}
