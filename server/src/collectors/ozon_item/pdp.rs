//! Ozon 商品详情页（PDP）字段解析与回写。
//!
//! 列表页只能拿到卡片级字段；价格体系（黑标 / 绿标 / 钱包价）、卖家、库存、变体、
//! 销售统计等必须进详情页才能采集。本模块负责把探针产出的扁平 JSON 收敛成
//! `PdpFields`，并映射为平台无关的 `ListingDetail`。
//!
//! 取值语义（消费侧务必保持，避免「0 与未采到」混淆）：
//! - `Option<f64>`：`None` = 未采到（落 NULL），`Some(0.0)` 才代表真实 0；
//! - `available_stock` / `follow_count` / `declared_variant_total` / `is_available`
//!   用 `-1` 表示未采到，与真实 0（缺货 / 无跟卖 / 不在售）严格区分。

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::domain::ListingDetail;

use super::item::RawOzonItem;
use super::variants::parse_ozon_variants;

/// Ozon 商品详情页（PDP）专有商业字段，来自探针 `extract_ozon_pdp_fields.js`。
///
/// 背景：首采只扫列表页卡片，而价格体系（黑标/绿标/钱包价）、卖家、库存、变体等
/// 只能在详情页拿到 —— 这些字段此前一直缺失，需靠「按需深度采集」补齐。
///
/// 取值语义（落库与消费侧务必保持，避免再次出现「0 与未采到混淆」）：
/// - `Option<f64>`：`None` = 未采到（落 NULL），`Some(0.0)` 才代表真实 0；
/// - `available_stock / follow_count / declared_variant_total`：用 `-1` 表示未采到，
///   与「真实 0」（缺货 / 无跟卖）严格区分；
/// - `green_price_inferred`：`true` 表示绿价不是页面给的，而是由黑价补齐/修正得来。
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct PdpFields {
    // —— 价格体系 ——
    pub black_price: Option<f64>,
    pub black_currency: String,
    pub green_price: Option<f64>,
    pub green_currency: String,
    pub wallet_price: Option<f64>,
    pub wallet_currency: String,
    pub original_price: Option<f64>,
    pub original_currency: String,
    pub green_price_inferred: bool,
    /// 在售标记：0=不在售，1=在售，-1=未采到
    pub is_available: i64,

    // —— 归属 ——
    pub seller_name: String,
    pub seller_link: String,
    pub seller_id: i64,
    /// 品牌（Ozon 属性 ID 85，跨类目固定）。空串 = 未采到。
    pub brand: String,
    pub brand_link: String,
    /// 品牌实体 ID（来自 /brand/<slug>-<id>/ 链接），不是属性 ID
    pub brand_id: i64,

    // —— 库存与物流 ——
    /// 可售库存；-1 = 未采到（区别于真实 0）
    pub available_stock: i64,
    pub shipping_mode: String,

    // —— 跟卖 ——
    pub follow_count: i64,
    pub follow_min_price: Option<f64>,
    pub follow_min_price_currency: String,

    // —— 销售统计（来自 state-paginator.detail_info，前台可得）——
    pub sold_count: Option<f64>,
    pub sold_sum: Option<f64>,
    pub gmv_sum: Option<f64>,
    pub avg_price: Option<f64>,
    pub views: Option<f64>,
    pub session_count: Option<f64>,
    pub conv_to_cart: Option<f64>,
    pub conv_to_order: Option<f64>,
    pub discount: Option<f64>,
    /// 首次上架日期（前台 `create_date`）
    pub first_list_date: String,
    pub lunch_date: String,

    // —— 结构化数据 ——
    pub breadcrumbs: Vec<Value>,
    pub variants: Vec<Value>,
    pub variant_dimensions: Vec<Value>,
    pub declared_variant_total: i64,
    pub hashtags: Vec<String>,
    /// 富文本描述原始块结构（对应 Ozon attr 11254）
    pub rich_blocks_json: String,
    pub rich_text: String,
    pub video_urls: Vec<String>,
    pub video_covers: Vec<String>,

    // —— 素材增强（补齐此前一直缺失的字段，来自扩展 sku-collect/pdp-extract 同源思路）——
    /// Ozon 商品详细描述（webDescription / JSON-LD Product.description）。
    pub description: String,
    /// 商品特性（Характеристики）：[{name, value}]，中文/俄文键全量保留。
    pub characteristics: Vec<Value>,
    /// 类目 type_id（从特性「类型/Тип/Type」识别，0=未采到）。
    pub type_id: i64,
    /// 增值税率（НДС / VAT）。
    pub vat: String,
    /// 重量单位（g / kg），提交 /v3/product/import 的 weight_unit。
    pub weight_unit: String,
    /// 尺寸单位（mm / cm），提交 dimension_unit。
    pub dimension_unit: String,
}

const MISSING_INT: i64 = -1;

impl PdpFields {
    /// 「全部未采到」构造。
    ///
    /// 必须显式用本函数而不是 `Default::default()`：`derive(Default)` 会把整数哨兵字段
    /// 填成 0，那正是「未采到」与「真实 0（缺货 / 无跟卖）」混淆的根源。
    fn missing() -> Self {
        PdpFields {
            available_stock: MISSING_INT,
            follow_count: MISSING_INT,
            declared_variant_total: MISSING_INT,
            is_available: MISSING_INT,
            ..Default::default()
        }
    }
}

/// 取可选数值：JSON 中缺失/null 返回 None，落到 Option<f64> 而非 0，
/// 以区分「未采到」与「真实 0」。
fn opt_f64(obj: &serde_json::Map<String, Value>, key: &str) -> Option<f64> {
    match obj.get(key) {
        Some(v) => v.as_f64().filter(|n| n.is_finite()),
        None => None,
    }
}

fn str_field(obj: &serde_json::Map<String, Value>, key: &str) -> String {
    obj.get(key)
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string()
}

fn int_field_or_missing(obj: &serde_json::Map<String, Value>, key: &str) -> i64 {
    match obj.get(key) {
        Some(v) => v.as_i64().unwrap_or(MISSING_INT),
        None => MISSING_INT,
    }
}

fn str_array_field(obj: &serde_json::Map<String, Value>, key: &str) -> Vec<String> {
    obj.get(key)
        .and_then(|v| v.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str().map(|s| s.to_string()))
                .filter(|s| !s.is_empty())
                .collect()
        })
        .unwrap_or_default()
}

fn value_array_field(obj: &serde_json::Map<String, Value>, key: &str) -> Vec<Value> {
    obj.get(key)
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default()
}

/// 解析探针返回值 → `PdpFields`。探针产出的是扁平 JSON，这里做类型收敛，
/// 不做业务推断（推断逻辑已在 JS 侧完成，避免两侧语义漂移）。
pub fn parse_pdp_fields(v: &Value) -> PdpFields {
    let obj = match v.as_object() {
        Some(o) => o,
        None => return PdpFields::missing(),
    };
    let mut f = PdpFields::missing();

    if let Some(p) = obj.get("price").and_then(|x| x.as_object()) {
        f.black_price = opt_f64(p, "black");
        f.black_currency = str_field(p, "blackCurrency");
        f.green_price = opt_f64(p, "green");
        f.green_currency = str_field(p, "greenCurrency");
        f.wallet_price = opt_f64(p, "wallet");
        f.wallet_currency = str_field(p, "walletCurrency");
        f.original_price = opt_f64(p, "original");
        f.original_currency = str_field(p, "originalCurrency");
        f.green_price_inferred = p
            .get("greenInferred")
            .and_then(|x| x.as_bool())
            .unwrap_or(false);
        f.is_available = match p.get("isAvailable") {
            Some(x) => x
                .as_bool()
                .map(|b| if b { 1 } else { 0 })
                .unwrap_or(MISSING_INT),
            None => MISSING_INT,
        };
    }

    if let Some(s) = obj.get("seller").and_then(|x| x.as_object()) {
        f.seller_name = str_field(s, "name");
        f.seller_link = str_field(s, "link");
        f.seller_id = s.get("id").and_then(|x| x.as_i64()).unwrap_or(0);
    }

    if let Some(b) = obj.get("brand").and_then(|x| x.as_object()) {
        f.brand = str_field(b, "name");
        f.brand_link = str_field(b, "link");
        f.brand_id = b.get("id").and_then(|x| x.as_i64()).unwrap_or(0);
    }

    if let Some(st) = obj.get("stock").and_then(|x| x.as_object()) {
        f.available_stock = int_field_or_missing(st, "freeRest");
    }

    f.shipping_mode = str_field(obj, "shippingMode");

    if let Some(fl) = obj.get("follow").and_then(|x| x.as_object()) {
        f.follow_count = int_field_or_missing(fl, "count");
        f.follow_min_price = opt_f64(fl, "minPrice");
        f.follow_min_price_currency = str_field(fl, "minPriceCurrency");
    }

    if let Some(sl) = obj.get("sales").and_then(|x| x.as_object()) {
        f.sold_count = opt_f64(sl, "soldCount");
        f.sold_sum = opt_f64(sl, "soldSum");
        f.gmv_sum = opt_f64(sl, "gmvSum");
        f.avg_price = opt_f64(sl, "avgPrice");
        f.views = opt_f64(sl, "views");
        f.session_count = opt_f64(sl, "sessionCount");
        f.conv_to_cart = opt_f64(sl, "convToCart");
        f.conv_to_order = opt_f64(sl, "convToOrder");
        f.discount = opt_f64(sl, "discount");
        f.first_list_date = str_field(sl, "createDate");
        f.lunch_date = str_field(sl, "lunchDate");
    }

    f.breadcrumbs = value_array_field(obj, "breadcrumbs");
    f.variants = value_array_field(obj, "variants");
    f.variant_dimensions = value_array_field(obj, "variantDimensions");
    let declared = obj.get("declaredVariantTotal").and_then(|x| x.as_i64());
    if let Some(d) = declared {
        f.declared_variant_total = d;
    }
    f.hashtags = str_array_field(obj, "hashtags");

    // —— 素材增强字段 ——
    f.description = str_field(obj, "description");
    f.characteristics = value_array_field(obj, "characteristics");
    f.type_id = obj.get("typeId").and_then(|x| x.as_i64()).unwrap_or(0);
    f.vat = str_field(obj, "vat");
    f.weight_unit = str_field(obj, "weightUnit");
    f.dimension_unit = str_field(obj, "dimensionUnit");

    if let Some(r) = obj.get("rich").and_then(|x| x.as_object()) {
        f.rich_blocks_json = str_field(r, "blocksJson");
        f.rich_text = str_field(r, "text");
    }

    // 视频：`videos` 是 [{url, cover}] 对象数组，拆成两条平行数组（url 与 cover 同序）。
    if let Some(arr) = obj.get("videos").and_then(|x| x.as_array()) {
        for item in arr {
            if let Some(u) = item.get("url").and_then(|x| x.as_str()) {
                if !u.is_empty() {
                    f.video_urls.push(u.to_string());
                    f.video_covers.push(
                        item.get("cover")
                            .and_then(|x| x.as_str())
                            .unwrap_or("")
                            .to_string(),
                    );
                }
            }
        }
    }

    f
}

/// 把 PDP 深度采集结果回写到 `RawOzonItem`。
///
/// 冲突处理原则：**PDP 详情页数据优先于列表页/面板推断值**，但仅覆盖「当时缺失」的字段，
/// 与 `apply_maozi_panel` 的补充语义保持一致。
pub fn apply_pdp_fields(item: &mut RawOzonItem, v: &Value) {
    let f = parse_pdp_fields(v);

    // 价格：详情页黑标价比列表页现价更权威，且列表页受单位价（₽/г）干扰。
    if let Some(p) = f.black_price {
        if item.price <= 0.0 || (p > 0.0 && f.is_available != MISSING_INT) {
            item.price = p;
        }
    }
    if let Some(o) = f.original_price {
        if item.old_price <= 0.0 {
            item.old_price = o;
        }
    }
    if item.shipping_mode.is_empty() && !f.shipping_mode.is_empty() {
        item.shipping_mode = f.shipping_mode.clone();
    }
    if item.follow_sellers <= 0 && f.follow_count > 0 {
        item.follow_sellers = f.follow_count;
    }
    if item.follow_lowest <= 0.0 {
        if let Some(m) = f.follow_min_price {
            item.follow_lowest = m;
        }
    }

    item.pdp = Some(f.clone());
    // R3 多 SKU：PDP 解析出的变体直接落成结构化 SKU，供后续入库到 `product_skus` 表。
    item.skus = parse_ozon_variants(&f.variants);
}

/// 把 Ozon PDP 字段（`PdpFields`）映射成平台详情扩展对象 `ListingDetail`。
///
/// 平台相关的「补全详情」（卖家、品牌、面包屑、视频、销售统计、变体维度、富文本等）此前被
/// 直接写进 `collected_products` 宽表列。这里改为挂接到 `listing_details` 表（按
/// `(product_id, platform)` 唯一），新增平台或补全字段时不必再 `ALTER TABLE` 加列。
///
/// `data` 存结构化关键字段；`raw` 存 `PdpFields` 的完整 JSON，保证 round-trip 不丢字段。
pub fn build_ozon_listing_detail(f: &PdpFields) -> ListingDetail {
    let mut data = serde_json::Map::new();
    data.insert("seller_name".into(), Value::String(f.seller_name.clone()));
    data.insert("seller_id".into(), serde_json::json!(f.seller_id));
    data.insert("seller_link".into(), Value::String(f.seller_link.clone()));
    data.insert("brand".into(), Value::String(f.brand.clone()));
    data.insert("brand_id".into(), serde_json::json!(f.brand_id));
    data.insert("brand_link".into(), Value::String(f.brand_link.clone()));
    data.insert("is_available".into(), serde_json::json!(f.is_available));
    data.insert(
        "available_stock".into(),
        serde_json::json!(f.available_stock),
    );
    data.insert(
        "shipping_mode".into(),
        Value::String(f.shipping_mode.clone()),
    );
    data.insert("follow_count".into(), serde_json::json!(f.follow_count));
    data.insert("follow_min_price".into(), opt_f64_json(f.follow_min_price));
    data.insert("sold_count".into(), opt_f64_json(f.sold_count));
    data.insert("sold_sum".into(), opt_f64_json(f.sold_sum));
    data.insert("gmv_sum".into(), opt_f64_json(f.gmv_sum));
    data.insert("avg_price".into(), opt_f64_json(f.avg_price));
    data.insert("views".into(), opt_f64_json(f.views));
    data.insert("session_count".into(), opt_f64_json(f.session_count));
    data.insert("conv_to_cart".into(), opt_f64_json(f.conv_to_cart));
    data.insert("conv_to_order".into(), opt_f64_json(f.conv_to_order));
    data.insert("discount".into(), opt_f64_json(f.discount));
    data.insert(
        "first_list_date".into(),
        Value::String(f.first_list_date.clone()),
    );
    data.insert("lunch_date".into(), Value::String(f.lunch_date.clone()));
    data.insert("breadcrumbs".into(), Value::Array(f.breadcrumbs.clone()));
    data.insert("hashtags".into(), serde_json::json!(f.hashtags));
    data.insert(
        "variant_dimensions".into(),
        Value::Array(f.variant_dimensions.clone()),
    );
    data.insert(
        "declared_variant_total".into(),
        serde_json::json!(f.declared_variant_total),
    );
    data.insert("rich_text".into(), Value::String(f.rich_text.clone()));
    data.insert("description".into(), Value::String(f.description.clone()));
    data.insert(
        "characteristics".into(),
        Value::Array(f.characteristics.clone()),
    );
    data.insert("type_id".into(), serde_json::json!(f.type_id));
    data.insert("vat".into(), Value::String(f.vat.clone()));
    data.insert("weight_unit".into(), Value::String(f.weight_unit.clone()));
    data.insert(
        "dimension_unit".into(),
        Value::String(f.dimension_unit.clone()),
    );
    data.insert("video_urls".into(), serde_json::json!(f.video_urls));
    data.insert("video_covers".into(), serde_json::json!(f.video_covers));

    ListingDetail {
        product_id: 0, // 由调用方在落库时填入
        platform: "ozon".to_string(),
        data: Value::Object(data),
        raw: serde_json::to_value(f).unwrap_or(Value::Object(serde_json::Map::new())),
    }
}

/// 把 `Option<f64>` 序列化为 JSON（None → null），与全局「缺失即 NULL」约定一致。
fn opt_f64_json(v: Option<f64>) -> Value {
    match v {
        Some(x) => serde_json::json!(x),
        None => Value::Null,
    }
}
