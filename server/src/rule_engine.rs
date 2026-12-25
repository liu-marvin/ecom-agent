//! 自定义选品规则校验与匹配引擎。
//!
//! 本模块集中处理前端「选品条件」规则：
//! 1. `validate_custom_rules`：在创建/保存任务时校验规则 JSON 的合法性。
//! 2. `CustomRules`：将 JSON 解析为结构化规则，每个任务只解析一次。
//! 3. `rule_matches`：对每个 Ozon 商品应用规则，返回 None 表示通过，Some(原因) 表示被过滤。
//!
//! 设计原则：
//! - 缺失数据跳过，不误杀商品。
//! - 旧任务规则兼容：空字符串、null、缺失均视为未设置。
//! - 单位统一：重量 g→kg，百分比小数→百分点。

use serde_json::Value;

use crate::collectors;

/// 数值范围规则，同时支持整数与浮点。
/// `min`/`max` 为 None 表示该侧未设置。
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct RangeRule<T> {
    pub min: Option<T>,
    pub max: Option<T>,
}

impl<T: PartialOrd + Copy> RangeRule<T> {
    /// 判断值是否落在 [min, max] 区间内（None 表示不限制）。
    pub fn contains(&self, v: T) -> bool {
        if let Some(min) = self.min {
            if v < min {
                return false;
            }
        }
        if let Some(max) = self.max {
            if v > max {
                return false;
            }
        }
        true
    }

    /// 规则是否有任何一侧被设置。
    pub fn is_set(&self) -> bool {
        self.min.is_some() || self.max.is_some()
    }
}

/// 解析后的自定义规则集合，每个任务只生成一次以提高匹配性能。
#[derive(Debug, Clone, Default)]
pub struct CustomRules {
    /// 品牌选项：any / brand / no_brand
    pub brand_option: String,
    /// 月销量范围（件）
    pub monthly_sales: RangeRule<i64>,
    /// 月销售额范围（卢布）
    pub monthly_amount: RangeRule<f64>,
    /// 价格范围（人民币；采集价为卢布，匹配时按汇率换算后比较）
    pub price: RangeRule<f64>,
    /// 重量范围（前端 g，解析后统一为 kg）
    pub weight: RangeRule<f64>,
    /// 上架时间范围（天）
    pub shelf_days: RangeRule<i64>,
    /// 月周转动态范围（百分点，如 25.69）
    pub weekly_turnover: RangeRule<f64>,
    /// 广告费占比范围（百分点）
    pub ad_spend_ratio: RangeRule<f64>,
    /// 参与促销天数范围（天）
    pub promotion_days: RangeRule<i64>,
    /// 参与促销的折扣范围（百分点）
    pub promotion_discount: RangeRule<f64>,
    /// 促销活动的转化率范围（百分点）
    pub promotion_conversion: RangeRule<f64>,
    /// 付费推广天数范围（天）
    pub paid_promo_days: RangeRule<i64>,
    /// 商品卡浏览量范围（次）
    pub card_views: RangeRule<i64>,
    /// 商品卡加购率范围（百分点）
    pub card_cart_rate: RangeRule<f64>,
    /// 搜索目录浏览量范围（次）
    pub search_views: RangeRule<i64>,
    /// 搜索目录加购率范围（百分点）
    pub search_cart_rate: RangeRule<f64>,
    /// 展示转化率范围（百分点）
    pub display_conversion: RangeRule<f64>,
    /// 发货模式：any / fbo / fbs / fbm
    pub shipping_mode: String,
    /// 允许的发货区域白名单（cross_border_cn / cross_border_other / local_ru / unknown）。
    /// 空表示不按区域过滤。
    pub allowed_delivery_scopes: Vec<String>,
    /// 是否要求「中国跨境可跟卖」：开启后，纯俄本土/其他境外发货且无跨境跟卖卖家的商品被拦截。
    pub require_cross_border_followable: bool,
    /// 退货取消率范围（百分点）
    pub return_cancel_rate: RangeRule<f64>,
    /// 跟卖人数范围（人）
    pub follower_count: RangeRule<i64>,
    /// 跟卖最低价范围（人民币；采集价为卢布，匹配时按汇率换算后比较）
    pub follow_lowest_price: RangeRule<f64>,
}

impl CustomRules {
    /// 从 JSON 宽松解析：空字符串、null、缺失均视为未设置。
    /// 非法枚举值会回退到默认值（any），但不会阻塞解析。
    pub fn from_value(rules: &Value) -> Self {
        let mut r = CustomRules::default();

        r.brand_option = get_string(rules, "brand_option", "any");
        if !["any", "brand", "no_brand"].contains(&r.brand_option.as_str()) {
            r.brand_option = "any".to_string();
        }

        r.monthly_sales = parse_range_i64(rules, "monthly_sales");
        r.monthly_amount = parse_range_f64(rules, "monthly_amount");
        r.price = parse_range_f64(rules, "price");
        // 前端按 g 输入，解析时直接换算为 kg
        r.weight = parse_weight_range(rules);
        r.shelf_days = parse_range_i64(rules, "shelf_days");
        r.weekly_turnover = parse_range_f64(rules, "weekly_turnover");
        r.ad_spend_ratio = parse_range_f64(rules, "ad_spend_ratio");
        r.promotion_days = parse_range_i64(rules, "promotion_days");
        r.promotion_discount = parse_range_f64(rules, "promotion_discount");
        r.promotion_conversion = parse_range_f64(rules, "promotion_conversion");
        r.paid_promo_days = parse_range_i64(rules, "paid_promo_days");
        r.card_views = parse_range_i64(rules, "card_views");
        r.card_cart_rate = parse_range_f64(rules, "card_cart_rate");
        r.search_views = parse_range_i64(rules, "search_views");
        r.search_cart_rate = parse_range_f64(rules, "search_cart_rate");
        r.display_conversion = parse_range_f64(rules, "display_conversion");

        r.shipping_mode = get_string(rules, "shipping_mode", "any");
        if !["any", "fbo", "fbs", "fbm"].contains(&r.shipping_mode.as_str()) {
            r.shipping_mode = "any".to_string();
        }

        // 发货区域白名单：过滤未知值，空表示不过滤。
        r.allowed_delivery_scopes = rules
            .get("allowed_delivery_scopes")
            .and_then(|v| v.as_array())
            .map(|a| {
                a.iter()
                    .filter_map(|v| v.as_str())
                    .filter(|s| {
                        [
                            "cross_border_cn",
                            "cross_border_other",
                            "local_ru",
                            "unknown",
                        ]
                        .contains(s)
                    })
                    .map(|s| s.to_string())
                    .collect()
            })
            .unwrap_or_default();
        r.require_cross_border_followable = rules
            .get("require_cross_border_followable")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);

        r.return_cancel_rate = parse_range_f64(rules, "return_cancel_rate");
        r.follower_count = parse_range_i64(rules, "follower_count");
        r.follow_lowest_price = parse_range_f64(rules, "follow_lowest_price");

        r
    }
}

// ---------------- 规则 JSON 校验 ----------------

/// 校验前端传入的 custom_rules JSON。
/// 返回所有错误描述；无错误时返回空 Vec。
pub fn validate_custom_rules(rules: &Value) -> Vec<String> {
    let mut errs = Vec::new();

    // 枚举字段校验
    check_enum(
        rules,
        "brand_option",
        &["any", "brand", "no_brand"],
        &mut errs,
    );
    check_enum(
        rules,
        "shipping_mode",
        &["any", "fbo", "fbs", "fbm"],
        &mut errs,
    );

    // 销量/计数类整数范围
    check_range_i64(rules, "monthly_sales", 0, 1_000_000_000, &mut errs);
    check_range_i64(rules, "shelf_days", 0, 36_500, &mut errs);
    check_range_i64(rules, "promotion_days", 0, 366, &mut errs);
    check_range_i64(rules, "paid_promo_days", 0, 366, &mut errs);
    check_range_i64(rules, "card_views", 0, 1_000_000_000, &mut errs);
    check_range_i64(rules, "search_views", 0, 1_000_000_000, &mut errs);
    check_range_i64(rules, "follower_count", 0, 1_000_000, &mut errs);

    // 金额/重量类浮点范围
    check_range_f64(rules, "monthly_amount", 0.0, 1e12, &mut errs);
    check_range_f64(rules, "price", 0.0, 1e9, &mut errs);
    check_range_f64(rules, "weight", 0.0, 1e6, &mut errs);
    check_range_f64(rules, "follow_lowest_price", 0.0, 1e9, &mut errs);

    // 百分比类浮点范围（前端输入百分点，后端校验也按百分点）
    check_range_f64(rules, "weekly_turnover", -100.0, 10_000.0, &mut errs);
    check_range_f64(rules, "ad_spend_ratio", 0.0, 100.0, &mut errs);
    check_range_f64(rules, "promotion_discount", 0.0, 100.0, &mut errs);
    check_range_f64(rules, "promotion_conversion", 0.0, 100.0, &mut errs);
    check_range_f64(rules, "card_cart_rate", 0.0, 100.0, &mut errs);
    check_range_f64(rules, "search_cart_rate", 0.0, 100.0, &mut errs);
    check_range_f64(rules, "display_conversion", 0.0, 100.0, &mut errs);
    check_range_f64(rules, "return_cancel_rate", 0.0, 100.0, &mut errs);

    errs
}

// ---------------- 商品规则匹配 ----------------

/// 判断单个 Ozon 商品是否符合所有已设置的自定义规则。
/// 返回 None 表示通过；Some(String) 为失败原因，用于日志。
/// 汇率取 `exchange` 模块当前缓存（任务启动时已 `ensure_rate`）。
pub fn rule_matches(item: &collectors::RawOzonItem, rules: &CustomRules) -> Option<String> {
    rule_matches_with_rate(item, rules, crate::exchange::current_rate())
}

/// 与 [`rule_matches`] 相同，但显式传入汇率（1₽ = rate ¥），便于测试与口径可控的调用。
pub fn rule_matches_with_rate(
    item: &collectors::RawOzonItem,
    rules: &CustomRules,
    rate: f64,
) -> Option<String> {
    // 先跑不依赖 ERP 面板的基础规则；再取面板数据跑面板规则。
    if let Some(reason) = check_basic_rules(item, rules, rate) {
        return Some(reason);
    }
    let Some(maozi) = item.maozi.as_ref() else {
        // 面板缺失且无基础规则命中：视为通过（不误杀）
        return None;
    };
    check_panel_rules(item, maozi, rules)
}

/// 基础规则：品牌、价格、跟卖最低价、重量、发货模式。
/// 不依赖毛子 ERP 插件面板，可直接判定。返回首个失败原因。
fn check_basic_rules(
    item: &collectors::RawOzonItem,
    rules: &CustomRules,
    rate: f64,
) -> Option<String> {
    // 发货区域白名单（中国跨境准入）：采集阶段即拦截不可跟卖商品，节省下游图搜配额。
    if !rules.allowed_delivery_scopes.is_empty() {
        let scope = if item.delivery_scope.is_empty() {
            "unknown"
        } else {
            item.delivery_scope.as_str()
        };
        if !rules.allowed_delivery_scopes.iter().any(|s| s == scope) {
            return Some(format!("发货区域 {} 不在允许白名单内", scope));
        }
    }
    // 中国跨境可跟卖门禁：纯本土/其他境外发货且无跨境跟卖卖家 → 拦截。
    if rules.require_cross_border_followable {
        let is_cn = item.delivery_scope == "cross_border_cn";
        if !is_cn && !item.has_cn_cross_border_seller {
            return Some(format!(
                "中国跨境可跟卖检查：发货区域 {} 且无跨境跟卖卖家，中国卖家无法跟卖",
                if item.delivery_scope.is_empty() {
                    "unknown"
                } else {
                    &item.delivery_scope
                }
            ));
        }
    }

    // 品牌选项
    match rules.brand_option.as_str() {
        "brand" => {
            if item.brand.trim().is_empty() {
                return Some("品牌选项：要求有品牌".to_string());
            }
        }
        "no_brand" => {
            if !item.brand.trim().is_empty() {
                return Some("品牌选项：要求无品牌".to_string());
            }
        }
        _ => {}
    }

    // 价格 / 跟卖最低价（人民币口径，需 ₽→¥ 换算）
    if let Some(reason) = check_price_rules(item, rules, rate) {
        return Some(reason);
    }

    // 重量范围：前端按 g 输入，已换算为 kg
    if rules.weight.is_set() && !rules.weight.contains(item.weight_kg) {
        return Some(format!(
            "重量不在规则范围内：实际 {:.2} kg，规则 {:?}",
            item.weight_kg, rules.weight
        ));
    }

    // 发货模式：包含式匹配、大小写不敏感
    if rules.shipping_mode != "any" && !item.shipping_mode.is_empty() {
        let actual_lower = item.shipping_mode.to_lowercase();
        let target_lower = rules.shipping_mode.to_lowercase();
        if !actual_lower.contains(&target_lower) {
            return Some(format!(
                "发货模式不匹配：实际 {} 不包含目标 {}",
                item.shipping_mode, rules.shipping_mode
            ));
        }
    }

    None
}

/// 价格类规则：采集价为卢布，规则为人民币，统一换算后比较。
fn check_price_rules(
    item: &collectors::RawOzonItem,
    rules: &CustomRules,
    rate: f64,
) -> Option<String> {
    if let Some(reason) = check_rub_price_rule("价格", item.price, &rules.price, rate) {
        return Some(reason);
    }
    if rules.follow_lowest_price.is_set() {
        // 优先使用 item.follow_lowest，为 0 时回退到面板值
        if let Some(v) = effective_follow_lowest(item) {
            return check_rub_price_rule("跟卖最低价", v, &rules.follow_lowest_price, rate);
        }
    }
    None
}

/// 面板规则：依赖毛子 ERP 插件面板数据（月销、销售额、周转、促销、加购率、转化率、跟卖人数等）。
/// 调用方须保证 `maozi` 已存在。返回首个失败原因。
fn check_panel_rules(
    item: &collectors::RawOzonItem,
    maozi: &collectors::MaoziPanelData,
    rules: &CustomRules,
) -> Option<String> {
    // 月销量范围
    if rules.monthly_sales.is_set() && !rules.monthly_sales.contains(maozi.monthly_sales) {
        return Some(format_i64_reason(
            "月销量",
            maozi.monthly_sales,
            &rules.monthly_sales,
        ));
    }

    // 月销售额范围
    if rules.monthly_amount.is_set() && !rules.monthly_amount.contains(maozi.monthly_sales_rub) {
        return Some(format_price_reason(
            "月销售额",
            maozi.monthly_sales_rub,
            &rules.monthly_amount,
        ));
    }

    // 上架时间范围
    if rules.shelf_days.is_set() {
        if let Some(days) = maozi.shelf_days() {
            if !rules.shelf_days.contains(days) {
                return Some(format_i64_reason("上架时间", days, &rules.shelf_days));
            }
        }
    }

    // 月周转动态（小数 → 百分点）
    if rules.weekly_turnover.is_set() {
        let v = pct_to_points(maozi.monthly_turnover_pct);
        if !rules.weekly_turnover.contains(v) {
            return Some(format_pct_reason("月周转动态", v, &rules.weekly_turnover));
        }
    }

    // 广告费占比（小数 → 百分点）
    if rules.ad_spend_ratio.is_set() {
        let v = pct_to_points(maozi.ad_spend_ratio);
        if !rules.ad_spend_ratio.contains(v) {
            return Some(format_pct_reason("广告费占比", v, &rules.ad_spend_ratio));
        }
    }

    // 参与促销天数
    if rules.promotion_days.is_set() && !rules.promotion_days.contains(maozi.promotion_days) {
        return Some(format_i64_reason(
            "参与促销天数",
            maozi.promotion_days,
            &rules.promotion_days,
        ));
    }

    // 参与促销的折扣（小数 → 百分点）
    if rules.promotion_discount.is_set() {
        let v = pct_to_points(maozi.promotion_discount_pct);
        if !rules.promotion_discount.contains(v) {
            return Some(format_pct_reason(
                "参与促销的折扣",
                v,
                &rules.promotion_discount,
            ));
        }
    }

    // 促销活动的转化率（小数 → 百分点）
    if rules.promotion_conversion.is_set() {
        let v = pct_to_points(maozi.promotion_conversion_pct);
        if !rules.promotion_conversion.contains(v) {
            return Some(format_pct_reason(
                "促销活动的转化率",
                v,
                &rules.promotion_conversion,
            ));
        }
    }

    // 付费推广天数
    if rules.paid_promo_days.is_set() && !rules.paid_promo_days.contains(maozi.paid_promotion_days)
    {
        return Some(format_i64_reason(
            "付费推广天数",
            maozi.paid_promotion_days,
            &rules.paid_promo_days,
        ));
    }

    // 商品卡浏览量
    if rules.card_views.is_set() && !rules.card_views.contains(maozi.card_views) {
        return Some(format_i64_reason(
            "商品卡浏览量",
            maozi.card_views,
            &rules.card_views,
        ));
    }

    // 商品卡加购率（小数 → 百分点）
    if rules.card_cart_rate.is_set() {
        let v = pct_to_points(maozi.card_add_to_cart_rate);
        if !rules.card_cart_rate.contains(v) {
            return Some(format_pct_reason("商品卡加购率", v, &rules.card_cart_rate));
        }
    }

    // 搜索目录浏览量
    if rules.search_views.is_set() && !rules.search_views.contains(maozi.search_views) {
        return Some(format_i64_reason(
            "搜索目录浏览量",
            maozi.search_views,
            &rules.search_views,
        ));
    }

    // 搜索目录加购率（小数 → 百分点）
    if rules.search_cart_rate.is_set() {
        let v = pct_to_points(maozi.search_add_to_cart_rate);
        if !rules.search_cart_rate.contains(v) {
            return Some(format_pct_reason(
                "搜索目录加购率",
                v,
                &rules.search_cart_rate,
            ));
        }
    }

    // 展示转化率（小数 → 百分点）
    if rules.display_conversion.is_set() {
        let v = pct_to_points(maozi.display_conversion_rate);
        if !rules.display_conversion.contains(v) {
            return Some(format_pct_reason(
                "展示转化率",
                v,
                &rules.display_conversion,
            ));
        }
    }

    // 退货取消率（小数 → 百分点）
    if rules.return_cancel_rate.is_set() {
        let v = pct_to_points(maozi.return_cancel_rate);
        if !rules.return_cancel_rate.contains(v) {
            return Some(format_pct_reason(
                "退货取消率",
                v,
                &rules.return_cancel_rate,
            ));
        }
    }

    // 跟卖人数（优先 item.follow_sellers，为 0 时回退面板 seller_count）
    let follower_count = effective_follower_count(item, maozi);
    if rules.follower_count.is_set() {
        if let Some(v) = follower_count {
            if !rules.follower_count.contains(v) {
                return Some(format_i64_reason("跟卖人数", v, &rules.follower_count));
            }
        }
    }

    None
}

// ---------------- 辅助函数 ----------------

/// 从 JSON 对象中读取字符串，缺失或非法时返回默认值。
fn get_string(rules: &Value, key: &str, default: &str) -> String {
    rules
        .get(key)
        .and_then(|v| {
            if let Value::String(s) = v {
                Some(s.clone())
            } else if let Value::Number(n) = v {
                Some(n.to_string())
            } else {
                None
            }
        })
        .unwrap_or_else(|| default.to_string())
}

/// 解析整数范围规则（*_min / *_max）。
fn parse_range_i64(rules: &Value, base: &str) -> RangeRule<i64> {
    RangeRule {
        min: parse_opt_i64(rules.get(format!("{}_min", base))),
        max: parse_opt_i64(rules.get(format!("{}_max", base))),
    }
}

/// 解析浮点范围规则（*_min / *_max）。
fn parse_range_f64(rules: &Value, base: &str) -> RangeRule<f64> {
    RangeRule {
        min: parse_opt_f64(rules.get(format!("{}_min", base))),
        max: parse_opt_f64(rules.get(format!("{}_max", base))),
    }
}

/// 解析重量范围：前端按 g 输入，后端统一转换为 kg。
fn parse_weight_range(rules: &Value) -> RangeRule<f64> {
    RangeRule {
        min: parse_opt_f64(rules.get("weight_min")).map(|g| g / 1000.0),
        max: parse_opt_f64(rules.get("weight_max")).map(|g| g / 1000.0),
    }
}

/// 从 Value 解析可选整数：支持 Number、可解析的 String；空字符串/null/缺失视为 None。
fn parse_opt_i64(v: Option<&Value>) -> Option<i64> {
    match v {
        Some(Value::Number(n)) => n.as_i64(),
        Some(Value::String(s)) if !s.trim().is_empty() => s.trim().parse().ok(),
        _ => None,
    }
}

/// 从 Value 解析可选浮点：支持 Number、可解析的 String；空字符串/null/缺失视为 None。
fn parse_opt_f64(v: Option<&Value>) -> Option<f64> {
    match v {
        Some(Value::Number(n)) => n.as_f64().filter(|f| f.is_finite()),
        Some(Value::String(s)) if !s.trim().is_empty() => {
            s.trim().parse().ok().filter(|f: &f64| f.is_finite())
        }
        _ => None,
    }
}

/// 判断 Value 是否为「实际填写」的值：null、空字符串、空白字符串均视为未填写。
fn is_effectively_present(v: Option<&Value>) -> bool {
    match v {
        Some(Value::String(s)) => !s.trim().is_empty(),
        Some(Value::Null) => false,
        Some(_) => true,
        None => false,
    }
}

/// 枚举字段校验：值实际存在且不在允许列表时报错；空字符串/null 视为未填写。
fn check_enum(rules: &Value, key: &str, allowed: &[&str], errs: &mut Vec<String>) {
    let Some(v) = rules.get(key) else { return };
    if !is_effectively_present(Some(v)) {
        return;
    }
    let s = match v {
        Value::String(s) => s.clone(),
        _ => {
            errs.push(format!("{} 必须是字符串", key));
            return;
        }
    };
    if !allowed.contains(&s.as_str()) {
        errs.push(format!(
            "{} 的值 {} 不合法，允许：{}",
            key,
            s,
            allowed.join(", ")
        ));
    }
}

/// 校验整数范围规则：类型、边界、min<=max。
/// 空字符串/null/缺失的 key 视为未填写，不触发错误。
fn check_range_i64(
    rules: &Value,
    base: &str,
    lower_bound: i64,
    upper_bound: i64,
    errs: &mut Vec<String>,
) {
    let min_key = format!("{}_min", base);
    let max_key = format!("{}_max", base);
    let min_raw = rules.get(&min_key);
    let max_raw = rules.get(&max_key);
    let min = parse_opt_i64(min_raw);
    let max = parse_opt_i64(max_raw);

    // 类型检查：只有实际填写了非空值但解析失败时才报错
    if is_effectively_present(min_raw) && min.is_none() {
        errs.push(format!("{} 必须是有效整数", min_key));
    }
    if is_effectively_present(max_raw) && max.is_none() {
        errs.push(format!("{} 必须是有效整数", max_key));
    }

    if let Some(v) = min {
        if v < lower_bound || v > upper_bound {
            errs.push(format!(
                "{} 超出有效范围 [{}, {}]",
                min_key, lower_bound, upper_bound
            ));
        }
    }
    if let Some(v) = max {
        if v < lower_bound || v > upper_bound {
            errs.push(format!(
                "{} 超出有效范围 [{}, {}]",
                max_key, lower_bound, upper_bound
            ));
        }
    }
    if let (Some(min_v), Some(max_v)) = (min, max) {
        if min_v > max_v {
            errs.push(format!("{} 不能大于 {}", min_key, max_key));
        }
    }
}

/// 校验浮点范围规则：类型、有限性、边界、min<=max。
/// 空字符串/null/缺失的 key 视为未填写，不触发错误。
fn check_range_f64(
    rules: &Value,
    base: &str,
    lower_bound: f64,
    upper_bound: f64,
    errs: &mut Vec<String>,
) {
    let min_key = format!("{}_min", base);
    let max_key = format!("{}_max", base);
    let min_raw = rules.get(&min_key);
    let max_raw = rules.get(&max_key);
    let min = parse_opt_f64(min_raw);
    let max = parse_opt_f64(max_raw);

    // 类型检查：只有实际填写了非空值但解析失败时才报错
    if is_effectively_present(min_raw) && min.is_none() {
        errs.push(format!("{} 必须是有效数字", min_key));
    }
    if is_effectively_present(max_raw) && max.is_none() {
        errs.push(format!("{} 必须是有效数字", max_key));
    }

    if let Some(v) = min {
        if v < lower_bound || v > upper_bound {
            errs.push(format!(
                "{} 超出有效范围 [{}, {}]",
                min_key, lower_bound, upper_bound
            ));
        }
    }
    if let Some(v) = max {
        if v < lower_bound || v > upper_bound {
            errs.push(format!(
                "{} 超出有效范围 [{}, {}]",
                max_key, lower_bound, upper_bound
            ));
        }
    }
    if let (Some(min_v), Some(max_v)) = (min, max) {
        if min_v > max_v {
            errs.push(format!("{} 不能大于 {}", min_key, max_key));
        }
    }
}

/// 将小数转换为百分点（如 0.2569 → 25.69）。
fn pct_to_points(v: f64) -> f64 {
    v * 100.0
}

/// 人民币价格规则判定：规则按 ¥ 设置，采集值 `rub` 为 ₽，按 `rate`（1₽ = rate ¥）
/// 换算后比较。返回 None 表示通过或跳过；Some 为失败原因。
/// 汇率不可用（rate <= 0）时跳过判定，遵循「缺失数据不误杀」原则
/// （任务启动时 worker_setup 对汇率无效已有告警日志）。
fn check_rub_price_rule(label: &str, rub: f64, rule: &RangeRule<f64>, rate: f64) -> Option<String> {
    if !rule.is_set() || rate <= 0.0 {
        return None;
    }
    let cny = rub * rate;
    if rule.contains(cny) {
        return None;
    }
    Some(format!(
        "{} 不在规则范围内：实际 ¥{:.2}（₽{:.2} × 汇率{:.4}），规则 {:?}",
        label, cny, rub, rate, rule
    ))
}

/// 获取有效的跟卖最低价：优先 item.follow_lowest，为 0 时使用面板值。
fn effective_follow_lowest(item: &collectors::RawOzonItem) -> Option<f64> {
    if item.follow_lowest > 0.0 {
        return Some(item.follow_lowest);
    }
    if let Some(maozi) = item.maozi.as_ref() {
        if maozi.follow_lowest_rub > 0.0 {
            return Some(maozi.follow_lowest_rub);
        }
    }
    None
}

/// 获取有效的跟卖人数：优先 item.follow_sellers，为 0 时使用面板值。
fn effective_follower_count(
    item: &collectors::RawOzonItem,
    maozi: &collectors::MaoziPanelData,
) -> Option<i64> {
    if item.follow_sellers > 0 {
        return Some(item.follow_sellers);
    }
    if maozi.seller_count > 0 {
        return Some(maozi.seller_count);
    }
    None
}

fn format_i64_reason(label: &str, actual: i64, rule: &RangeRule<i64>) -> String {
    format!("{} 不在规则范围内：实际 {}，规则 {:?}", label, actual, rule)
}

fn format_price_reason(label: &str, actual: f64, rule: &RangeRule<f64>) -> String {
    format!(
        "{} 不在规则范围内：实际 {:.2}，规则 {:?}",
        label, actual, rule
    )
}

fn format_pct_reason(label: &str, actual: f64, rule: &RangeRule<f64>) -> String {
    format!(
        "{} 不在规则范围内：实际 {:.2}%，规则 {:?}",
        label, actual, rule
    )
}

#[cfg(test)]
#[path = "tests_rule_engine.rs"]
mod tests_rule_engine;
