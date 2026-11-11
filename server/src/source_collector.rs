//! 独立货源采集模块（G2 / P1 / P2-2）。
//!
//! 1688 货源采集：走
//! 「下载 Ozon 主图 → 1688 图片搜同款 → 进详情页 → evaluate 探针抽真实采购价/运费/尺寸/重量
//! → 回写 `collected_products` + `product_sources`」的链路。Phase 2 起同源走 Electron 驱动。
//!
//! 设计要点：
//! - 1688 真实 DOM 与预期可能有出入，所有抽取字段走 `page.evaluate` 探针，并在 Rust 侧用
//!   `SourceProduct::from_detail_json` 解析（复用 `collectors::parse_volume` / `parse_grams`），
//!   解析函数可独立单测。
//! - 多货源平台扩展点：以 `platform` 字段分流；本期实现 `1688`，`pdd` 仅留桩（返回错误）。
use crate::collectors;
use crate::domain::source::SourceSku;
use anyhow::Result;
use serde_json::Value;
use std::collections::HashMap;
use url::form_urlencoded;

/// 货源商品（统一 1688/PDD 等多平台）。取代旧 `Raw1688Source` 用于「图片搜同款」链路。
/// 字段对齐文档 §3.2：`freight_price` / `weight_kg` / `length_cm` / `width_cm` / `height_cm` / `platform`。
/// 增量字段：`moq`（Minimum Order Quantity，起批数量/起订量）。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SourceProduct {
    pub platform: String,
    pub product_name: String,
    pub spec: String,
    pub image: String,
    pub description: String,
    /// 详情页全部商品图片（最多 15 张），用于 Ozon 上架多图；`image` 为其中首图。
    pub images: Vec<String>,
    pub monthly_sales: i64,
    pub price: f64,
    pub stock: i64,
    pub moq: i64,
    pub link: String,
    pub freight_price: f64,
    pub weight_kg: f64,
    pub length_cm: f64,
    pub width_cm: f64,
    pub height_cm: f64,
    /// 发货时间，如 "48小时发货"、"7天发货"、"当天发货"
    pub shipping_time: String,
    /// SKU/规格参考图，用于 AI 生成差异化图片。
    pub reference_images: Vec<String>,
    /// 每个 SKU 的具体价格与起批数（从 1688 详情页 SKU 表格抽取）。
    /// 空数组表示页面未解析到 SKU 明细；非空时 `price`/`moq` 取其中的最低价/最小起批。
    pub skus: Vec<SourceSku>,
}

/// 1688 详情页探针：抽取标题/主图/采购价/月销/库存/运费/重量/尺寸的原始文本，
/// 交给 `SourceProduct::from_detail_json` 解析。选择器以「多候选 + 正文正则兜底」方式动态确认，
/// 真实 DOM 与预期不符时自动降级（返回空串，由 Rust 侧判缺）。
/// 修复：支持1688新前端结构（.price-comp、.sold-count、.module-od-shipping-services等）
pub const EXTRACT_DETAIL_JS: &str = include_str!("../shared/js/extract_detail.js");

/// 1688 图搜结果页「是否跳登录页」探针（参考插件文档 §11 登录态判定）。
/// 命中登录页（URL 含 login/passport，或存在登录表单）即视为未登录态。
pub const CHECK_1688_LOGIN_JS: &str = include_str!("../shared/js/check_1688_login.js");

/// 1688 图片搜同款结果卡片解析（air.1688.com / s.1688.com 兼容）。
/// 先按「卡片容器」再取「容器内链接」；若容器选择器全部失效（1688 前端改版常见），
/// 兜底扫描页面中所有商品详情链接（去重），避免「页面明明有结果却报无同款」。
/// 返回 `{ count, firstHref, noResult, bodyTextLength, title, url }`：
/// - count：解析到的结果卡片数；
/// - firstHref：首条详情链接；
/// - noResult：页面文案明确提示「无同款」（仅当命中无结果关键词时为 true）；
/// - bodyTextLength / title / url：可观测上下文。
pub const PARSE_RESULT_JS: &str = include_str!("../shared/js/parse_result.js");

impl SourceProduct {
    /// 将详情页探针返回的 JSON 解析为 `SourceProduct`。
    /// 缺失字段一律按「未取到」处理（重量/尺寸为 0，由回写侧决定是否写 NULL）；
    /// 运费「包邮」记为 0（属于真实值）。复用 `collectors` 的中文文案解析器。
    pub fn from_detail_json(v: &Value) -> SourceProduct {
        let s = |k: &str| -> String { v.get(k).and_then(|x| x.as_str()).unwrap_or("").to_string() };
        let price = parse_price(&s("price_text"));
        let monthly_sales = parse_int(&s("monthly_sales_text"));
        let stock = parse_int(&s("stock_text"));
        let moq = parse_moq(&s("moq_text"));
        let freight_price = parse_freight(&s("freight_text"));

        // 重量/尺寸走与 Ozon 同源的解析器（克→kg / 切分前三段）；
        // 1688 文案常见「kg」，在 parse_grams（排除 kg，返回克）失败时回退 kg_capture（返回千克）。
        let weight_kg = collectors::parse_grams(&s("weight_text"))
            .map(|g| g / 1000.0)
            .or_else(|| collectors::kg_capture(&s("weight_text")))
            .unwrap_or(0.0);
        let dims = collectors::parse_volume(&s("dims_text"));
        let length_cm = dims.first().copied().unwrap_or(0.0);
        let width_cm = dims.get(1).copied().unwrap_or(0.0);
        let height_cm = dims.get(2).copied().unwrap_or(0.0);

        // 解析 SKU/规格参考图
        let reference_images: Vec<String> = v
            .get("reference_images")
            .and_then(|x| x.as_array())
            .map(|a| {
                a.iter()
                    .filter_map(|x| x.as_str().map(|s| normalize_image_url(s)))
                    .filter(|s| !s.is_empty())
                    .collect()
            })
            .unwrap_or_default();

        // 解析详情页全部商品图片（最多 15 张，去重、补齐协议相对、过滤空串）
        let images: Vec<String> = v
            .get("images")
            .and_then(|x| x.as_array())
            .map(|a| {
                a.iter()
                    .filter_map(|x| x.as_str().map(|s| normalize_image_url(s)))
                    .filter(|s| !s.is_empty())
                    .collect()
            })
            .unwrap_or_default();

        // 解析 SKU 明细（每个规格的具体价格/起批数）。
        // 探针返回 `skus: [{ spec, price, moq }]`；price/moq 优先用数值，缺失时回退文本解析。
        let skus: Vec<SourceSku> = v
            .get("skus")
            .and_then(|x| x.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|item| {
                        let spec = item
                            .get("spec")
                            .and_then(|x| x.as_str())
                            .unwrap_or("")
                            .trim()
                            .to_string();
                        let price = item
                            .get("price")
                            .and_then(|p| p.as_f64())
                            .or_else(|| {
                                item.get("price_text")
                                    .and_then(|t| t.as_str())
                                    .map(|t| parse_price(t))
                            })
                            .unwrap_or(0.0);
                        let moq = item
                            .get("moq")
                            .and_then(|m| m.as_i64())
                            .or_else(|| {
                                item.get("moq_text")
                                    .and_then(|t| t.as_str())
                                    .map(|t| parse_moq(t))
                            })
                            .unwrap_or(moq);
                        if spec.is_empty() || price <= 0.0 {
                            return None;
                        }
                        Some(SourceSku { spec, price, moq })
                    })
                    .collect()
            })
            .unwrap_or_default();

        // SKU 明细非空时，以最低采购价 / 最小起批数回填聚合字段，供利润核算使用
        // （与「采购价取最便宜规格」口径一致）；单价格抽取失败时也能借此补值。
        let (price, moq) = if skus.is_empty() {
            (price, moq)
        } else {
            let min_price = skus.iter().map(|s| s.price).fold(f64::INFINITY, f64::min);
            let min_moq = skus
                .iter()
                .map(|s| s.moq)
                .filter(|m| *m > 0)
                .min()
                .unwrap_or(moq);
            (min_price, min_moq)
        };

        SourceProduct {
            platform: "1688".to_string(),
            product_name: s("spec"),
            spec: s("spec"),
            image: normalize_image_url(&s("image")),
            description: s("description"),
            images,
            monthly_sales,
            price,
            stock,
            moq,
            link: s("link"),
            freight_price,
            weight_kg,
            length_cm,
            width_cm,
            height_cm,
            shipping_time: s("shipping_time_text"),
            reference_images,
            skus,
        }
    }
}

/// 规范化图片 URL：补齐协议相对URL、trim，保留空值表示未取到。
fn normalize_image_url(url: &str) -> String {
    let u = url.trim();
    if u.is_empty() {
        return String::new();
    }
    if u.starts_with("//") {
        return format!("https:{}", u);
    }
    u.to_string()
}

/// 单商品找货源结果：消除原 `Option<SourceProduct>` 把一切抹平为 None 的盲区。
/// 定义在 source_collector.rs 并 `pub` 给 lib.rs 引用（共享知识约定）。
///
/// 当前仅保留「URL 直接传图（imageAddress）」链路，所有上传相关变体已删除。
#[derive(Debug, Clone, PartialEq)]
pub enum SourceFindResult {
    /// 商品无主图 URL（Ozon item.image 为空）——无需搜索。对应 B-1。
    NoMainImage,
    /// 1688 跳登录页 / 未登录态（缺 a1688_cookie 或 token 失效）。对应 B-4。
    Ali1688NotLoggedIn,
    /// 图搜 0 结果——正常结束，无同款。应计入「无同款」指标，不误判异常。对应 B-5。
    ImageSearchNoResult,
    /// 详情页结构变更导致抽取失败。含选择器缺口描述。对应 B-6。
    DetailExtractFailed { reason: String },
    /// 成功找到货源（含真实采购价/运费/尺寸/重量）。
    Found(SourceProduct),
    /// 防御性/扩展：导航或脚本异常（CDP 超时、JS 抛错、网络中断）。对应集成健壮性 B-8。
    PageError(String),
}

impl SourceFindResult {
    /// 不带平台的状态标签，如 `[页面异常]`。
    ///
    /// 平台信息由调用方提供：1688 与拼多多共用这套结果枚举，把平台写死在枚举里
    /// 会让拼多多的失败在日志里显示成 `[1688][...]`（历史 bug）。
    pub fn status_tag(&self) -> &'static str {
        match self {
            SourceFindResult::NoMainImage => "[无主图]",
            SourceFindResult::Ali1688NotLoggedIn => "[未登录]",
            SourceFindResult::ImageSearchNoResult => "[图搜无同款]",
            SourceFindResult::DetailExtractFailed { .. } => "[详情抽取失败]",
            SourceFindResult::Found(_) => "[已找到]",
            SourceFindResult::PageError(_) => "[页面异常]",
        }
    }

    /// 带平台前缀的日志标签，如 `[拼多多][页面异常]`。
    pub fn log_prefix_with(&self, platform: &str) -> String {
        format!("[{}]{}", platform, self.status_tag())
    }

    /// 1688 通道的日志前缀（历史默认，供 1688 专属调用点与既有测试使用）。
    pub fn log_prefix(&self) -> String {
        self.log_prefix_with("1688")
    }

    /// 是否应计入「无同款（正常）」指标（仅 ImageSearchNoResult）。
    pub fn is_normal_no_match(&self) -> bool {
        *self == SourceFindResult::ImageSearchNoResult
    }
}

/// 纯函数：由页面探测结果映射 `SourceFindResult`（浏览器无关，可单测，B-4/B-5/B-6）。
///
/// 入参为「已解析的页面事实」，与 `search_and_extract_by_url` 的实时 DOM 探测解耦，
/// 便于无凭据单测直接覆盖各分支。
/// 1688 反爬验证页的标题特征。命中时该页不是商品详情，不能作为货源。
fn is_captcha_title(title: &str) -> bool {
    title.to_ascii_lowercase().contains("captcha")
}

pub fn classify_image_search(
    is_login: bool,
    count: u64,
    no_result: bool,
    top_href: &str,
    extract: Result<SourceProduct, String>,
) -> SourceFindResult {
    if is_login {
        return SourceFindResult::Ali1688NotLoggedIn;
    }
    if count == 0 || no_result || top_href.is_empty() {
        return SourceFindResult::ImageSearchNoResult;
    }
    match extract {
        Ok(sp) => {
            // 反爬页与空主图记录都会写进 product_sources 变成一条脏货源，
            // 前端只能显示占位方块。这里在入库前拦下，反爬页记为可重采的通道异常。
            if is_captcha_title(&sp.product_name) {
                SourceFindResult::PageError(
                    "1688 反爬验证页：请刷新 1688 cookie 后重跑任务".to_string(),
                )
            } else if sp.image.trim().is_empty() {
                SourceFindResult::DetailExtractFailed {
                    reason: "详情页未提取到商品主图".to_string(),
                }
            } else {
                SourceFindResult::Found(sp)
            }
        }
        Err(reason) => SourceFindResult::DetailExtractFailed { reason },
    }
}

/// 1688 图片搜索结果页一次探测的事实（与 DOM 解耦，可单测）。
#[derive(Debug, Clone, Default)]
pub struct ImageSearchProbe {
    pub count: u64,
    pub first_href: String,
    pub first_few_hrefs: Vec<String>,
    pub no_result: bool,
    pub guest: bool,
    pub body_text_length: usize,
    pub title: String,
    pub url: String,
    pub sample_classes: Vec<String>,
    pub stage: String,
    /// 结果页卡片图片，按详情链接索引。详情页主图抽取失败时用作兜底，
    /// 避免「结果页明明有图、详情页撞反爬」导致货源记录 image 为空。
    pub image_by_href: HashMap<String, String>,
}

pub fn parse_image_search_probe(v: &Value) -> ImageSearchProbe {
    let first_few_hrefs: Vec<String> = v
        .get("firstFewHrefs")
        .and_then(|x| x.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|x| x.as_str().map(|s| s.to_string()))
                .collect()
        })
        .unwrap_or_default();
    let sample_classes: Vec<String> = v
        .get("sampleClasses")
        .and_then(|x| x.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|x| x.as_str().map(|s| s.to_string()))
                .collect()
        })
        .unwrap_or_default();
    let mut image_by_href: HashMap<String, String> = HashMap::new();
    if let Some(obj) = v.get("imageByHref").and_then(|x| x.as_object()) {
        for (href, val) in obj {
            if let Some(raw) = val.as_str() {
                let url = normalize_image_url(raw);
                if !url.is_empty() {
                    image_by_href.insert(href.clone(), url);
                }
            }
        }
    }
    ImageSearchProbe {
        count: v.get("count").and_then(|x| x.as_u64()).unwrap_or(0),
        first_href: v
            .get("firstHref")
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .to_string(),
        first_few_hrefs,
        no_result: v.get("noResult").and_then(|x| x.as_bool()).unwrap_or(false),
        guest: v.get("guest").and_then(|x| x.as_bool()).unwrap_or(false),
        body_text_length: v
            .get("bodyTextLength")
            .and_then(|x| x.as_u64())
            .unwrap_or(0) as usize,
        title: v
            .get("title")
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .to_string(),
        url: v
            .get("url")
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .to_string(),
        sample_classes,
        stage: v
            .get("stage")
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .to_string(),
        image_by_href,
    }
}

/// 构建 1688 图片搜索页 URL（air.1688.com 图片搜同款入口）。
///
/// - 必填：`imageAddress` = 对 Ozon 主图 URL 整体做 percent-encode。
/// - 可选（本轮均不传，后续如需 1688 上传接口返回的标识再补）：
///   `imageId` / `imageIdList` / `historyId`。三者为空时直接从主图 URL 进入图片搜索页。
pub fn build_1688_image_search_url(
    main_image_url: &str,
    image_id: Option<&str>,
    image_id_list: Option<&str>,
    history_id: Option<&str>,
) -> String {
    let encoded_address: String =
        form_urlencoded::byte_serialize(main_image_url.as_bytes()).collect();
    let mut url = String::from(
        "https://air.1688.com/kapp/1688-search/pc-image-search/?spm=a26352.13672862.imagesearch.upload&tab=imageSearch&sortType=normal",
    );
    url.push_str("&imageAddress=");
    url.push_str(&encoded_address);
    if let Some(v) = image_id {
        if !v.is_empty() {
            let e = form_urlencoded::byte_serialize(v.as_bytes()).collect::<String>();
            url.push_str("&imageId=");
            url.push_str(&e);
        }
    }
    if let Some(v) = image_id_list {
        if !v.is_empty() {
            let e = form_urlencoded::byte_serialize(v.as_bytes()).collect::<String>();
            url.push_str("&imageIdList=");
            url.push_str(&e);
        }
    }
    if let Some(v) = history_id {
        if !v.is_empty() {
            let e = form_urlencoded::byte_serialize(v.as_bytes()).collect::<String>();
            url.push_str("&historyId=");
            url.push_str(&e);
        }
    }
    url
}

/// 规整 1688 链接：补全协议/域名（detail.1688.com / offer 详情）。
pub fn normalize_1688_url(link: &str) -> String {
    if link.starts_with("//") {
        format!("https:{}", link)
    } else if link.starts_with('/') {
        format!("https://www.1688.com{}", link)
    } else {
        link.to_string()
    }
}

/// 从混有货币符号/千分位/单位的文本提取第一个合法价格。
/// 1688 页面常返回整段促销文本（如"新人价¥16.00起首件预估到手价¥17.00¥51.30..."），
/// 需要只取第一个完整价格值，而非把所有数字拼接。
fn parse_price(s: &str) -> f64 {
    // 使用正则提取第一个 ¥X.XX 或 ￥X.XX 模式
    let re = regex::Regex::new(r"[¥￥]\s*([\d,]+(?:\.\d{1,2})?)").ok();
    if let Some(re) = re {
        if let Some(caps) = re.captures(s) {
            if let Some(m) = caps.get(1) {
                let digits = m.as_str();
                return parse_num(digits);
            }
        }
    }
    // 如果正则失败，回退到简单解析
    parse_num(s)
}

/// 从文本提取整数（月销/库存等）。
fn parse_int(s: &str) -> i64 {
    parse_num(s).round() as i64
}

/// 运费解析：「包邮」→ 0（真实值）；否则取「运费」关键字后的第一个数字。
/// 1688 页面常返回"上海送至广东东莞承诺48小时发货运费¥3起"，
/// 需要只取"运费"后面的数字（3），而非把"48小时"的48也拼接进来。
fn parse_freight(s: &str) -> f64 {
    if s.contains("包邮") {
        return 0.0;
    }
    // 优先匹配"运费"关键字后的第一个数字
    if let Some(pos) = s.find("运费") {
        if let Some(rest) = s.get(pos + "运费".len()..) {
            // 跳过货币符号和空格
            let rest =
                rest.trim_start_matches(|c: char| c == '¥' || c == '￥' || c.is_whitespace());
            let digits: String = rest
                .chars()
                .take_while(|c| c.is_ascii_digit() || *c == '.')
                .collect();
            if !digits.is_empty() {
                return digits.parse::<f64>().unwrap_or(0.0);
            }
        }
    }
    parse_num(s)
}

/// 起批数量（MOQ）解析：识别「起批数量 / 起订量 / 最小起订量 / 件起批 / MOQ / beginAmount」等文案，
/// 并提取其后的第一个整数。若文案中不含 MOQ 关键字，则视为未取到，返回 0。
fn parse_moq(s: &str) -> i64 {
    if s.is_empty() {
        return 0;
    }
    // 扩展关键字列表，包括 JSON key beginAmount
    let has_keyword = s.contains("起批")
        || s.contains("起订")
        || s.contains("最小起订")
        || s.contains("件起批")
        || s.to_lowercase().contains("moq")
        || s.to_lowercase().contains("beginamount");
    if !has_keyword {
        return 0;
    }
    // 提取关键字后的第一个数字
    let lower = s.to_lowercase();
    for keyword in &["起批", "起订", "最小起订", "件起批", "moq", "beginamount"] {
        if let Some(pos) = lower.find(keyword) {
            let rest = &s[pos + keyword.len()..];
            // 跳过引号、冒号、等号、空格
            let rest = rest.trim_start_matches(|c: char| {
                c == '"' || c == '\'' || c == ':' || c == '=' || c.is_whitespace()
            });
            let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
            if !digits.is_empty() {
                return digits.parse::<i64>().unwrap_or(0);
            }
        }
    }
    parse_num(s).round() as i64
}

/// 提取首个数值：去除货币符号/空格/单位，正确处理千分位与小数点的歧义。
/// 规则：若同时存在 `.` 和 `,`，以最后一个 `.` 为小数点，其余 `,` 视为千分位去掉；
/// 若仅含 `,`，逗号后段长度为 3 视为千分位，否则视为小数点。
fn parse_num(s: &str) -> f64 {
    let digits: String = s
        .chars()
        .filter(|c| c.is_ascii_digit() || *c == '.' || *c == ',')
        .collect();
    if digits.is_empty() {
        return 0.0;
    }
    if digits.contains('.') {
        let last_dot = digits.rfind('.').unwrap();
        let int_part = digits[..last_dot].replace(',', "");
        let frac: String = digits[last_dot + 1..]
            .split(',')
            .next()
            .unwrap_or("")
            .to_string();
        let n = format!("{}.{}", int_part, frac);
        n.parse().unwrap_or(0.0)
    } else if digits.contains(',') {
        let last_comma = digits.rfind(',').unwrap();
        let int_part = digits[..last_comma].replace(',', "");
        let frac = &digits[last_comma + 1..];
        if frac.len() == 3 {
            format!("{}{}", int_part, frac).parse().unwrap_or(0.0)
        } else {
            format!("{}.{}", int_part, frac).parse().unwrap_or(0.0)
        }
    } else {
        digits.parse().unwrap_or(0.0)
    }
}

#[cfg(test)]
#[path = "tests_source_collector.rs"]
mod tests_source_collector;
