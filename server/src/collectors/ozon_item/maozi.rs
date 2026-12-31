//! 毛子 ERP 插件面板数据（`window.pb` 注入）。
//!
//! 面板以「label:value」形式注入 Ozon 页面，承载类目 / 品牌 / 佣金 / 尺寸重量 /
//! 跟卖 / 销量等 Ozon 前台不直接暴露的运营指标。
//!
//! 结构说明：插件不使用 Shadow DOM，也不使用 `<maozierp-ui>`；真实结构是外层
//! `<div id="mz-insertion-{pos}-{sku}">` + 内层 `<div data-mz-widget="{sku}">`。
//! Rust 侧只消费 JS 探针产出的扁平 JSON。

use serde_json::Value;
use std::collections::HashMap;

use crate::application::offer_stats::FollowOffer;

use super::item::RawOzonItem;
use super::text::{
    parse_commissions, parse_first_num, parse_pct, parse_rmb, parse_rub_amount,
    parse_seller_count_from_list, parse_volume_mm, parse_weight_g,
};

/// 毛子 ERP 插件面板中提取的运营/类目/佣金/尺寸等数据。
/// 面板以「label:value」形式注入 Ozon 页面，结构稳定但字段较多，
/// 因此同时保留原始 JSON（`raw_json`）与常用解析后字段。
#[derive(Debug, Clone, Default)]
pub struct MaoziPanelData {
    pub raw_json: String,
    pub category: String,
    pub rfbs_commission_rates: Vec<f64>,
    pub fbp_commission_rates: Vec<f64>,
    pub brand: String,
    pub sales_missing: bool,
    pub monthly_sales: i64,
    pub monthly_sales_rub: f64,
    pub monthly_sales_rmb: f64,
    pub monthly_turnover_pct: f64,
    pub daily_sales: f64,
    pub daily_sales_rub: f64,
    pub ad_spend_ratio: f64,
    pub promotion_days: i64,
    pub promotion_discount_pct: f64,
    pub promotion_conversion_pct: f64,
    pub paid_promotion_days: i64,
    pub card_views: i64,
    pub search_views: i64,
    pub card_add_to_cart_rate: f64,
    pub search_add_to_cart_rate: f64,
    pub display_conversion_rate: f64,
    pub product_click_rate: f64,
    pub shipping_mode: String,
    pub return_pickup_fee: f64,
    pub length_mm: f64,
    pub width_mm: f64,
    pub height_mm: f64,
    pub weight_g: f64,
    pub shelf_time: String,
    pub seller_count: i64,
    pub follow_lowest_rub: f64,
    pub follow_lowest_rmb: f64,
    pub follow_highest_rub: f64,
    pub follow_highest_rmb: f64,
    pub return_cancel_rate: f64,
    /// 列表页毛子 ERP 浮层的逐卖家报价（与详情页 `webSellerList` 同源）。
    /// 由 `maozi_follow_offers.js` 在首采时按 SKU 抓取并合并进面板 JSON，
    /// 供 p25/p50/mean 核价方式在**入库前**就能算出基准售价。
    pub follow_offers: Vec<FollowOffer>,
}

/// 解析面板原始 JSON：`{ "1801426198": { "类目": "...", ... } }`。
pub fn parse_maozi_panel_page(raw: &Value) -> HashMap<i64, MaoziPanelData> {
    let mut map = HashMap::new();
    let obj = match raw.as_object() {
        Some(o) => o,
        None => return map,
    };
    for (sku_str, fields_val) in obj {
        let sku: i64 = sku_str.parse().unwrap_or(0);
        if sku == 0 {
            continue;
        }
        if let Some(data) = parse_maozi_fields(fields_val, sku) {
            map.insert(sku, data);
        }
    }
    map
}

/// 将单商品的字段映射解析为 `MaoziPanelData`。
pub fn parse_maozi_fields(v: &Value, _sku: i64) -> Option<MaoziPanelData> {
    let obj = v.as_object()?;
    // 防御性读取：插件面板字段名可能带空格（如「长 宽 高」「重 量」），
    // JS 探针虽已做别名映射，但 Rust 侧仍保留多 key 兜底，防止任何一方遗漏。
    // 通过泛型函数统一处理「单 key」和「多 key 别名」两种调用，避免切片引用类型推断问题。
    fn get_str(obj: &serde_json::Map<String, Value>, keys: &[&str]) -> String {
        for k in keys {
            if let Some(v) = obj.get(*k).and_then(|x| x.as_str()) {
                let s = v.trim();
                // 毛子插件懒加载：widget 容器先渲染，数据字段后异步填充；
                // 未填充时类目等字段是占位符 "--"。占位符必须视为「无值」，
                // 否则 has_any 会把空面板当成有效面板（月销量=0），导致误杀。
                if s.is_empty() || s == "--" || matches!(s, "—" | "暂无数据" | "-") {
                    return String::new();
                }
                return s.to_string();
            }
        }
        String::new()
    }
    fn s<const N: usize>(obj: &serde_json::Map<String, Value>, keys: [&str; N]) -> String {
        get_str(obj, keys.as_slice())
    }
    fn f<const N: usize>(obj: &serde_json::Map<String, Value>, keys: [&str; N]) -> f64 {
        parse_first_num(&get_str(obj, keys.as_slice()))
    }
    fn pct<const N: usize>(obj: &serde_json::Map<String, Value>, keys: [&str; N]) -> f64 {
        parse_pct(&get_str(obj, keys.as_slice()))
    }
    // 面板金额两列口径：`rub` 一律归一到卢布，`rmb` 一律归一到人民币。
    // 面板可能只给「¥5 323.11」（插件按汇率折算过），也可能只给「₽64 844」，
    // 因此两列都按**标注币种**解析后再折算，不能直接把数字透传。
    let rate = crate::exchange::current_rate();
    fn rub<const N: usize>(
        obj: &serde_json::Map<String, Value>,
        keys: [&str; N],
        rate: f64,
    ) -> f64 {
        parse_rub_amount(&get_str(obj, keys.as_slice()), rate)
    }
    fn rmb<const N: usize>(
        obj: &serde_json::Map<String, Value>,
        keys: [&str; N],
        rate: f64,
    ) -> f64 {
        let raw = get_str(obj, keys.as_slice());
        let lower = raw.to_lowercase();
        if raw.contains('¥') || lower.contains("cny") {
            parse_rmb(&raw)
        } else {
            parse_rub_amount(&raw, rate) * rate
        }
    }

    let mut data = MaoziPanelData::default();
    data.raw_json = serde_json::to_string(v).unwrap_or_default();
    data.category = s(obj, ["类目"]);
    data.rfbs_commission_rates = parse_commissions(&s(
        obj,
        [
            "rFBS佣金",
            "rFBS佣金（按售价）",
            "rFBS 佣金",
            "rfbs_rate",
            "佣金",
        ],
    ));
    data.fbp_commission_rates =
        parse_commissions(&s(obj, ["FBP佣金", "FBP佣金（按售价）", "fbp_rate"]));
    data.brand = s(obj, ["品牌"]);
    data.sales_missing = !s(obj, ["月销量"]).contains(|c: char| c.is_ascii_digit());
    data.monthly_sales = f(obj, ["月销量"]).round() as i64;
    data.monthly_sales_rub = rub(obj, ["月销售额"], rate);
    data.monthly_sales_rmb = rmb(obj, ["月销售额"], rate);
    data.monthly_turnover_pct = pct(obj, ["月周转动态"]);
    data.daily_sales = f(obj, ["日销量"]);
    data.daily_sales_rub = rub(obj, ["日销售额"], rate);
    data.ad_spend_ratio = pct(
        obj,
        ["广告费占比", "广告费占比（近30天）", "广告率占比", "drr"],
    );
    data.promotion_days = f(obj, ["参与促销天数"]).round() as i64;
    data.promotion_discount_pct = pct(obj, ["参与促销的折扣"]);
    data.promotion_conversion_pct = pct(obj, ["促销活动的转化率"]);
    data.paid_promotion_days = f(obj, ["付费推广天数"]).round() as i64;
    data.card_views = f(obj, ["商品卡浏览量"]).round() as i64;
    data.search_views = f(obj, ["搜索目录浏览量"]).round() as i64;
    data.card_add_to_cart_rate = pct(obj, ["商品卡加购率"]);
    data.search_add_to_cart_rate = pct(obj, ["搜索目录加购率"]);
    data.display_conversion_rate = pct(obj, ["展示转化率"]);
    data.product_click_rate = pct(obj, ["商品点击率"]);
    data.shipping_mode = s(obj, ["发货模式"]);
    data.return_pickup_fee = f(obj, ["退货取货费"]);
    // 尺寸/重量字段名可能带空格或使用同义词（尺寸/体积/规格/包装尺寸/产品尺寸/外形尺寸）
    let dims = parse_volume_mm(&s(
        obj,
        [
            "长宽高",
            "长 宽 高",
            "尺寸",
            "体积",
            "规格",
            "包装尺寸",
            "产品尺寸",
            "外形尺寸",
        ],
    ));
    data.length_mm = dims.0;
    data.width_mm = dims.1;
    data.height_mm = dims.2;
    data.weight_g = parse_weight_g(&s(
        obj,
        ["重量", "重 量", "净重", "毛重", "产品重量", "总重"],
    ));
    data.shelf_time = s(obj, ["上架时间"]);
    // 跟卖人数：优先从「跟卖列表」文本提取（如 "Aixiang-...等11个卖家" → 11），
    // 其次从「跟卖数量」字段读取（兜底）。
    let follow_list_text = s(obj, ["跟卖列表"]);
    data.seller_count = if parse_seller_count_from_list(&follow_list_text) > 0 {
        parse_seller_count_from_list(&follow_list_text)
    } else {
        f(obj, ["跟卖数量"]).round() as i64
    };
    data.follow_lowest_rub = rub(obj, ["跟卖最低价"], rate);
    data.follow_lowest_rmb = rmb(obj, ["跟卖最低价"], rate);
    data.follow_highest_rub = rub(obj, ["跟卖最高价"], rate);
    data.follow_highest_rmb = rmb(obj, ["跟卖最高价"], rate);
    // 退货取消率（面板字段名「退货取消率」，非「退货取货费」）
    data.return_cancel_rate = pct(obj, ["退货取消率"]);
    // 列表页抓到的逐卖家报价：JSON 探针已按官方 iconOrderPlane/iconOrderCar
    // 标好配送分类并折算为卢布数值，这里只做结构校验、丢掉脏价。
    if let Some(v) = obj.get("follow_offers") {
        data.follow_offers = serde_json::from_value::<Vec<FollowOffer>>(v.clone())
            .unwrap_or_default()
            .into_iter()
            .filter(|o| o.price.is_finite() && o.price > 0.0)
            .collect();
    }

    // 必须至少解析出一条毛子面板自身字段才算有效面板；
    // 严禁仅凭列表页跟卖探针注入的 follow_offers 判为有效面板，
    // 否则懒加载未就绪的卡片会被误标 Present + monthly_sales=0，当成 0 销量永久误杀。
    let has_any = !data.category.is_empty()
        || data.monthly_sales > 0
        || data.monthly_sales_rub > 0.0
        || !data.rfbs_commission_rates.is_empty()
        || data.ad_spend_ratio > 0.0
        || data.weight_g > 0.0
        || !data.shelf_time.is_empty()
        || data.seller_count > 0;
    if !has_any {
        return None;
    }
    Some(data)
}

impl MaoziPanelData {
    /// 根据上架时间字符串计算已上架天数。
    /// 支持格式：`YYYY-MM`、`YYYY-MM-DD`、`YYYY/MM/DD`；解析失败返回 None。
    pub fn shelf_days(&self) -> Option<i64> {
        parse_shelf_days(&self.shelf_time)
    }
}

/// 从上架时间字符串解析已上架天数（到今天为止）。
/// 支持格式：`YYYY-MM`、`YYYY-MM-DD`、`YYYY/MM/DD`。
pub fn parse_shelf_days(shelf_time: &str) -> Option<i64> {
    let s = shelf_time.trim();
    if s.is_empty() {
        return None;
    }

    // 尝试完整日期格式
    let date = chrono::NaiveDate::parse_from_str(s, "%Y-%m-%d")
        .or_else(|_| chrono::NaiveDate::parse_from_str(s, "%Y/%m/%d"))
        .or_else(|_| {
            // 仅年月时，默认取当月 1 号
            chrono::NaiveDate::parse_from_str(&format!("{}-01", s), "%Y-%m-%d")
        })
        .or_else(|_| {
            // 兼容年月带空格分隔的意外情况
            chrono::NaiveDate::parse_from_str(&format!("{}-01", s), "%Y-%m-%d")
        })
        .ok()?;

    let today = chrono::Local::now().naive_local().date();
    Some((today - date).num_days())
}

/// 把面板数据回写到 RawOzonItem（作为 Ozon 页面/插件/货源的兜底补充）。
pub fn apply_maozi_panel(item: &mut RawOzonItem, data: &MaoziPanelData) {
    if item.category_name.is_empty() && !data.category.is_empty() {
        item.category_name = data.category.clone();
    }
    if item.brand.is_empty() && !data.brand.is_empty() {
        item.brand = data.brand.clone();
    }
    if item.shipping_mode.is_empty() && !data.shipping_mode.is_empty() {
        item.shipping_mode = data.shipping_mode.clone();
    }
    // 重量/尺寸：Ozon 侧缺失时用面板值（g/mm → kg/cm）
    if item.weight_kg <= 0.0 && data.weight_g > 0.0 {
        item.weight_kg = data.weight_g / 1000.0;
    }
    if item.length_cm <= 0.0 && data.length_mm > 0.0 {
        item.length_cm = data.length_mm / 10.0;
    }
    if item.width_cm <= 0.0 && data.width_mm > 0.0 {
        item.width_cm = data.width_mm / 10.0;
    }
    if item.height_cm <= 0.0 && data.height_mm > 0.0 {
        item.height_cm = data.height_mm / 10.0;
    }
    // 跟卖数据：Ozon API 未取得时用面板值
    if item.follow_sellers <= 0 && data.seller_count > 0 {
        item.follow_sellers = data.seller_count;
    }
    if data.follow_lowest_rub.is_finite() && data.follow_lowest_rub > 0.0
        && (item.follow_lowest <= 0.0 || data.follow_lowest_rub < item.follow_lowest)
    {
        item.follow_lowest = data.follow_lowest_rub;
    }
    if item.follow_highest <= 0.0 && data.follow_highest_rub > 0.0 {
        item.follow_highest = data.follow_highest_rub;
    }
    // 报价分布：面板探针已按 SKU 归属，非空才写，避免用空数组覆盖别的来源。
    if !data.follow_offers.is_empty() {
        item.follow_offers = data.follow_offers.clone();
    }
    // 发货区域：跟卖列表中存在中国跨境直邮报价 → 标记「可跨境跟卖」。
    // 面板只有本土报价时，若列表页区域仍未知，则据报价分布推断为俄本土。
    if data.follow_offers.iter().any(|o| {
        matches!(
            o.scope,
            crate::application::offer_stats::DeliveryScope::CrossBorder
        )
    }) {
        item.has_cn_cross_border_seller = true;
    } else if item.delivery_scope == "unknown" && !data.follow_offers.is_empty() {
        item.delivery_scope = "local_ru".to_string();
        if item.origin_country.is_empty() {
            item.origin_country = "Россия".to_string();
        }
    }

    if item.shipping_mode.is_empty() && !data.shipping_mode.is_empty() {
        item.shipping_mode = data.shipping_mode.clone();
    }
    item.maozi = Some(data.clone());
}
