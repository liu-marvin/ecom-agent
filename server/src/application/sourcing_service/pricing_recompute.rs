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

use serde_json::{json, Value};

use super::SourcingService;

/// 缺失值写 Null 而非 0（对齐 product_raw.rs:214 的 null_if_zero 全局约定）。
fn opt_num(v: f64) -> Value {
    if v > 0.0 {
        json!(v)
    } else {
        Value::Null
    }
}

/// 生效属性归因：商品 Ozon 值优先、缺值回退货源、两者皆缺记 none。
fn provenance(ozon: f64, source: f64) -> &'static str {
    if ozon > 0.0 {
        "product"
    } else if source > 0.0 {
        "source"
    } else {
        "none"
    }
}

/// 生效尺寸/重量（商品 Ozon 值优先，缺值回退货源值；终裁②，与判定链同口径）。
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
    decision: String,
    warnings: Vec<String>,
    breakeven_price: f64,
    pub(super) competitor_profit: f64,
    pub(super) costs: profit::PricingInput,
    hypothetical_price_cny: f64,
    hypothetical_profit_cny: f64,
    hypothetical_margin: f64,
    status: String,
}

impl SourcingService {
    /// 三条定价链共用的生效属性：商品 Ozon 值优先，缺值回退货源值（主理人终裁②）。
    ///
    /// 判定链 `evaluate.rs` 历来是 `it.weight_kg > 0 ? it.weight_kg : sp.weight_kg`；
    /// 旧的 `resolve_effective_attributes` 反其道用「货源优先」，同一商品算出两套重量/尺寸、
    /// 两套运费，重算把 33.84% 覆盖成 -5.43%。判定链 / 入库链 / 重算链统一调本函数，
    /// 从根上消除分叉；重算后另有门槛复核护栏（终裁③）。
    pub(crate) fn effective_dims(ozon: [f64; 4], source: [f64; 4]) -> [f64; 4] {
        let pick = |ozon_v: f64, src_v: f64| if ozon_v > 0.0 { ozon_v } else { src_v };
        [
            pick(ozon[0], source[0]),
            pick(ozon[1], source[1]),
            pick(ozon[2], source[2]),
            pick(ozon[3], source[3]),
        ]
    }

    /// 生效属性 + provenance 子对象（判定侧快照用；「无法归因行数=0」判据消费）。
    fn effective_snapshot(ozon: [f64; 4], src: [f64; 4]) -> Value {
        let eff = Self::effective_dims(ozon, src);
        json!({
            "weight_kg": eff[0], "length_cm": eff[1],
            "width_cm": eff[2], "height_cm": eff[3],
            "provenance": {
                "weight": provenance(ozon[0], src[0]), "length": provenance(ozon[1], src[1]),
                "width": provenance(ozon[2], src[2]), "height": provenance(ozon[3], src[3]),
            },
        })
    }

    /// 终裁②配套① + 裁决 A/B/H：`[decision_snapshot]` 判定侧快照对象（日志侧，非 DB 列）。
    ///
    /// 落点必须在 `process.rs::backfill_source_from_product` **之前**：`source` 是回填前
    /// `sp.*` 原值（`.source.raw.*`），回填会把 Ozon 值固化进 sp，原值此后不可恢复。
    /// 缺值写 `Value::Null` 而非 0（对齐 product_raw.rs:214 null_if_zero）：实读 selected=1
    /// 34 行里 dims 各 18 行 NULL、weight 1 行 NULL、fp 2 行 =0（回退 8.0）。
    ///
    /// 【6 内键·本批代码注释契约，非 DDL 定义】三个 domestic 键分别记录、不得合并
    /// （实读三者不等）：`.domestic_used` 判定链恒 8.0；`.cost.insert_domestic_used`
    /// 入库链 fp>0?fp:8.0；`.domestic_log_printed` 仅 println 展示值、不参与判定。
    /// `.rate` / `.fx` / `.ccr` 沿用现有取值、不新增定义。判存在性须用带点路径完整字面
    /// grep，禁止裸子串（'ccr'/'fx' 在日志里是普通字段，裸子串会串台）。
    ///
    /// `decision_profit_margin` 取覆盖前 collected_products.profit_margin（入库/上一轮重算
    /// 现值），**非**判定链 ProfitDecision.margin：真判定值只在 find.rs 上下文可得，
    /// 本批按裁决落点不伪造；`[recompute_guard]` 同名 kv 与之同值、用 pid 关联。
    pub(crate) fn build_decision_snapshot(
        pid: i64,
        product: &Value,
        source: &SourceProduct,
        task: &Value,
    ) -> Value {
        let dim = |k: &str| product[k].as_f64().unwrap_or(0.0);
        let ozon = [
            dim("weight_kg"),
            dim("length_cm"),
            dim("width_cm"),
            dim("height_cm"),
        ];
        let src = [
            source.weight_kg,
            source.length_cm,
            source.width_cm,
            source.height_cm,
        ];
        // 三个 domestic 键按裁决分别独立计算、绝不共用变量（实读三者不全等）。
        let dom_decision = f(task, "domestic_logistics");
        let dom_printed = if source.freight_price > 0.0 {
            source.freight_price
        } else {
            dom_decision
        };
        let dom_insert = if source.freight_price > 0.0 {
            source.freight_price
        } else {
            dom_decision
        };
        json!({
            "pid": pid,
            "sku": product["sku"],
            "source": { "raw": {
                "price": opt_num(source.price), "freight_price": opt_num(source.freight_price),
                "weight_kg": opt_num(source.weight_kg), "length_cm": opt_num(source.length_cm),
                "width_cm": opt_num(source.width_cm), "height_cm": opt_num(source.height_cm),
                "platform": source.platform, "moq": source.moq,
            }},
            "product": {
                "weight_kg": opt_num(ozon[0]), "length_cm": opt_num(ozon[1]),
                "width_cm": opt_num(ozon[2]), "height_cm": opt_num(ozon[3]),
                "price_rub": opt_num(product["collection_price"].as_f64().unwrap_or(0.0)),
            },
            "effective": Self::effective_snapshot(ozon, src),
            "decision_profit_margin": product["profit_margin"],
            "min_profit_margin": f(task, "min_profit_margin"),
            "domestic_used": dom_decision,
            "domestic_log_printed": dom_printed,
            "cost": { "insert_domestic_used": dom_insert },
        })
    }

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

        offer_stats::product_quote(product).ok_or("主价或跟卖价缺失，请重新补采")?;
        let mut current = product.clone();
        let offers = offer_stats::parse_offers(product.get("follow_offers_json"));
        let lowest = offer_stats::lowest_quote(&offers, product["follow_lowest_price"].as_f64().unwrap_or_default())
            .ok_or("缺少最低跟卖价，无法重算")?;
        current["price_basis"] = json!("follow_lowest");
        current["follow_lowest_price"] = json!(lowest);
        let product = &current;
        let mut bound = source.clone();
        super::unit_quote::for_product(product, &mut bound)?;
        let source = &bound;
        // 1-3. 生效尺寸/重量（商品 Ozon 值优先，缺值回退货源值）→ 面板补充 → 类目佣金率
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

        // 5. 国际运费（体积重量模型）—— OGL 官方费率已含尾程，不再单独计算 tail_logistics
        let task_provider = task["logistics_provider"].as_str().unwrap_or("").trim();
        let task_method = task["shipping_method"].as_str().unwrap_or("").trim();
        let default_provider = crate::config::default_logistics_provider();
        let default_method = crate::config::default_shipping_method();
        let provider = if task_provider.is_empty() {
            default_provider.trim()
        } else {
            task_provider
        };
        let method = if task_method.is_empty() {
            default_method.trim()
        } else {
            task_method
        };
        let mut logs = Vec::new();
        let value_rub = lowest;
        // 单件发货不能只按裸机净重：已核对的供货包装更重时按较重值计费，不改商品净重。
        let billable_weight = eff.weight.max(source.weight_kg);
        let intl = Self::compute_intl_logistics(
            provider, method, billable_weight, eff.length, eff.width, eff.height, value_rub, &mut logs,
        );
        if intl<=0.0 || ccr<=0.0 || billable_weight<=0.0 {
            return Err("跟卖核价缺少可用的国际运费、佣金或重量".to_string());
        }
        let tail = 0.0; // OGL 已含尾程

        // 6-7. 利润计算 + 状态判定（纯计算）。
        // 汇率是进程内存缓存：app 启动时会预热，但 CLI 一次性进程（backfill 等）
        // 缓存为 0，会让 basis_rmb=0 —— 竞品利润恒 0、定价静默回退成本价。
        // 这里先 ensure_rate 触网补齐；app 内已预热时是零成本读缓存。
        let _ = adapter_factory::build_exchange().ensure_rate().await;
        // 汇率解析一次后传入纯计算，与判定链 / 入库链同口径。
        let rate = adapter_factory::build_exchange().current_rate();
        if !Self::rate_valid(rate) {return Err("跟卖核价缺少汇率".to_string());}
        let pricing = Self::compute_recompute_pricing(
            source, product, task, &eff, ccr, adr, intl, tail, rate,
        );

        // 重算低于门槛仍写回真实利润，保留原记录并告警。
        let min_pm = f(task, "min_profit_margin");
        let decision_profit_margin = product["profit_margin"].as_f64().unwrap_or(0.0);
        let mut guard =
            Self::guard_recomputed_margin(decision_profit_margin, pricing.margin, min_pm);
        // 必须显示真实亏损，不能沿用之前的高利润值。
        guard.margin = pricing.margin;
        let n = |k: &str| product[k].as_f64().unwrap_or(0.0);
        let dom_decision = f(task, "domestic_logistics");
        let dom_recompute = if source.freight_price > 0.0 {
            source.freight_price
        } else {
            dom_decision
        };
        let head = format!(
            "pid={} sku={} decision_profit_margin={:.4} recomputed_margin={:.4} min_pm={:.4} qualifies_after={} intl_before={:.2} intl_after={:.2} dom_decision={:.2} dom_recompute={:.2} weight_before={:.2} weight_after={:.2}",
            pid, product["sku"], decision_profit_margin, pricing.margin, min_pm,
            i32::from(guard.apply), n("intl_logistics"),
            intl, dom_decision, dom_recompute, n("weight_kg"), eff.weight,
        );
        if guard.apply {
            log::info!("[recompute_guard] {} action=apply_recomputed", head);
        } else {
            log::warn!(
                "[recompute_guard] {} action=apply_actual flag=margin_below_threshold 按实际利润写回",
                head
            );
        }

        // 9. 落库：NULL 表示缺失，避免把 0 写入真实取得的字段。
        // 盈亏必须按实际最低跟卖价展示，不保留旧利润率。
        // OGL 已含尾程，tail_logistics 写 0
        let mut warnings = pricing.warnings.clone();
        if !guard.apply {
            warnings.push("最低跟卖价利润率低于门槛，已按真实值写回".to_string());
        }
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
            tail_logistics: 0.0, // OGL 已含尾程
            category_commission_rate: ccr,
            ad_fee_rate: adr,
            my_price: pricing.my_price,
            profit_margin: guard.margin,
            pricing_decision: pricing.decision,
            pricing_warnings: json!(warnings).to_string(),
            breakeven_price: pricing.breakeven_price,
            competitor_profit: pricing.competitor_profit,
            hypothetical_price_cny: (pricing.hypothetical_price_cny > 0.0)
                .then_some(pricing.hypothetical_price_cny),
            hypothetical_profit_cny: (pricing.hypothetical_price_cny > 0.0)
                .then_some(pricing.hypothetical_profit_cny),
            hypothetical_margin: (pricing.hypothetical_price_cny > 0.0)
                .then_some(pricing.hypothetical_margin),
            source_status: pricing.status,
            reference_image_urls: source.images.clone(),
            ..Default::default()
        };
        RusqliteProductRepository::apply_source(pid, &patch)
            .await
            .map_err(|e| e.to_string())
            .map(|_| ())
    }

    /// 生效尺寸/重量：商品 Ozon 值优先，缺值回退货源值（终裁②，与判定链同口径）。
    ///
    /// `product` 是 collected_products 行，其 weight/dims 在首采时写的就是判定链生效值
    /// （= 商品 Ozon 值），因此重算读到的仍是商品侧原值；货源原值另写入
    /// `decision_input` 快照留痕，避免被 `apply_source` 覆盖后无从归因。
    pub(crate) fn resolve_effective_attributes(
        product: &Value,
        source: &SourceProduct,
    ) -> EffectiveAttributes {
        let ozon = |k: &str| product[k].as_f64().unwrap_or(0.0);
        let [weight, length, width, height] = Self::effective_dims(
            [
                ozon("weight_kg"),
                ozon("length_cm"),
                ozon("width_cm"),
                ozon("height_cm"),
            ],
            [
                source.weight_kg,
                source.length_cm,
                source.width_cm,
                source.height_cm,
            ],
        );
        EffectiveAttributes {
            weight,
            length,
            width,
            height,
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
        let price_rub = offer_stats::product_quote(product).or_else(||product["collection_price"].as_f64()).unwrap_or_default();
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
            it.price = offer_stats::product_quote(product).unwrap_or_default();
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
    pub(super) fn compute_recompute_pricing(
        source: &SourceProduct,
        product: &Value,
        task: &Value,
        eff: &EffectiveAttributes,
        ccr: f64,
        adr: f64,
        intl: f64,
        _tail: f64, // OGL 官方费率已含尾程，保留参数兼容性但不使用
        // 汇率由调用方解析一次后传入，与判定链 / 入库链同口径，纯计算内部不读全局缓存。
        rate: f64,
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
        // 核价天花板：用户 2026-11-08 确认改为「跟卖报价分布的 P25」，
        // 且默认只比较中国跨境直邮（✈）报价；`price_basis` 为旧值/空时也按 P25。
        // 没有采到报价分布时 resolve_basis_rub 自动回退 (采集价+跟卖最低价)/2。
        let basis_key = product["price_basis"].as_str().unwrap_or("");
        let stat = PricingStat::parse(basis_key);
        let scope = ScopeFilter::parse(product["pricing_scope"].as_str().unwrap_or(""));
        let offers = offer_stats::parse_offers(product.get("follow_offers_json"));
        // 必须复用实时核价的解析：旧口径 collection_price/follow_lowest 不能被当成 P25，
        // 否则用户选了「按采集价」，补全货源后定价会被悄悄改成 P25。
        let (ceiling_rub, offer_st) = if basis_key == "deal_price" {
            let snap = crate::adapters::ozon_russia::OzonMaoziTranslator::from_product_row(product);
            let deal = selection_core::resolve_deal_price(&snap, &[]);
            let mut st = offer_stats::stats(&offers, scope);
            st.reason = deal.note;
            let rub = deal.effective_price.map(|m| m.to_f64()).unwrap_or(0.0);
            (rub, st)
        } else {
            offer_stats::resolve_basis_for(
                basis_key,
                &offers,
                collection_price,
                follow_lowest,
                scope,
            )
        };
        let basis_rmb = if Self::rate_valid(rate) && ceiling_rub > 0.0 {
            ceiling_rub * rate
        } else {
            0.0
        };
        // 计算 OGL 电子服务费（基于基准售价卢布）
        let ogl_electronic_fee_rub = if Self::rate_valid(rate) && ceiling_rub > 0.0 {
            profit::calc_ogl_electronic_service_fee_rub(ceiling_rub) * rate
        } else {
            0.0
        };
        // 竞品利润的参照售价与「核价方式」无关：跟卖最低价优先，否则采集价（与入库同口径）。
        let competitor_ref_rmb =
            if basis_key == "follow_lowest" { basis_rmb } else { profit::competitor_reference_rmb(collection_price, follow_lowest, rate) };

        let source_price = if source.price > 0.0 {
            source.price
        } else {
            product["source_price"].as_f64().unwrap_or(0.0)
        };
        let input = profit::PricingInput {
            source_price,
            domestic_logistics: domestic,
            intl_logistics: intl, // OGL 官方费率已含尾程，不再叠加 tail_logistics
            agent_fee: agent,
            other_fee: other,
            return_reserve_rate: f(task, "return_reserve_rate"),
            fx_buffer_rate: f(task, "fx_buffer_rate"),
            packaging_fee: f(task, "packaging_fee"),
            ogl_electronic_service_fee_rub: ogl_electronic_fee_rub,
            category_commission_rate: ccr,
            ad_fee_rate: adr,
            target_margin: min_pm,
            withdrawal_fee_rate: config::withdrawal_fee_rate(),
            payment_processing_fee_rate: config::payment_processing_fee_rate(),
            vat_rate: crate::application::task_vat_rate(task),
        };
        let decision = profit::decide_pricing(basis_rmb, &input);
        // 日志级别/精确串/kv 结构按裁决 G 冻结：`offers=0 p25=0 fallback=true` 是实证精确串，
        // 层 B 28 条 DEBUG 不因语义澄清改串。fallback 仅标记空报价分布（语义见报告「已知问题」）。
        log::debug!(
            "[pricing] ceiling_rub={} basis_rmb={} source={} stat={} scope={} offers={} p25={} fallback={} domestic={} intl={} agent={} other={} ccr={} adr={} wd={} my_price={} margin={} decision={} breakeven={}",
            ceiling_rub,
            basis_rmb,
            source_price,
            stat.as_str(),
            scope.as_str(),
            offer_st.sample,
            offer_st.p25,
            offer_st.fallback,
            domestic,
            intl,
            agent,
            other,
            ccr,
            adr,
            config::withdrawal_fee_rate(),
            decision.my_price,
            decision.actual_margin,
            decision.decision.as_str(),
            decision.breakeven_price
        );
        let competitor_profit = profit::competitor_profit_at(competitor_ref_rmb, &input);

        // 双口径对照：@挂牌基准（collection_price）下的假设售价、利润与利润率，与核价链路同口径。
        let hyp_price_cny = if Self::rate_valid(rate) && collection_price > 0.0 {
            collection_price * rate
        } else {
            0.0
        };
        let hyp_ogl_fee = if Self::rate_valid(rate) && collection_price > 0.0 {
            profit::calc_ogl_electronic_service_fee_rub(collection_price) * rate
        } else {
            0.0
        };
        let hyp_input = profit::PricingInput {
            ogl_electronic_service_fee_rub: hyp_ogl_fee,
            ..input.clone()
        };
        let hyp_profit_cny = if hyp_price_cny > 0.0 {
            profit::profit_at_price(hyp_price_cny, &hyp_input)
                .get("profit")
                .and_then(|v| v.as_f64())
                .unwrap_or(0.0)
        } else {
            0.0
        };
        let hyp_margin = if hyp_price_cny > 0.0 {
            profit::actual_margin_at(hyp_price_cny, &hyp_input)
        } else {
            0.0
        };

        let complete = source.price > 0.0
            && eff.weight > 0.0
            && eff.length > 0.0
            && eff.width > 0.0
            && eff.height > 0.0;
        let status = if complete { "complete" } else { "partial" }.to_string();

        RecomputePricing {
            source_price,
            my_price: decision.my_price,
            margin: decision.actual_margin,
            decision: decision.decision.as_str().to_string(),
            warnings: decision.warnings,
            breakeven_price: if decision.breakeven_price.is_finite() {
                decision.breakeven_price
            } else {
                0.0
            },
            competitor_profit,
            costs: input,
            hypothetical_price_cny: hyp_price_cny,
            hypothetical_profit_cny: hyp_profit_cny,
            hypothetical_margin: hyp_margin,
            status,
        }
    }
}

#[cfg(test)]
#[path = "tests_pricing_consistency.rs"]
mod tests_pricing_consistency;
