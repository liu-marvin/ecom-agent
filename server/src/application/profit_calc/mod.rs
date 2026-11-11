//! 定价 / 利润 / 运费计算（深模块）。
//!
//! 从 `sourcing_service` 拆出的纯计算职责：只读入参（任务 / 商品 / 货源 / 物流配置 / 费率），
//! 不产生 DB 副作用，可独立单测。采购编排、入库落库仍留在 `sourcing_service`。
//!
//! 这些函数以 `impl SourcingService` 形式存在，仅为复用既有调用方 `Self::` / `SourcingService::`
//! 写法、避免改动采集与入库主链路的调用点；它们本身是无状态的纯计算。
//!
//! 实现拆分：3 个派生结果 struct + 入库定价 `compute_insert_pricing` / `rate_valid` 留在本门面层；
//! 物流 / 佣金 / 利润判定方法见 `methods` 子模块（固有 `impl` 块可跨文件拆分）。

use crate::application::sourcing_service::SourcingService;
use crate::application::f;
use crate::collectors;
use crate::config;
use crate::profit;
use crate::source_collector::SourceProduct;
use serde_json::Value;

mod methods;

/// `insert_product` 的定价 / 派生上下文（纯计算，无 DB 副作用）。
///
/// 从 667 行的 `insert_product` 中抽出，目的：让「定价口径」成为一个可单测的深模块
/// （接口小、职责单一），主函数只保留「去重 → 定价 → 字段映射 → 落库」的可读主干。
/// 字段即下游映射真正用到的全部派生值，不多不少。
#[derive(Debug, Clone)]
pub struct InsertPricing {
    /// 任务定价基准（"collection_price" / 跟卖价等），原样回填到商品行。
    pub price_basis: String,
    /// 其他费用率，原样回填到商品行。
    pub other: f64,
    /// 货源采购价。
    pub source_price: f64,
    /// 货源运费。
    pub source_freight_price: f64,
    /// 建议售价（人民币）：有市场基准时即天花板价，无基准时为成本反推价。
    pub my_price: f64,
    /// 按实际售价正算的销售毛利率（不再是固定的门槛值）。
    pub margin: f64,
    /// 竞品（跟卖最低价）在当前成本结构下的利润，用于比价展示。
    pub competitor_profit: f64,
    /// 货源状态："complete" / "partial" / 采集侧判定值。
    pub source_status: &'static str,
}

/// 利润判定决策（单商品即时链路）。
pub struct ProfitDecision {
    /// 是否达标（应入库）：利润率达标，或「无跟卖数据（basis_rmb<=0）」纳入人工判断。
    pub qualifies: bool,
    /// 实际利润率（用于日志；basis_rmb<=0 时记为 1.0 表示「纳人工」）。
    pub margin: f64,
}

/// 单条货源的利润计算结果与元数据。
///
/// 用于 `select_profitable_source` 批量返回全部候选货源（含达标与未达标），
/// 便于调用方一次性入库 `product_sources` 并在前端展示各货源利润率。
pub struct SourceProfitInfo {
    /// 原始货源数据。
    pub source: SourceProduct,
    /// 生效重量（kg）。
    pub weight: f64,
    /// 生效长度（cm）。
    pub length: f64,
    /// 生效宽度（cm）。
    pub width: f64,
    /// 生效高度（cm）。
    pub height: f64,
    /// 国际运费（元）。
    pub intl_logistics: f64,
    /// 尾程运费（元）。
    pub tail_logistics: f64,
    /// 类目佣金率。
    pub category_commission_rate: f64,
    /// 广告费率。
    pub ad_fee_rate: f64,
    /// 实际利润率。
    pub profit_margin: f64,
    /// 是否达到任务设定的最低利润率。
    pub qualifies: bool,
}

impl SourcingService {
    /// 计算入库所需的定价与派生字段。
    ///
    /// 纯计算：只读 `task` / `it` / `source` 与传入的物流、费率、汇率，不做任何 DB 读写，
    /// 因此可直接单测（见 `tests_sourcing_service.rs`）。
    /// 定价口径：售价取任务「核价方式」解析出的市场基准价（卢布 × 汇率），
    /// 与门槛判定、实时核价、货源重算共用 `resolve_basis_rub_for_item`；
    /// `min_profit_margin` 仅作准入线；无市场基准时回退按门槛利润率反推成本定价。
    pub(crate) fn compute_insert_pricing(
        task: &Value,
        it: &collectors::RawOzonItem,
        source: Option<&SourceProduct>,
        eff_weight: f64,
        eff_l: f64,
        eff_w: f64,
        eff_h: f64,
        intl: f64,
        tail: f64,
        ccr: f64,
        adr: f64,
        rate: f64,
    ) -> InsertPricing {
        let price_basis = task
            .get("price_basis")
            .and_then(|v| v.as_str())
            .unwrap_or("collection_price")
            .to_string();
        // 货源运费优先于任务默认值，与 evaluate_one_source 的成本口径保持一致。
        let domestic = source
            .filter(|s| s.freight_price > 0.0)
            .map(|s| s.freight_price)
            .unwrap_or_else(|| f(task, "domestic_logistics"));
        let agent = f(task, "agent_fee");
        let other = f(task, "other_fee");
        let tm = f(task, "min_profit_margin");

        let source_price = source.map(|s| s.price).unwrap_or(0.0);
        let source_freight_price = source.map(|s| s.freight_price).unwrap_or(0.0);
        let input = profit::PricingInput {
            source_price,
            domestic_logistics: domestic,
            intl_logistics: intl + tail,
            agent_fee: agent,
            other_fee: other,
            category_commission_rate: ccr,
            ad_fee_rate: adr,
            target_margin: tm,
            withdrawal_fee_rate: config::withdrawal_fee_rate(),
        };

        // 与门槛判定 / 实时核价 / 货源重算共用同一解析：首采入库价不再恒按
        // (采集价+跟卖最低价)/2，避免打开核价弹窗时售价突然跳变。
        // 首采只有面板聚合跟卖值，没有逐卖家报价分布，统计口径会自动回退平均天花板。
        let pricing_scope = task
            .get("pricing_scope")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        let (ceiling_rub, basis_st) =
            Self::resolve_basis_rub_for_item(it, &price_basis, pricing_scope);
        if basis_st.fallback {
            log::warn!(
                "[定价] sku={} 核价方式 {} 无跟卖报价分布，回退平均天花板 {:.2}₽",
                it.sku,
                price_basis,
                ceiling_rub
            );
        }
        let ceiling_rmb = if Self::rate_valid(rate) && ceiling_rub > 0.0 {
            ceiling_rub * rate
        } else {
            0.0
        };
        let priced = profit::price_at_ceiling(ceiling_rmb, &input);
        if priced.fallback {
            log::warn!(
                "[定价] sku={} 缺市场基准价或汇率，回退按门槛 {:.1}% 反推成本定价",
                it.sku,
                tm * 100.0
            );
        }
        let my_price = priced.my_price;
        let margin = priced.margin;

        // 竞品利润仍按「跟卖最低价优先，否则采集价」反算，仅用于比价展示；
        // 与上面的定价天花板是两条独立口径，勿混用。
        let competitor_ref_rmb = profit::competitor_reference_rmb(it.price, it.follow_lowest, rate);
        let competitor_profit = profit::competitor_profit_at(competitor_ref_rmb, &input);

        // 货源状态：有来源且关键字段齐全 → complete，否则 partial；无来源沿用 item 判定。
        let source_status = Self::resolve_insert_source_status(
            source,
            it,
            [eff_weight, eff_l, eff_w, eff_h],
        );

        InsertPricing {
            price_basis,
            other,
            source_price,
            source_freight_price,
            my_price,
            margin,
            competitor_profit,
            source_status,
        }
    }

    /// 入库货源状态判定（纯函数，从主流程拆出以控制函数体积）。
    fn resolve_insert_source_status(
        source: Option<&SourceProduct>,
        it: &collectors::RawOzonItem,
        dims: [f64; 4],
    ) -> &'static str {
        match source {
            Some(s)
                if s.price > 0.0
                    && dims[0] > 0.0
                    && dims[1] > 0.0
                    && dims[2] > 0.0
                    && dims[3] > 0.0 =>
            {
                "complete"
            }
            Some(_) => "partial",
            None => it.resolve_source_status().as_str(),
        }
    }

    /// 汇率有效性（纯函数，可单测 B-7）：`rate <= 0` 视为无效，利润判定将按 0 处理，
    /// 避免「全部合格」误判。
    pub fn rate_valid(rate: f64) -> bool {
        rate > 0.0
    }
}
