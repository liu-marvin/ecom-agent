//! composer 响应解析：从 states 中提取图/描述/评论/特性（纯解析，不含请求）。
//!
//! 承载 `extract_composer_*` / `scan_characteristics_state` / `characteristic_*_text`。
//! 均为行为不变的搬移。`try_api_detail` / `try_api_reviews` 见同级 `composer_attempt.rs`。

use serde_json::Value;

use crate::application::offer_stats::{parse_money, DeliveryScope, FollowOffer};
use crate::persistence::repositories::enrichment_repository::EnrichmentReviewInput;

use super::EnrichmentOrchestrator;

/// composer API 直通路径的商业字段（跟卖 / 价格体系）。
///
/// 与 DOM 探针 `extract_ozon_pdp_fields.js` 同口径，但数据源是 composer 响应的
/// `widgetStates`（实测 PDP 响应含 `webBestSeller-*` / `webPrice-*` 的字符串化 JSON，
/// 2026-11-08 SKU 3740778074：count="290"、textRs "от 534 ₽"、cardPrice "1 242 ₽"）。
///
/// 为什么必须从这里解析：素材增强「API 全量成功 → complete_api_only」路径不开浏览器，
/// 列表卡片又没有跟卖信息 —— 不解析 composer，跟卖人数/最低价在任何路径都采不到，
/// 核价天花板（采集价与跟卖最低价的平均）就永远退化成采集价单极。
#[derive(Debug, Default, Clone)]
pub(crate) struct ComposerCommercial {
    /// 跟卖卖家数；-1 = 未采到（区别于真实 0）
    pub follow_count: i64,
    /// 跟卖最低价（原始币种）
    pub follow_min_price: Option<f64>,
    /// 跟卖最低价币种（RUB/KZT/CNY/USD；空 = 未识别）
    pub follow_currency: String,
    /// 绿价（webPrice.cardPrice：Ozon 卡/合作银行价）
    pub green_price: Option<f64>,
    /// 黑价（webPrice.price：其他银行价，即常规挂牌价）
    pub black_price: Option<f64>,
    /// 价格币种
    pub price_currency: String,
}

impl ComposerCommercial {
    pub fn is_empty(&self) -> bool {
        self.follow_count < 0
            && self.follow_min_price.is_none()
            && self.green_price.is_none()
            && self.black_price.is_none()
    }
}

impl EnrichmentOrchestrator {
    /// 从 composer 响应的 widgetStates 中提取商业字段（跟卖 / 价格体系）。
    ///
    /// PDP 页型的商业 widget 在顶层 `widgetStates`；老版响应/其他页型可能落在
    /// `states`，两个映射都扫。值通常是字符串化 JSON，先解析再取字段。
    pub(crate) fn extract_composer_commercial(v: &Value) -> ComposerCommercial {
        let mut out = ComposerCommercial {
            follow_count: -1,
            ..Default::default()
        };
        for map_key in ["widgetStates", "states"] {
            let Some(states) = v.get(map_key).and_then(|s| s.as_object()) else {
                continue;
            };
            for (key, raw) in states {
                let lk = key.to_lowercase();
                if lk.starts_with("webbestseller") && out.follow_count < 0 {
                    if let Some(state) = parse_state_value(raw) {
                        parse_best_seller(&state, &mut out);
                    }
                } else if lk.starts_with("webprice-") && out.black_price.is_none() {
                    if let Some(state) = parse_state_value(raw) {
                        parse_web_price(&state, &mut out);
                    }
                }
            }
        }
        out
    }

    /// 从「其他卖家的优惠」弹层（`webSellerList` widget）解析全部跟卖报价。
    ///
    /// 端点：`/api/composer-api.bx/page/json/v2?url=/modal/otherOffersFromSellers?product_id=<sku>&sort=price`
    /// 实测（2026-11-08 SKU 3740778074）一次返回 291 条、无分页：
    /// `sellers[].name`、`sellers[].price.cardPrice.price`、
    /// `sellers[].advantages[].iconKey`（`iconOrderPlane`=跨境直邮 / `iconOrderCar`=本地仓）、
    /// `advantages[].contentRs.headRs[].content`（交货日期）。
    ///
    /// 返回 `(报价列表, 识别到的币种)`；价格为**原始币种**，调用方按 `price_to_rub`
    /// 折算后再落库。解析采用容错递归：widget 值可能是字符串化 JSON，字段嵌套层级
    /// 在 Ozon 改版时容易变，写死层级会静默采到 0 条。
    pub(crate) fn extract_seller_offers(v: &Value) -> (Vec<FollowOffer>, String) {
        let mut offers: Vec<FollowOffer> = Vec::new();
        let mut currency = String::new();
        for map_key in ["widgetStates", "states"] {
            let Some(states) = v.get(map_key).and_then(|s| s.as_object()) else {
                continue;
            };
            for (key, raw) in states {
                if !key.to_lowercase().contains("websellerlist") {
                    continue;
                }
                let Some(state) = parse_state_value(raw) else {
                    continue;
                };
                let mut sellers: Vec<&Value> = Vec::new();
                collect_seller_nodes(&state, &mut sellers, 0);
                for seller in sellers {
                    let Some((price, cur)) = seller_price(seller) else {
                        continue;
                    };
                    if currency.is_empty() && !cur.is_empty() {
                        currency = cur.clone();
                    }
                    if !(price.is_finite() && price > 0.0) {
                        continue;
                    }
                    let mut offer = FollowOffer::new(price, detect_delivery_scope(seller));
                    offer.seller = seller
                        .get("name")
                        .or_else(|| seller.get("sellerName"))
                        .or_else(|| seller.get("title"))
                        .and_then(|x| x.as_str())
                        .unwrap_or("")
                        .chars()
                        .take(80)
                        .collect();
                    offer.delivery = collect_delivery_text(seller);
                    offers.push(offer);
                }
            }
        }
        // 同一卖家重复出现（不同排序 widget）时按「价格+卖家」去重，避免分位数被重复计数。
        let mut seen = std::collections::HashSet::new();
        offers.retain(|o| seen.insert(format!("{:.2}|{}|{}", o.price, o.seller, o.scope.as_str())));
        (offers, currency)
    }

    /// 从 composer 响应的 states 中尝试提取商品主图 URL 列表。
    pub(crate) fn extract_composer_images(v: &Value) -> Vec<String> {
        let mut out = Vec::new();
        let states = match v.get("states").and_then(|s| s.as_object()) {
            Some(s) => s,
            None => return out,
        };
        for (_, state) in states {
            // 常见图片数组字段：images / gallery / photos /webGallery
            for field in ["images", "gallery", "photos", "webGallery"] {
                if let Some(arr) = state.get(field).and_then(|x| x.as_array()) {
                    for img in arr {
                        for key in ["src", "url", "imageUrl", "large", "origin", "hiRes"] {
                            if let Some(u) = img.get(key).and_then(|x| x.as_str()) {
                                if !u.is_empty() && !out.contains(&u.to_string()) {
                                    log::info!("key {} found, image: {}", key, u);
                                    out.push(u.to_string());
                                }
                                break;
                            }
                        }
                    }
                }
            }
        }
        out
    }

    /// 从 composer 响应的 states 中尝试提取商品描述。
    pub(crate) fn extract_composer_description(v: &Value) -> String {
        let states = match v.get("states").and_then(|s| s.as_object()) {
            Some(s) => s,
            None => return String::new(),
        };
        for (_, state) in states {
            // 直接命中 description / text / content
            for key in ["description", "text", "content"] {
                if let Some(text) = state.get(key).and_then(|x| x.as_str()) {
                    // `text` 在分享/锚点 widget 里就是商品自身的 URL，不能当描述。
                    if !text.trim().is_empty() && !crate::application::is_url_like(text) {
                        return text.to_string();
                    }
                }
            }
            // 有些描述藏在嵌套对象里
            if let Some(obj) = state.as_object() {
                for (_, sub) in obj {
                    if let Some(text) = sub.get("description").and_then(|x| x.as_str()) {
                        if !text.trim().is_empty() && !crate::application::is_url_like(text) {
                            return text.to_string();
                        }
                    }
                }
            }
        }
        String::new()
    }

    /// 从 composer 响应的 states 中尝试提取评论列表。
    /// 注意：主商品 composer 端点通常只有评论统计，完整评论在 /reviews/ 子路径；
    /// 这里做最佳努力解析，找不到时返回空，由调用方回退 DOM。
    pub(crate) fn extract_composer_reviews(v: &Value) -> Vec<EnrichmentReviewInput> {
        let mut raw = Vec::new();
        let states = match v.get("states").and_then(|s| s.as_object()) {
            Some(s) => s,
            None => return raw,
        };
        for (_, state) in states {
            if let Some(arr) = state.get("reviews").and_then(|x| x.as_array()) {
                for r in arr {
                    let rating = r.get("rating").and_then(|x| x.as_i64()).unwrap_or(0) as i32;
                    if rating != 1 && rating != 2 && rating != 5 {
                        continue;
                    }
                    raw.push(EnrichmentReviewInput {
                        rating,
                        content: r
                            .get("content")
                            .or_else(|| r.get("text"))
                            .and_then(|x| x.as_str())
                            .unwrap_or("")
                            .to_string(),
                        review_time: r
                            .get("time")
                            .or_else(|| r.get("date"))
                            .or_else(|| r.get("publishedAt"))
                            .and_then(|x| x.as_str())
                            .unwrap_or("")
                            .to_string(),
                        nickname: r
                            .get("nickname")
                            .or_else(|| r.get("author"))
                            .or_else(|| r.get("userName"))
                            .and_then(|x| x.as_str())
                            .unwrap_or("")
                            .to_string(),
                        video_url: r
                            .get("video_url")
                            .or_else(|| r.get("videoUrl"))
                            .or_else(|| r.get("video"))
                            .and_then(|x| x.as_str())
                            .unwrap_or("")
                            .to_string(),
                        bucket: if rating == 5 {
                            "positive".to_string()
                        } else {
                            "negative".to_string()
                        },
                    });
                }
            }
        }
        // 应用与 parse_reviews 相同的 bucket 上限
        let mut pos: usize = 0;
        let mut neg: usize = 0;
        raw.into_iter()
            .filter(|r| {
                let cap = if r.rating == 5 { &mut pos } else { &mut neg };
                if *cap >= 10 {
                    return false;
                }
                *cap += 1;
                true
            })
            .collect()
    }

    /// 从 composer 响应的 states 中提取商品特性（Характеристики）。
    /// Ozon 把特性数据放在 `webShortCharacteristics-*` / `webCharacteristics-*` 等 state 中，
    /// 值通常是字符串化的 JSON：{"characteristics":[{"title":{"textRs":[{"content":"Вес"}]},"values":[{"text":"1.2 кг"}]}]}。
    pub(crate) fn extract_composer_characteristics(v: &Value) -> Value {
        let mut out = serde_json::Map::new();
        let states = match v.get("states").and_then(|s| s.as_object()) {
            Some(s) => s,
            None => return Value::Object(out),
        };
        for (state_key, state) in states {
            let lk = state_key.to_lowercase();
            if !lk.contains("characteristics") && !lk.contains("характеристики") {
                continue;
            }
            // state 可能是字符串化 JSON，先尝试解析。
            let state_val = if let Some(s) = state.as_str() {
                serde_json::from_str::<Value>(s).unwrap_or_else(|_| state.clone())
            } else {
                state.clone()
            };
            Self::scan_characteristics_state(&state_val, &mut out);
        }
        Value::Object(out)
    }

    /// 递归扫描单个 state，把 {title, values} 或 {key: value} 结构写入 out。
    fn scan_characteristics_state(v: &Value, out: &mut serde_json::Map<String, Value>) {
        match v {
            Value::Array(arr) => {
                for item in arr {
                    Self::scan_characteristics_state(item, out);
                }
            }
            Value::Object(m) => {
                // 如果对象同时有 title 和 values，视为一条特性。
                if m.contains_key("title") && m.contains_key("values") {
                    let key = Self::characteristic_title_text(m.get("title").unwrap());
                    let val = Self::characteristic_values_text(m.get("values").unwrap());
                    if !key.is_empty() {
                        out.insert(key, Value::String(val));
                        return;
                    }
                }
                // 否则递归遍历。
                for (_, val) in m {
                    Self::scan_characteristics_state(val, out);
                }
            }
            _ => {}
        }
    }

    /// 从特性 title 中抽取可读名称（字符串或 {textRs:[{content}]}）。
    fn characteristic_title_text(v: &Value) -> String {
        if let Some(s) = v.as_str() {
            return s.trim().to_string();
        }
        if let Some(arr) = v.get("textRs").and_then(|x| x.as_array()) {
            let mut out = String::new();
            for t in arr {
                if let Some(c) = t.get("content").and_then(|x| x.as_str()) {
                    out.push_str(c);
                }
            }
            return out.trim().to_string();
        }
        if let Some(s) = v.get("text").and_then(|x| x.as_str()) {
            return s.trim().to_string();
        }
        String::new()
    }

    /// 从特性 values 中抽取值（values[].text 或直接字符串）。
    fn characteristic_values_text(v: &Value) -> String {
        if let Some(s) = v.as_str() {
            return s.trim().to_string();
        }
        if let Some(arr) = v.as_array() {
            let parts: Vec<String> = arr
                .iter()
                .filter_map(|item| {
                    if let Some(s) = item.as_str() {
                        Some(s.trim().to_string())
                    } else {
                        item.get("text")
                            .or_else(|| item.get("value"))
                            .and_then(|x| x.as_str())
                            .map(|s| s.trim().to_string())
                    }
                })
                .filter(|s| !s.is_empty())
                .collect();
            return parts.join(", ");
        }
        String::new()
    }
}

// ————— webSellerList 跟卖报价解析的私有辅助 —————

/// 递归找出所有卖家节点。Ozon 的 `webSellerList` state 里卖家数组可能叫
/// `sellers` / `offers` / `items`，也可能嵌在 `list` / `data` 下一层。
fn collect_seller_nodes<'a>(v: &'a Value, out: &mut Vec<&'a Value>, depth: usize) {
    if depth > 6 {
        return;
    }
    match v {
        Value::Array(arr) => {
            for item in arr {
                if item
                    .as_object()
                    .map(|o| o.contains_key("price"))
                    .unwrap_or(false)
                {
                    out.push(item);
                } else {
                    collect_seller_nodes(item, out, depth + 1);
                }
            }
        }
        Value::Object(m) => {
            for (k, val) in m {
                let lk = k.to_lowercase();
                if matches!(lk.as_str(), "sellers" | "offers" | "items" | "list") {
                    if let Some(arr) = val.as_array() {
                        for item in arr {
                            if item.is_object() {
                                out.push(item);
                            }
                        }
                        continue;
                    }
                }
                collect_seller_nodes(val, out, depth + 1);
            }
        }
        _ => {}
    }
}

/// 从卖家节点取报价。返回 `(数值, 币种)`；币种仅在价格文本里带符号时给出。
/// 优先 `price.cardPrice.price`（Ozon 卡价，弹层实际展示价），再退到其它常见路径。
fn seller_price(seller: &Value) -> Option<(f64, String)> {
    let price_node = seller.get("price").unwrap_or(seller);
    let candidates = [
        price_node.get("cardPrice").and_then(|c| c.get("price")),
        price_node.get("cardPrice"),
        price_node.get("price"),
        price_node.get("finalPrice"),
        price_node.get("priceText"),
        seller.get("cardPrice").and_then(|c| c.get("price")),
        seller.get("priceText"),
        seller.get("price"),
    ];
    for c in candidates.into_iter().flatten() {
        if let Some((n, cur)) = money_value(c) {
            return Some((n, cur));
        }
    }
    None
}

fn money_value(v: &Value) -> Option<(f64, String)> {
    match v {
        Value::Number(n) => n.as_f64().filter(|x| *x > 0.0).map(|x| (x, String::new())),
        Value::String(s) => {
            parse_money(s).map(|n| (n, detect_currency_text(s).unwrap_or_default()))
        }
        Value::Object(_) => seller_price(v),
        _ => None,
    }
}

/// 发货时效分类：递归找 `iconKey` / `icon` / `iconName` 字段。
/// `iconOrderPlane`（✈ 境外/跨境直邮）→ CrossBorder；`iconOrderCar`（本地仓/次日达）→ Local。
fn detect_delivery_scope(seller: &Value) -> DeliveryScope {
    let mut icon = String::new();
    collect_icon_keys(seller, &mut icon, 0);
    if icon.is_empty() {
        return DeliveryScope::Unknown;
    }
    let lk = icon.to_lowercase();
    if lk.contains("plane") || lk.contains("air") || lk.contains("planeorder") {
        DeliveryScope::CrossBorder
    } else if lk.contains("car") || lk.contains("truck") || lk.contains("local") {
        DeliveryScope::Local
    } else {
        DeliveryScope::Unknown
    }
}

fn collect_icon_keys(v: &Value, out: &mut String, depth: usize) {
    if !out.is_empty() || depth > 6 {
        return;
    }
    match v {
        Value::Object(m) => {
            for (k, val) in m {
                let lk = k.to_lowercase();
                if matches!(lk.as_str(), "iconkey" | "icon" | "iconname" | "icontype") {
                    if let Some(s) = val.as_str() {
                        let sl = s.to_lowercase();
                        if sl.contains("plane") || sl.contains("car") || sl.contains("truck") {
                            *out = s.to_string();
                            return;
                        }
                    }
                }
            }
            for val in m.values() {
                collect_icon_keys(val, out, depth + 1);
                if !out.is_empty() {
                    return;
                }
            }
        }
        Value::Array(arr) => {
            for item in arr {
                collect_icon_keys(item, out, depth + 1);
                if !out.is_empty() {
                    return;
                }
            }
        }
        _ => {}
    }
}

/// 交货日期文案（弹层 `advantages[].contentRs.headRs[].content`），仅用于排查与展示。
fn collect_delivery_text(seller: &Value) -> String {
    let mut parts: Vec<String> = Vec::new();
    fn walk(v: &Value, parts: &mut Vec<String>, depth: usize) {
        if depth > 6 || parts.len() >= 4 {
            return;
        }
        match v {
            Value::Object(m) => {
                if m.contains_key("headRs") || m.contains_key("content") {
                    if let Some(s) = m.get("content").and_then(|x| x.as_str()) {
                        let t = s.trim();
                        if !t.is_empty() && parts.len() < 4 && !parts.iter().any(|p| p == t) {
                            parts.push(t.chars().take(60).collect());
                        }
                    }
                }
                for val in m.values() {
                    walk(val, parts, depth + 1);
                }
            }
            Value::Array(arr) => {
                for item in arr {
                    walk(item, parts, depth + 1);
                }
            }
            _ => {}
        }
    }
    walk(seller, &mut parts, 0);
    parts.join(" / ").chars().take(120).collect()
}

// ————— composer 商业字段解析的私有辅助（与 JS 探针 money/detectCurrency 同口径）—————

/// widgetStates 的值通常是字符串化 JSON；兼容已解析的对象。
fn parse_state_value(raw: &Value) -> Option<Value> {
    match raw {
        Value::String(s) => serde_json::from_str::<Value>(s).ok(),
        Value::Object(_) => Some(raw.clone()),
        _ => None,
    }
}

/// webBestSeller：{"textRs":[{"content":"Есть дешевле или быстрее"},...,{"content":"от 534 ₽"}],"count":"290"}
/// count 可能是字符串或数字；最低价取 textRs 里第一个含数字的 content。
fn parse_best_seller(state: &Value, out: &mut ComposerCommercial) {
    if let Some(c) = state.get("count") {
        let digits: String = match c {
            Value::String(s) => s.chars().filter(|ch| ch.is_ascii_digit()).collect(),
            Value::Number(n) => n.to_string(),
            _ => String::new(),
        };
        if let Ok(n) = digits.parse::<i64>() {
            out.follow_count = n;
        }
    }
    if let Some(texts) = state.get("textRs").and_then(|t| t.as_array()) {
        for item in texts {
            let content = item
                .get("content")
                .and_then(|c| c.as_str())
                .map(|s| s.to_string())
                .or_else(|| item.as_str().map(|s| s.to_string()));
            let Some(text) = content else { continue };
            if !text.chars().any(|c| c.is_ascii_digit()) {
                continue;
            }
            if let Some(price) = parse_money_text(&text) {
                out.follow_min_price = Some(price);
                out.follow_currency = detect_currency_text(&text).unwrap_or_default();
                break;
            }
        }
    }
}

/// webPrice：{"isAvailable":true,"cardPrice":"1 242 ₽","price":"1 381 ₽"}
/// cardPrice（Ozon 卡/合作银行价）→ 绿价；price（其他银行价/常规挂牌价）→ 黑价。
fn parse_web_price(state: &Value, out: &mut ComposerCommercial) {
    if let Some(s) = state.get("cardPrice").and_then(|x| x.as_str()) {
        out.green_price = parse_money_text(s);
        if out.price_currency.is_empty() {
            out.price_currency = detect_currency_text(s).unwrap_or_default();
        }
    }
    if let Some(s) = state.get("price").and_then(|x| x.as_str()) {
        out.black_price = parse_money_text(s);
        if out.price_currency.is_empty() {
            out.price_currency = detect_currency_text(s).unwrap_or_default();
        }
    }
}

/// 从 "от 534 ₽" / "1 242 ₽" / "12,97 ¥" 取数值。
/// 与 JS 探针 money() 同口径：千分位空格剔除；逗号后仅 1-2 位视作小数分隔符，否则视作千分位。
fn parse_money_text(s: &str) -> Option<f64> {
    let s = s.replace('\u{00a0}', " ");
    let start = s.find(|c: char| c.is_ascii_digit())?;
    let tail: String = s[start..]
        .chars()
        .take_while(|c| c.is_ascii_digit() || c.is_whitespace() || *c == ',' || *c == '.')
        .collect();
    let mut raw: String = tail.chars().filter(|c| !c.is_whitespace()).collect();
    if raw.is_empty() {
        return None;
    }
    // 逗号规则与 JS 一致：仅当结尾是 ",d" 或 ",dd" 时按小数处理。
    let comma_decimal = {
        let re = regex::Regex::new(r",\d{1,2}$").unwrap();
        re.is_match(&raw)
    };
    if comma_decimal {
        raw = raw.replacen(',', ".", 1);
        // 其余逗号（理论上不会再有）按千分位剔除
        raw = raw.replace(',', "");
    } else {
        raw = raw.replace(',', "");
    }
    let n: f64 = raw.parse().ok()?;
    if n.is_finite() && n > 0.0 {
        Some(n)
    } else {
        None
    }
}

/// 币种探测（符号 → ISO 代码），与 JS detectCurrency 同口径；识别不出返回 None。
fn detect_currency_text(s: &str) -> Option<String> {
    let up = s.to_uppercase();
    if up.contains('₽') || up.contains("RUB") || up.contains("RUR") || up.contains("РУБ") {
        return Some("RUB".to_string());
    }
    if up.contains('₸') || up.contains("KZT") {
        return Some("KZT".to_string());
    }
    if up.contains('¥') || up.contains("CNY") || up.contains("RMB") {
        return Some("CNY".to_string());
    }
    if up.contains('$') || up.contains("USD") {
        return Some("USD".to_string());
    }
    if up.contains('€') || up.contains("EUR") {
        return Some("EUR".to_string());
    }
    None
}
