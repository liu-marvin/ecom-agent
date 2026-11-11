//! 补全后重算定价：生效尺寸/重量、毛子 ERP 面板解析、纯利润计算与落库编排。

use crate::adapter_port::factory as adapter_factory;
use crate::application::f;
use crate::application::offer_stats::{self, PricingStat, ScopeFilter};
use crate::collectors;
use crate::config;
use crate::domain::Product;
use crate::electron_driver;
use crate::persistence::repositories::{ProductRepository, RusqliteProductRepository};
use crate::profit;
use crate::source_collector::SourceProduct;
use crate::tariff;

use serde_json::Value;

use super::SourcingService;

/// 生效尺寸/重量（货源优先，缺则取商品当前值）。
pub(crate) struct EffectiveAttributes {
    pub(crate) weight: f64,
    pub(crate) length: f64,
    pub(crate) width: f64,
    pub(crate) height: f64,
}

/// 毛子 ERP 面板解析结果（仅作补充来源）。
pub(crate) struct PanelFields {
    pub(crate) ad_rate: Option<f64>,
    pub(crate) commission_rate: Option<f64>,
    pub(crate) supp_weight: f64,
    pub(crate) supp_length: f64,
    pub(crate) supp_width: f64,
    pub(crate) supp_height: f64,
}

/// `compute_recompute_pricing` 的纯计算结果。
pub(crate) struct RecomputePricing {
    source_price: f64,
    my_price: f64,
    margin: f64,
    competitor_profit: f64,
    status: String,
}

impl SourcingService {
    /// 货源补全后重新计算商品定价/利润，并把毛子 ERP 面板中的广告率/类目佣金率/尺寸重量纳入计算。
    /// 同时更新 collected_products 表中的 source_price/fee/pricing 相关字段。
    pub async fn recompute_source_pricing(
        product: &Value,
        task: &Value,
        source: &SourceProduct,
    ) -> Result<(), String> {
        let pid = product["id"].as_i64().unwrap_or(0);
        if pid == 0 {
            return Err("无效的商品 ID".to_string());
        }

        // 1-3. 生效尺寸/重量（货源 > 商品）→ 面板补充 → 类目佣金率
        let mut eff = Self::resolve_effective_attributes(product, source);
        let panel = Self::resolve_panel_fields(product);
        if eff.weight <= 0.0 && panel.supp_weight > 0.0 {
            eff.weight = panel.supp_weight;
        }
        if eff.length <= 0.0 && panel.supp_length > 0.0 {
            eff.length = panel.supp_length;
        }
        if eff.width <= 0.0 && panel.supp_width > 0.0 {
            eff.width = panel.supp_width;
        }
        if eff.height <= 0.0 && panel.supp_height > 0.0 {
            eff.height = panel.supp_height;
        }
        // 3-4. 类目佣金率 / 广告费率（抽成纯函数，便于回归测试）。
        let (ccr, adr) = Self::resolve_recompute_rates(product, task, &panel);

        // 5. 国际/尾程运费（体积重量模型）
        let provider = task["logistics_provider"].as_str().unwrap_or("");
        let method = task["shipping_method"].as_str().unwrap_or("");
        let mut logs = Vec::new();
        let value_rub = product["collection_price"].as_f64().unwrap_or(0.0);
        let intl = Self::compute_intl_logistics(
            provider,
            method,
            eff.weight,
            eff.length,
            eff.width,
            eff.height,
            value_rub,
            &mut logs,
        );
        let tail =
            Self::compute_tail_logistics(eff.weight, eff.length, eff.width, eff.height, &mut logs);

        // 6-7. 利润计算 + 状态判定（纯计算）。
        // 汇率是进程内存缓存：app 启动时会预热，但 CLI 一次性进程（backfill 等）
        // 缓存为 0，会让 basis_rmb=0 —— 竞品利润恒 0、定价静默回退成本价。
        // 这里先 ensure_rate 触网补齐；app 内已预热时是零成本读缓存。
        let _ = adapter_factory::build_exchange().ensure_rate().await;
        let pricing =
            Self::compute_recompute_pricing(source, product, task, &eff, ccr, adr, intl, tail);

        // 8. 落库：NULL 表示缺失，避免把 0 写入真实取得的字段
        let patch = Product {
            source_price: pricing.source_price,
            source_freight_price: Some(source.freight_price),
            weight_kg: if eff.weight > 0.0 {
                Some(eff.weight)
            } else {
                None
            },
            length_cm: if eff.length > 0.0 {
                Some(eff.length)
            } else {
                None
            },
            width_cm: if eff.width > 0.0 {
                Some(eff.width)
            } else {
                None
            },
            height_cm: if eff.height > 0.0 {
                Some(eff.height)
            } else {
                None
            },
            intl_logistics: intl,
            tail_logistics: tail,
            category_commission_rate: ccr,
            ad_fee_rate: adr,
            my_price: pricing.my_price,
            profit_margin: pricing.margin,
            competitor_profit: pricing.competitor_profit,
            source_status: pricing.status,
            reference_image_urls: source.images.clone(),
            ..Default::default()
        };
        RusqliteProductRepository::apply_source(pid, &patch)
            .await
            .map_err(|e| e.to_string())
            .map(|_| ())
    }

    /// 生效尺寸/重量：货源取值优先，缺则回退商品当前值。
    pub(crate) fn resolve_effective_attributes(
        product: &Value,
        source: &SourceProduct,
    ) -> EffectiveAttributes {
        EffectiveAttributes {
            weight: if source.weight_kg > 0.0 {
                source.weight_kg
            } else {
                product["weight_kg"].as_f64().unwrap_or(0.0)
            },
            length: if source.length_cm > 0.0 {
                source.length_cm
            } else {
                product["length_cm"].as_f64().unwrap_or(0.0)
            },
            width: if source.width_cm > 0.0 {
                source.width_cm
            } else {
                product["width_cm"].as_f64().unwrap_or(0.0)
            },
            height: if source.height_cm > 0.0 {
                source.height_cm
            } else {
                product["height_cm"].as_f64().unwrap_or(0.0)
            },
        }
    }

    /// 从毛子 ERP 面板 JSON 解析广告率/佣金率/尺寸重量（仅作补充来源；缺失字段为 0）。
    pub(crate) fn resolve_panel_fields(product: &Value) -> PanelFields {
        let mut ad_rate: Option<f64> = None;
        let mut commission_rate: Option<f64> = None;
        let mut supp_weight = 0.0;
        let mut supp_length = 0.0;
        let mut supp_width = 0.0;
        let mut supp_height = 0.0;
        // Ozon 佣金按卢布售价分三档，面板给的 12%/14%/16% 必须按采集价选档。
        let price_rub = product["collection_price"].as_f64().unwrap_or(0.0);
        let panel_json_str = product["maozi_panel_json"].as_str().unwrap_or("{}").trim();
        if !panel_json_str.is_empty() && panel_json_str != "{}" {
            if let Ok(panel_json) = electron_driver::safe_parse_json(panel_json_str) {
                if let Some(data) = collectors::parse_maozi_fields(&panel_json, 0) {
                    if data.ad_spend_ratio > 0.0 {
                        ad_rate = Some(data.ad_spend_ratio);
                    }
                    commission_rate =
                        tariff::pick_band_rate(&data.rfbs_commission_rates, price_rub);
                    supp_weight = data.weight_g / 1000.0;
                    supp_length = data.length_mm / 10.0;
                    supp_width = data.width_mm / 10.0;
                    supp_height = data.height_mm / 10.0;
                }
            }
        }
        // 面板 JSON 解析不出费率时，回退到已落库的面板派生列。
        // 主采集常早于面板数据到达：此时 maozi_panel_json 为空，但后续增强
        // 已把 rfbs_commission_rates / ad_spend_ratio 写回，重算必须能用到。
        if commission_rate.is_none() {
            let rates: Vec<f64> = match &product["rfbs_commission_rates"] {
                Value::Array(arr) => arr.iter().filter_map(|v| v.as_f64()).collect(),
                Value::String(s) => serde_json::from_str::<Vec<f64>>(s).unwrap_or_default(),
                _ => Vec::new(),
            };
            commission_rate = tariff::pick_band_rate(&rates, price_rub).filter(|r| *r > 0.0);
        }
        if ad_rate.is_none() {
            let fallback = product["ad_spend_ratio"].as_f64().unwrap_or(0.0);
            if fallback > 0.0 {
                ad_rate = Some(fallback);
            }
        }
        PanelFields {
            ad_rate,
            commission_rate,
            supp_weight,
            supp_length,
            supp_width,
            supp_height,
        }
    }

    /// 重算时的费率选择（纯函数，便于单测）：
    /// 佣金 = 面板 > 本地费率表 > 已落库值 > 0；广告率 = 面板 > 任务配置 > 已落库值 > 0。
    /// `resolve_panel_fields` 已包含面板派生列回退，此处不再重复读列。
    pub(crate) fn resolve_recompute_rates(
        product: &Value,
        task: &Value,
        panel: &PanelFields,
    ) -> (f64, f64) {
        let stored_ccr = product["category_commission_rate"].as_f64().unwrap_or(0.0);
        let ccr = match panel.commission_rate.or_else(|| {
            let mut it = collectors::RawOzonItem::default();
            it.sku = product["sku"].as_i64().unwrap_or(0);
            it.category_name = product["category_name"].as_str().unwrap_or("").to_string();
            // 佣金按售价分三档，必须带上卢布口径的采集价，否则恒选最低档。
            it.price = product["collection_price"].as_f64().unwrap_or(0.0);
            Self::resolve_commission_rate(&it)
        }) {
            Some(r) => r,
            // 主采集已算出的非零佣金不得被重算覆盖回 0（历史数据全 0 的成因之一）。
            None if stored_ccr > 0.0 => stored_ccr,
            None => {
                log::warn!(
                    "[佣金重算] sku={} 面板/费率表/已存值均未命中，佣金按 0 计",
                    product["sku"]
                );
                0.0
            }
        };

        let stored_adr = product["ad_fee_rate"].as_f64().unwrap_or(0.0);
        let adr = panel
            .ad_rate
            .or_else(|| {
                let task_adr = f(task, "ad_fee_rate");
                (task_adr > 0.0).then_some(task_adr)
            })
            .or_else(|| (stored_adr > 0.0).then_some(stored_adr))
            .unwrap_or(0.0);
        (ccr, adr)
    }

    /// 纯计算：基于已解析的生效尺寸、费率与运费，算出采购价/我的售价/毛利/竞品利润与状态。
    /// 不含任何落库副作用，便于单测。
    /// 定价口径与入库一致：售价取采集价与跟卖最低价的平均天花板，门槛只作准入线；
    /// 缺市场基准时回退按门槛利润率反推成本定价。
    fn compute_recompute_pricing(
        source: &SourceProduct,
        product: &Value,
        task: &Value,
        eff: &EffectiveAttributes,
        ccr: f64,
        adr: f64,
        intl: f64,
        tail: f64,
    ) -> RecomputePricing {
        let domestic = if source.freight_price > 0.0 {
            source.freight_price
        } else {
            f(task, "domestic_logistics")
        };
        let agent = f(task, "agent_fee");
        let other = f(task, "other_fee");
        let min_pm = f(task, "min_profit_margin");
        let collection_price = product["collection_price"].as_f64().unwrap_or(0.0);
        let follow_lowest = product["follow_lowest_price"].as_f64().unwrap_or(0.0);
        let rate = adapter_factory::build_exchange().current_rate();
        // 核价天花板：用户 2026-11-08 确认改为「跟卖报价分布的 P25」，
        // 且默认只比较中国跨境直邮（✈）报价；`price_basis` 为旧值/空时也按 P25。
        // 没有采到报价分布时 resolve_basis_rub 自动回退 (采集价+跟卖最低价)/2。
        let basis_key = product["price_basis"].as_str().unwrap_or("");
        let stat = PricingStat::parse(basis_key);
        let scope = ScopeFilter::parse(product["pricing_scope"].as_str().unwrap_or(""));
        let offers = offer_stats::parse_offers(product.get("follow_offers_json"));
        // 必须复用实时核价的解析：旧口径 collection_price/follow_lowest 不能被当成 P25，
        // 否则用户选了「按采集价」，补全货源后定价会被悄悄改成 P25。
        let (ceiling_rub, offer_st) = offer_stats::resolve_basis_for(
            basis_key,
            &offers,
            collection_price,
            follow_lowest,
            scope,
        );
        let basis_rmb = if Self::rate_valid(rate) && ceiling_rub > 0.0 {
            ceiling_rub * rate
        } else {
            0.0
        };
        // 竞品利润的参照售价与「核价方式」无关：跟卖最低价优先，否则采集价（与入库同口径）。
        let competitor_ref_rmb = profit::competitor_reference_rmb(collection_price, follow_lowest, rate);

        let source_price = if source.price > 0.0 {
            source.price
        } else {
            product["source_price"].as_f64().unwrap_or(0.0)
        };
        let input = profit::PricingInput {
            source_price,
            domestic_logistics: domestic,
            intl_logistics: intl + tail,
            agent_fee: agent,
            other_fee: other,
            category_commission_rate: ccr,
            ad_fee_rate: adr,
            target_margin: min_pm,
            withdrawal_fee_rate: config::withdrawal_fee_rate(),
        };
        let priced = profit::price_at_ceiling(basis_rmb, &input);
        log::debug!(
            "[pricing] ceiling_rub={} basis_rmb={} source={} stat={} scope={} offers={} p25={} fallback={} domestic={} intl+tail={} agent={} other={} ccr={} adr={} wd={} my_price={} margin={}",
            ceiling_rub,
            basis_rmb,
            source_price,
            stat.as_str(),
            scope.as_str(),
            offer_st.sample,
            offer_st.p25,
            offer_st.fallback,
            domestic,
            intl + tail,
            agent,
            other,
            ccr,
            adr,
            config::withdrawal_fee_rate(),
            priced.my_price,
            priced.margin
        );
        let competitor_profit = profit::competitor_profit_at(competitor_ref_rmb, &input);

        let complete = source.price > 0.0
            && eff.weight > 0.0
            && eff.length > 0.0
            && eff.width > 0.0
            && eff.height > 0.0;
        let status = if complete { "complete" } else { "partial" }.to_string();

        RecomputePricing {
            source_price,
            my_price: priced.my_price,
            margin: priced.margin,
            competitor_profit,
            status,
        }
    }
}
