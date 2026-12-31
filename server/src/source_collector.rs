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
use std::collections::{HashMap, HashSet};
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
    /// 聚合字段仅供预览；核价必须重新按规格绑定单件价格和库存。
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

/// SKU 级次级/配件/耗材词：命中表示该 SKU 是配件而非主商品（如打印机的打印纸）。
/// 与 `relevance_text::CONSUMABLE_WORDS` 刻意隔离——后者用于否决「整个货源」，
/// 若在此复用会把「以纸为主商品」的货源误杀。这里只用于「在多个 SKU 中选主规格」。
const SKU_SECONDARY_WORDS: &[&str] = &[
    "打印纸",
    "纸卷",
    "热敏纸",
    "标签纸",
    "复印纸",
    "折叠纸",
    "A4纸",
    "打印胶片",
    "相纸",
    "墨盒",
    "墨水",
    "墨粉",
    "碳粉",
    "硒鼓",
    "碳带",
    "色带",
    "墨带",
    "电源线",
    "充电线",
    "数据线",
    "充电头",
    "适配器",
    "电池",
    "赠品",
    "配件包",
    "说明书",
    "收纳袋",
    "保护套",
    "包装盒",
    "单独拍",
    "需另购",
    "不含",
    "仅配件",
    "加购",
    "补拍",
];

/// 从多个 SKU 中挑出「主商品规格」候选索引，避免用配件/耗材（如打印纸）的低价
/// 冒充整机采购价导致利润虚高。取价由调用方在候选集合内计算（当前为平均值）。
///
/// 策略（规则层即时生效，普通采集与 AI 采集的规则基线共用）：
/// 1. 排除 spec 命中 `SKU_SECONDARY_WORDS` 的次级 SKU（配件/耗材/赠品/补拍链接等）；
/// 2. **价格横向对比**：主价可能是"新人价 ¥1"这类引流价，不能当基准；应在 SKU 之间
///    比较，把明显低于中位数的 SKU（如滤芯套装里 ¥3/¥8.5/¥12 的单个配件）判为配件剔除，
///    用 ¥31~¥49 的主套装价核算。仅剩 ≤2 个候选时不做（无法判断，避免误伤）；
/// 3. 剩余主规格全部参与取价（多机型 F11D/F12D 取平均）；
/// 4. 全部候选被判次级（货源本身卖耗材）或全被价格过滤 → 保护性回退，避免选空。
///
/// 返回 `None` 表示无 SKU，由调用方沿用原聚合价。
pub(crate) fn primary_sku_candidates(skus: &[SourceSku]) -> Option<Vec<usize>> {
    if skus.is_empty() {
        return None;
    }
    let is_secondary = |spec: &str| {
        let lower = spec.to_lowercase();
        SKU_SECONDARY_WORDS.iter().any(|w| lower.contains(w))
    };
    let mut candidates: Vec<usize> = (0..skus.len())
        .filter(|&i| !is_secondary(&skus[i].spec))
        .collect();
    // 全体次级 → 该货源本身就是卖耗材，回退到全体（保护，不误伤）。
    if candidates.is_empty() {
        candidates = (0..skus.len()).collect();
    }

    // 价格横向对比：以中位数为基准，剔除"明显低价"的配件 SKU。
    // 主价不能用（可能是新人价/定金），只能在 SKU 之间比。≤2 个候选时跳过（无法判断）。
    if candidates.len() >= 3 {
        const LOW_OUTLIER_RATIO: f64 = 0.5; // 低于中位数一半 → 视为配件
        let mut prices: Vec<f64> = candidates.iter().map(|&i| skus[i].price).collect();
        prices.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        let median = if prices.len() % 2 == 1 {
            prices[prices.len() / 2]
        } else {
            (prices[prices.len() / 2 - 1] + prices[prices.len() / 2]) / 2.0
        };
        if median > 0.0 {
            let kept: Vec<usize> = candidates
                .iter()
                .copied()
                .filter(|&i| skus[i].price >= median * LOW_OUTLIER_RATIO)
                .collect();
            // 只有过滤后还留有主商品（至少1个）才采纳，避免把套装全剔空。
            if !kept.is_empty() && kept.len() < candidates.len() {
                log::info!(
                    "[货源] SKU 价格横向对比剔除低价配件 {} 个（中位数 ¥{:.2}，保留主规格 {} 个）",
                    candidates.len() - kept.len(),
                    median,
                    kept.len()
                );
                candidates = kept;
            }
        }
    }
    Some(candidates)
}

impl SourceProduct {
    /// 将详情页探针返回的 JSON 解析为 `SourceProduct`。
    /// 缺失字段一律按「未取到」处理（重量/尺寸为 0，由回写侧决定是否写 NULL）；
    /// 运费「包邮」记为 0（属于真实值）。复用 `collectors` 的中文文案解析器。
    pub fn from_detail_json(v: &Value) -> SourceProduct {
        let s = |k: &str| -> String { v.get(k).and_then(|x| x.as_str()).unwrap_or("").to_string() };
        let price_text = s("price_text");
        let conditional = v["debug"]["freight_missing"] == true
            || v["debug"]["conditional_price"] == true || ["新人", "首单", "券后", "补贴价", "限时价", "拿样价", "样品价", "会员价", "老客价", "活动价"]
            .iter().any(|word| price_text.contains(word));
        let price = if conditional
            || price_text.matches(['¥', '￥']).count() > 1
            || price_text.contains(['~', '～', '–', '-', '至', '起'])
            || v["ambiguous_price"] == true
        {
            0.0
        } else {
            parse_price(&price_text)
        };
        let monthly_sales = parse_int(&s("monthly_sales_text"));
        let stock_text = s("stock_text");
        let stock = if ["无货", "缺货", "售罄", "库存不足"]
            .iter()
            .any(|v| stock_text.contains(v))
        {
            0
        } else {
            parse_int(&stock_text)
        };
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
        let mut skus: Vec<SourceSku> = v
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
                        let numeric = item.get("moq").and_then(Value::as_i64).unwrap_or_default();
                        let written = item.get("moq_text").and_then(Value::as_str).map(parse_moq).unwrap_or_default();
                        let moq = numeric.max(written).max(parse_moq(&spec)).max(moq);
                        let stock = if conditional { Some(0) } else { item.get("stock").and_then(Value::as_i64) };
                        if spec.is_empty() || price <= 0.0 {
                            return None;
                        }
                        Some(SourceSku {
                            spec,
                            price,
                            moq,
                            stock,
                            selected: false,
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();

        // 过滤明显量级失真的脏 SKU（如整数单价与库存数字无缝拼接成百万级假价）
        let raw_sku_count = skus.len();
        let mut filtered_out = 0usize;
        skus.retain(|item| {
            let ok = is_plausible_sku_price(item.price, price);
            if !ok {
                filtered_out += 1;
            }
            ok
        });
        if filtered_out > 0 {
            log::warn!(
                "[1688解析] 主价=¥{:.2}，已剔除 {}/{} 条量级异常脏 SKU（疑似价格与库存拼接）",
                price,
                filtered_out,
                raw_sku_count
            );
        }

        // SKU 明细非空时，均价仅供采集预览，严禁直接进入利润核算。
        // 旧实现取全体最低价，会把打印机货源里的「打印纸 ¥26.10」当成整机采购价导致利润虚高；
        // 现排除配件/耗材后，对全部主规格 SKU（如 F11D/F12D）取平均，避免单一异常报价拉低成本。
        let (price, moq) = if skus.is_empty() {
            let had_rows = v["skus"].as_array().is_some_and(|a| !a.is_empty());
            (price, if had_rows { 0 } else { moq })
        } else {
            let candidates = primary_sku_candidates(&skus).unwrap_or_default();
            let sum: f64 = candidates.iter().map(|&i| skus[i].price).sum();
            let avg_price = if candidates.is_empty() {
                price
            } else {
                sum / candidates.len() as f64
            };
            let min_moq = skus
                .iter()
                .map(|s| s.moq)
                .filter(|m| *m > 0)
                .min()
                .unwrap_or(moq);
            // 参与平均的主规格全部打标，便于前端/核价追溯成本来源。
            for &i in &candidates {
                if let Some(sku) = skus.get_mut(i) {
                    sku.selected = true;
                }
            }
            // 不能把其它规格的单件门槛借给起批数未知的行。
            let effective = if moq == 0 && skus.iter().any(|s| s.moq == 0) {
                0
            } else {
                moq.max(min_moq)
            };
            (avg_price, effective)
        };

        SourceProduct {
            platform: "1688".to_string(),
            product_name: s("spec"),
            spec: s("spec"),
            image: normalize_image_url(&s("image")),
            description: [s("unit_attributes"), s("description")]
                .join("\n")
                .trim()
                .to_owned(),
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

/// 校验单个 SKU 价格相对主价格是否处于合理量级。
///
/// 精准拦截诸如主价 ¥145、但页面节点把库存数字拼接到价格后导致的百万级脏 SKU（如 ¥1,659,627）；
/// 同时保留「主价 ¥1 新人价 + ¥49 合法套装」与「主价 ¥18,000 + ¥22,000 真实高价设备」。
fn is_plausible_sku_price(sku_price: f64, main_price: f64) -> bool {
    if !sku_price.is_finite() || sku_price <= 0.0 {
        return false;
    }
    if main_price > 0.0 && sku_price >= 10_000.0 && sku_price > main_price * 20.0 {
        return false;
    }
    true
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
    /// O5：结果页卡片标题，按详情链接索引，供 `SourceGate::prescreen_card`
    /// 在**进详情页之前**做同源可比的粗预筛。缺失即放行，不臆造。
    pub card_title_by_href: HashMap<String, String>,
    /// O5：结果页卡片价格（人民币），同源索引。0 / 缺失表示未知，不参与价格判据。
    pub card_price_by_href: HashMap<String, f64>,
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
    let mut card_title_by_href: HashMap<String, String> = HashMap::new();
    if let Some(obj) = v.get("cardTitleByHref").and_then(|x| x.as_object()) {
        for (href, val) in obj {
            if let Some(s) = val.as_str() {
                let trimmed = s.trim();
                if !trimmed.is_empty() {
                    card_title_by_href.insert(href.clone(), trimmed.to_string());
                }
            }
        }
    }
    let mut card_price_by_href: HashMap<String, f64> = HashMap::new();
    if let Some(obj) = v.get("cardPriceByHref").and_then(|x| x.as_object()) {
        for (href, val) in obj {
            let price = val
                .as_f64()
                .or_else(|| val.as_str().and_then(|s| s.parse::<f64>().ok()));
            if let Some(p) = price.filter(|p| *p > 0.0) {
                card_price_by_href.insert(href.clone(), p);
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
        card_title_by_href,
        card_price_by_href,
    }
}

/// O5 去重键：优先按 offerId 折叠同一商品的不同 URL 形态（`?offerId=` /
/// `/offer/<id>.html` / 附加 `?spm=`）；取不到 offerId 时退回「去查询串 + 小写」
/// 的规范化 URL。`normalize_1688_url` 只补协议，不足以折叠查询串变体。
pub(crate) fn probe_href_key(link: &str) -> String {
    let normalized = normalize_1688_url(link);
    for marker in ["offerId=", "/offer/"] {
        if let Some(pos) = normalized.find(marker) {
            let digits: String = normalized[pos + marker.len()..]
                .chars()
                .take_while(|c| c.is_ascii_digit())
                .collect();
            if !digits.is_empty() {
                return format!("offer:{}", digits);
            }
        }
    }
    normalized
        .split('?')
        .next()
        .unwrap_or(&normalized)
        .to_ascii_lowercase()
}

/// O5：候选详情链接二次去重。JS 侧已按 href 字面去重，这里再按 offerId 折叠
/// 变体链接，避免同一商品占掉两个 6.5~9.5s 节流名额。保持原有相似度顺序。
pub fn dedupe_probe_hrefs(hrefs: &[String]) -> Vec<String> {
    let mut seen: HashSet<String> = HashSet::new();
    let mut kept = Vec::with_capacity(hrefs.len());
    for href in hrefs {
        let key = probe_href_key(href);
        if key.is_empty() {
            continue;
        }
        if seen.insert(key) {
            kept.push(href.clone());
        }
    }
    kept
}

/// 保留图搜顺序，穿插词搜；强型号/品牌命中优先，再按 offer 去重，最后才截断。
pub(crate) fn merge_candidates(base:&mut ImageSearchProbe, extra:ImageSearchProbe, anchor:&str) {
    base.card_title_by_href.extend(extra.card_title_by_href);
    base.card_price_by_href.extend(extra.card_price_by_href);
    base.image_by_href.extend(extra.image_by_href);
    let mut all=Vec::new();
    for i in 0..base.first_few_hrefs.len().max(extra.first_few_hrefs.len()) {
        all.extend(base.first_few_hrefs.get(i).cloned());
        all.extend(extra.first_few_hrefs.get(i).cloned());
    }
    all.sort_by_key(|url| !base.card_title_by_href.get(url).is_some_and(|title| title.to_ascii_lowercase().contains(anchor)));
    base.first_few_hrefs=dedupe_probe_hrefs(&all);
    base.count=base.first_few_hrefs.len() as u64;
    base.first_href=base.first_few_hrefs.first().cloned().unwrap_or_default();
    base.no_result=base.count==0;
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
    let Ok(re) = regex::Regex::new(
        r#"(?i)(?:([0-9]+)\s*(?:个|件|套|台|箱|只|双|包)?\s*(?:起批|起订|起定|起购|起售|起发)|(?:混批|起批|起订|起定|moq|beginamount|minorderquantity|minorder|startamount)(?:数量|量)?[\s"'：:=]*([0-9]+))"#,
    ) else {
        return 0;
    };
    re.captures_iter(&s.replace(',', ""))
        .filter_map(|c| c.get(1).or(c.get(2))?.as_str().parse::<i64>().ok())
        .max()
        .unwrap_or(0)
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
