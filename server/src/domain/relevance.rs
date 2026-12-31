//! 货源相关性判定的领域值对象。
//!
//! 只有二值结论：相关 / 不相关。不相关直接丢弃，不落库、不打分、不设中间态。
//! 规则实现在 `application/sourcing_service/relevance*.rs`，本文件只放数据形状与阈值。

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// 二值结论。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum RelevanceVerdict {
    Relevant,
    Irrelevant,
}

impl RelevanceVerdict {
    pub fn is_relevant(&self) -> bool {
        matches!(self, RelevanceVerdict::Relevant)
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            RelevanceVerdict::Relevant => "relevant",
            RelevanceVerdict::Irrelevant => "irrelevant",
        }
    }
}

/// 拒因。写日志与任务汇总用，不落库。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum RejectReason {
    /// 两侧都命中品类族但无交集。
    CategoryConflict,
    /// 货源是耗材/配件/周边，而 Ozon 商品不属该品类。
    ConsumableOrAccessory,
    WatchAccessory,
    ChildWatchConnectivity,
    /// 价格相差超过阈值（双向）。
    PriceMagnitude,
    /// 重量量级不符。
    WeightMagnitude,
    /// 尺寸量级不符。
    SizeMagnitude,
    /// 无任何数字锚点交集，且两侧都没有品类正证据。
    AnchorMismatch,
    /// AI 模式：指纹关键词未包含。
    FingerprintMiss,
    /// AI 模式：跨语言 LLM 直判为不同商品。
    AiDirectReject,
    /// AI 模式：多语嵌入余弦过低。
    EmbeddingTooLow,
    /// AI 模式：视觉 LLM 判为不同款。
    VisionMismatch,
}

impl RejectReason {
    pub fn as_str(&self) -> &'static str {
        match self {
            RejectReason::CategoryConflict => "品类冲突",
            RejectReason::ConsumableOrAccessory => "耗材配件",
            RejectReason::WatchAccessory => "整表误配手表配件",
            RejectReason::ChildWatchConnectivity => "儿童插卡表误配普通蓝牙表",
            RejectReason::PriceMagnitude => "价格量级",
            RejectReason::WeightMagnitude => "重量量级",
            RejectReason::SizeMagnitude => "尺寸量级",
            RejectReason::AnchorMismatch => "型号锚点",
            RejectReason::FingerprintMiss => "指纹未包含",
            RejectReason::AiDirectReject => "LLM直判",
            RejectReason::EmbeddingTooLow => "嵌入余弦",
            RejectReason::VisionMismatch => "视觉判定",
        }
    }
}

/// 单条货源的判定结果。
///
/// O1（2026-11-15）：`reasons` 只在**同源可比**时构成硬否决；`warnings` 记录
/// 「口径不可比」的软降权（整箱毛重 vs 单件净重、跨语言型号锚点），只留痕放行，
/// 不进 `verdict`。二值结论本身不变，下游 `is_rejected()` 无需改动。
#[derive(Debug, Clone, PartialEq)]
pub struct RelevanceOutcome {
    pub verdict: RelevanceVerdict,
    pub reasons: Vec<RejectReason>,
    pub warnings: Vec<RejectReason>,
}

impl RelevanceOutcome {
    pub fn relevant() -> Self {
        RelevanceOutcome {
            verdict: RelevanceVerdict::Relevant,
            reasons: Vec::new(),
            warnings: Vec::new(),
        }
    }

    pub fn reject(reason: RejectReason) -> Self {
        RelevanceOutcome {
            verdict: RelevanceVerdict::Irrelevant,
            reasons: vec![reason],
            warnings: Vec::new(),
        }
    }

    pub fn is_rejected(&self) -> bool {
        self.verdict == RelevanceVerdict::Irrelevant
    }

    pub fn has_warning(&self, r: RejectReason) -> bool {
        self.warnings.contains(&r)
    }

    pub fn reason_text(&self) -> String {
        self.reasons
            .iter()
            .map(|r| r.as_str())
            .collect::<Vec<_>>()
            .join("；")
    }
}

/// 阈值配置。数值落在 `app_config` 的 `source` 段，改动无需建表。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RelevanceConfig {
    pub enabled: bool,
    /// 价格双向倍数上限，默认 5。
    pub price_ratio_limit: f64,
    /// 重量双向倍数上限，默认 5。
    pub weight_ratio_limit: f64,
    /// 尺寸双向倍数上限，默认 5。
    pub size_ratio_limit: f64,
    /// AI 嵌入余弦下限，低于此值否决。
    pub embedding_min_cosine: f64,
    /// AI 信号开关（按位：见 `relevance_ai::SignalName`）。
    pub ai_signals: AiSignalFlags,
    /// 交叉否决门槛：需≥N 个高置信信号同时判"不同款"才否决，默认 1（单票否决）。
    /// 设为 1 即"任一有效 Hard 信号判不同款即否决"；失败/超时/unsure 不计票、也不抵消。
    /// clamp 到 [1,3]。
    pub ai_vote_reject_threshold: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AiSignalFlags {
    pub fingerprint: bool,
    pub llm_direct: bool,
    pub embedding: bool,
    pub anchor: bool,
    pub vision: bool,
    /// AI 语义选主 SKU（识别低价引流 SKU，用主商品价算利润）。AI 采集默认启用。
    /// 仅影响 enable_ai=true 的任务；普通采集始终走规则选价。
    pub sku_select: bool,
    /// 感知哈希 / 多模态嵌入 / 构图粗筛：需要图像解码或外部向量服务，默认关闭。
    pub experimental: bool,
}

impl Default for AiSignalFlags {
    fn default() -> Self {
        AiSignalFlags {
            // fingerprint 结构性误杀（俄文 LLM 抽词与货源用词对不上、中文 2-4 字滑窗形同虚设），
            // 已废弃；保留字段只为兼容旧配置，signals() 不再挂载它。
            fingerprint: false,
            llm_direct: true,
            embedding: true,
            anchor: true,
            vision: true,
            sku_select: true,
            experimental: false,
        }
    }
}

impl Default for RelevanceConfig {
    fn default() -> Self {
        RelevanceConfig {
            enabled: true,
            price_ratio_limit: 5.0,
            weight_ratio_limit: 5.0,
            size_ratio_limit: 5.0,
            embedding_min_cosine: 0.55,
            ai_signals: AiSignalFlags::default(),
            ai_vote_reject_threshold: 1,
        }
    }
}

/// Ozon 侧参与判定的上下文。由各链路组装，字段缺失按「未知」处理（跳过对应判据）。
#[derive(Debug, Clone, Default)]
pub struct RelevanceContext {
    pub title: String,
    pub category_name: String,
    pub brand: String,
    pub attributes: String,
    /// 商品售价，统一为人民币。0 表示未知。
    pub price_cny: f64,
    pub weight_kg: f64,
    pub length_cm: f64,
    pub width_cm: f64,
    pub height_cm: f64,
    /// Ozon 主图与附图 URL，供视觉信号使用。
    pub images: Vec<String>,
}

impl RelevanceContext {
    /// 从 `collected_products` 整行 JSON 组装（延迟补源 / 手工添加货源）。
    /// 采集价内部口径是卢布，按 `rate`（1₽ = rate ¥）折算为人民币。
    pub fn from_product_row(p: &Value, rate: f64) -> Self {
        let num = |keys: &[&str]| -> f64 {
            keys.iter()
                .find_map(|k| p.get(*k).and_then(|v| v.as_f64()))
                .unwrap_or(0.0)
        };
        let text = |keys: &[&str]| -> String {
            keys.iter()
                .find_map(|k| p.get(*k).and_then(|v| v.as_str()))
                .unwrap_or("")
                .to_string()
        };
        // 采集箱的刊登品牌可能被统一设为“无品牌”；跟卖核对仍以原商品面板品牌为准。
        let panel = p.get("maozi_panel_json").and_then(Value::as_str).and_then(|s| serde_json::from_str::<Value>(s).ok());
        let brand = panel.as_ref().unwrap_or(&p["maozi_panel_json"]).get("品牌")
            .and_then(Value::as_str)
            .filter(|s| !matches!(s.trim(), "" | "-" | "暂无数据" | "无品牌"))
            .map(str::to_owned)
            .unwrap_or_else(|| text(&["brand"]));
        let price_rub = num(&["price", "collection_price", "collect_price"]);
        RelevanceContext {
            title: text(&["title", "title_zh"]),
            category_name: text(&["category_name", "category"]),
            brand,
            attributes: text(&["characteristics", "attributes"]),
            price_cny: if rate > 0.0 { price_rub * rate } else { 0.0 },
            weight_kg: num(&["weight_kg"]),
            length_cm: num(&["length_cm"]),
            width_cm: num(&["width_cm"]),
            height_cm: num(&["height_cm"]),
            images: parse_images(p.get("images"))
                .into_iter()
                .chain(parse_images(p.get("image")))
                .collect(),
        }
    }

    /// 判定用的完整文本：标题 + 类目 + 品牌 + 属性。
    pub fn full_text(&self) -> String {
        [
            self.title.as_str(),
            self.category_name.as_str(),
            self.brand.as_str(),
            self.attributes.as_str(),
        ]
        .join(" ")
    }

    /// 精简文本：仅标题 + 类目 + 品牌，不含可能很长的 `attributes` JSON。
    /// 用于 LLM 跨语言同款直判——标题/类目/品牌已足够判品类，带上 attributes
    /// 只会拖慢调用且引入噪音。可空字段自动跳过。
    pub fn compact_text(&self) -> String {
        [
            self.title.as_str(),
            self.category_name.as_str(),
            self.brand.as_str(),
        ]
        .iter()
        .filter(|s| !s.trim().is_empty())
        .copied()
        .collect::<Vec<_>>()
        .join(" ")
    }
}

/// `images` 列既可能是 JSON 数组，也可能是序列化后的 JSON 字符串；单图列是纯字符串。
fn parse_images(v: Option<&Value>) -> Vec<String> {
    let Some(v) = v else {
        return Vec::new();
    };
    if let Some(arr) = v.as_array() {
        return arr
            .iter()
            .filter_map(|x| x.as_str().map(str::to_string))
            .filter(|s| !s.is_empty())
            .collect();
    }
    let Some(s) = v.as_str() else {
        return Vec::new();
    };
    match serde_json::from_str::<Vec<String>>(s) {
        Ok(list) => list.into_iter().filter(|x| !x.is_empty()).collect(),
        Err(_) => {
            if s.is_empty() {
                Vec::new()
            } else {
                vec![s.to_string()]
            }
        }
    }
}
