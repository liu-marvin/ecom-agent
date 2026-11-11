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
#[derive(Debug, Clone, PartialEq)]
pub struct RelevanceOutcome {
    pub verdict: RelevanceVerdict,
    pub reasons: Vec<RejectReason>,
}

impl RelevanceOutcome {
    pub fn relevant() -> Self {
        RelevanceOutcome {
            verdict: RelevanceVerdict::Relevant,
            reasons: Vec::new(),
        }
    }

    pub fn reject(reason: RejectReason) -> Self {
        RelevanceOutcome {
            verdict: RelevanceVerdict::Irrelevant,
            reasons: vec![reason],
        }
    }

    pub fn is_rejected(&self) -> bool {
        self.verdict == RelevanceVerdict::Irrelevant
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
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AiSignalFlags {
    pub fingerprint: bool,
    pub llm_direct: bool,
    pub embedding: bool,
    pub anchor: bool,
    pub vision: bool,
    /// 感知哈希 / 多模态嵌入 / 构图粗筛：需要图像解码或外部向量服务，默认关闭。
    pub experimental: bool,
}

impl Default for AiSignalFlags {
    fn default() -> Self {
        AiSignalFlags {
            fingerprint: true,
            llm_direct: true,
            embedding: true,
            anchor: true,
            vision: true,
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
        let price_rub = num(&["price", "collection_price", "collect_price"]);
        RelevanceContext {
            title: text(&["title", "title_zh"]),
            category_name: text(&["category_name", "category"]),
            brand: text(&["brand"]),
            attributes: text(&["characteristics", "attributes"]),
            price_cny: if rate > 0.0 { price_rub * rate } else { 0.0 },
            weight_kg: num(&["weight_kg"]),
            length_cm: num(&["length_cm"]),
            width_cm: num(&["width_cm"]),
            height_cm: num(&["height_cm"]),
            images: parse_images(p.get("images")).into_iter().chain(parse_images(p.get("image"))).collect(),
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
