//! `profit_calc` 的物流 / 佣金 / 利润判定方法（从主模块拆出，降低单文件体积）。
//!
//! 这些函数仍是 `SourcingService` 的固有方法（`impl SourcingService` 可跨文件拆分），
//! 调用方 `SourcingService::*` / `self::*` 写法与路径不变。纯计算、无 DB 副作用。

use crate::application::now_str;
use crate::application::sourcing_service::SourcingService;
use crate::application::profit_calc::ProfitDecision;
use crate::collectors;
use crate::config;
use crate::logistics;
use crate::profit;
use crate::tariff;

impl SourcingService {
    /// 国际运费（体积重量模型）：优先按物流配置（`provider`+`method`）计算，失败/未配置按 0。
    /// `value_rub` 是商品货值（采集价，卢布）：OGL 六档按【货值 × 重量】分档，
    /// 选「自动匹配」时据此挑档；未知传 0（只允许无货值上限的档位，保守计费）。
    pub fn compute_intl_logistics(
        provider: &str,
        method: &str,
        weight: f64,
        l: f64,
        w: f64,
        h: f64,
        value_rub: f64,
        logs: &mut Vec<String>,
    ) -> f64 {
        log::info!(
            "[compute_intl_logistics] 输入: provider='{}', method='{}', weight={}kg, l={}cm, w={}cm, h={}cm, 货值={}₽",
            provider, method, weight, l, w, h, value_rub
        );
        if provider.is_empty() || method.is_empty() {
            log::warn!(
                "[compute_intl_logistics] 国际运费未配置: provider='{}', method='{}'，按 0 计算",
                provider,
                method
            );
            logs.push(format!(
                "[{}] 国际运费未配置物流商或运输方式，按 0 计算",
                now_str()
            ));
            return 0.0;
        }
        let res = logistics::calculate_with_value(provider, method, weight, l, w, h, value_rub);
        log::info!("[compute_intl_logistics] 计算结果: {:?}", res);
        if res.get("ok").and_then(|v| v.as_bool()) == Some(true) {
            let freight = res.get("freight").and_then(|v| v.as_f64()).unwrap_or(0.0);
            log::info!("[compute_intl_logistics] 国际运费={}元", freight);
            freight
        } else {
            if weight <= 0.0 {
                logs.push(format!(
                    "[{}] 未能自动获取商品重量，国际运费按 0 计算",
                    now_str()
                ));
            } else {
                logs.push(format!(
                    "[{}] 国际运费计算失败：{}",
                    now_str(),
                    res["error"].as_str().unwrap_or("未知")
                ));
            }
            0.0
        }
    }

    /// 尾程运费（俄罗斯境内末端配送）：按物流配置中的区域费率计算，失败/未配置按 0。
    pub fn compute_tail_logistics(
        weight: f64,
        l: f64,
        w: f64,
        h: f64,
        logs: &mut Vec<String>,
    ) -> f64 {
        log::info!(
            "[compute_tail_logistics] 输入: weight={}kg, l={}cm, w={}cm, h={}cm",
            weight,
            l,
            w,
            h
        );
        let res = logistics::calculate_tail(weight, l, w, h, "");
        log::info!("[compute_tail_logistics] 计算结果: {:?}", res);
        if res.get("ok").and_then(|v| v.as_bool()) == Some(true) {
            let freight = res.get("freight").and_then(|v| v.as_f64()).unwrap_or(0.0);
            log::info!("[compute_tail_logistics] 尾程运费={}元", freight);
            freight
        } else {
            if res.get("configured").and_then(|v| v.as_bool()) == Some(false) {
                logs.push(format!("[{}] 尾程运费未配置区域费率，按 0 计算", now_str()));
            } else {
                logs.push(format!(
                    "[{}] 尾程运费计算失败：{}",
                    now_str(),
                    res["error"].as_str().unwrap_or("未知")
                ));
            }
            0.0
        }
    }

    /// 利润判定（单商品即时链路）：给定市场天花板售价(人民币) 与 成本项，正算实际毛利率。
    ///
    /// - `basis_rmb <= 0`（缺市场基准 / 无汇率）→ 视为「纳入人工判断」，`qualifies = true`。
    /// - 否则实际毛利率 >= 任务要求 `min_profit_margin` 才 `qualifies`。
    /// 与入库定价共用 `profit::price_at_ceiling`，保证门槛与定价不会各算各的。
    pub fn evaluate_profit(
        basis_rmb: f64,
        source_price: f64,
        intl_tail: f64,
        domestic: f64,
        agent: f64,
        other: f64,
        ccr: f64,
        adr: f64,
        min_pm: f64,
    ) -> ProfitDecision {
        if basis_rmb <= 0.0 {
            return ProfitDecision {
                qualifies: true,
                margin: 1.0,
            };
        }
        let priced = profit::price_at_ceiling(
            basis_rmb,
            &profit::PricingInput {
                source_price,
                domestic_logistics: domestic,
                intl_logistics: intl_tail,
                agent_fee: agent,
                other_fee: other,
                category_commission_rate: ccr,
                ad_fee_rate: adr,
                target_margin: min_pm,
                withdrawal_fee_rate: config::withdrawal_fee_rate(),
            },
        );
        ProfitDecision {
            qualifies: priced.qualifies,
            margin: priced.margin,
        }
    }

    /// 门槛判定与入库定价共用的基准售价（卢布）：按任务「核价方式」解析。
    ///
    /// 首采阶段只有毛子 ERP 面板的聚合跟卖值（最低价 / 最高价 / 卖家数），
    /// 没有逐卖家报价分布，故 offers 传空；p25 等统计口径会自动回退平均天花板并留痕。
    pub fn resolve_basis_rub_for_item(
        it: &collectors::RawOzonItem,
        price_basis: &str,
        pricing_scope: &str,
    ) -> (f64, crate::application::offer_stats::OfferStats) {
        let scope = crate::application::offer_stats::ScopeFilter::parse(pricing_scope);
        // 首采阶段已有列表页抓到的 webSellerList 报价分布（按 SKU 挂在 item 上），
        // p25/p50/mean 直接用它；为空时 resolve_basis_for 自动回退平均天花板。
        crate::application::offer_stats::resolve_basis_for(
            price_basis,
            &it.follow_offers,
            it.price,
            it.follow_lowest,
            scope,
        )
    }

    /// 类目佣金率：按类目名查本地费率表（支持路径串分段精确匹配）。
    /// Ozon Seller API 对该账户已停用（403 code7），不再在采集主链路发注定失败的请求；
    /// `tariff::seller_commission_rate` 保留，凭证恢复后可重新接入。
    /// 返回 None 表示「未能确定」，调用方必须显式降级并留痕，不得静默当作 0。
    pub fn resolve_commission_rate(it: &collectors::RawOzonItem) -> Option<f64> {
        // 面板「类目」是中文路径（如「服装/手套」），比 PDP 的俄文末级名
        // 更容易命中费率表的中文 key，故优先尝试，再回退到 category_name。
        let mut names = Vec::with_capacity(2);
        if let Some(m) = &it.maozi {
            if !m.category.is_empty() {
                names.push(m.category.clone());
            }
        }
        if !it.category_name.is_empty() {
            names.push(it.category_name.clone());
        }
        for name in &names {
            if let Some(rate) = tariff::rate_for_category(name, "rfbs", it.price) {
                return Some(rate);
            }
        }
        log::warn!(
            "[佣金] sku={} 类目候选 {:?} 均未命中本地费率表",
            it.sku,
            names
        );
        None
    }
}
