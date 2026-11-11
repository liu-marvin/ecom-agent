//! AI 增强层：`enable_ai=true` 时才执行。
//!
//! 每个信号是独立的可插拔实现，返回 `Some(拒因)` 表示一票否决，
//! 返回 `None` 表示能力缺失 / 调用失败 / 未启用，直接跳过，绝不中断采集。
//! 商品指纹包含是 AI 模式下的必要条件；其余信号只做否决，不加权、不打分。
//!
//! 信号按成本升序执行：本地锚点 → 指纹（LLM 翻译结果按商品缓存）→
//! LLM 直判 → 嵌入余弦 → 视觉双图。前面否决即短路，省后续调用。
//!
//! 感知哈希 / 多模态嵌入 / 构图粗筛是实验性桩（需 `image` crate 解码或外部
//! 向量服务），`source.relevance.ai_signals.experimental=true` 才挂载，默认关闭。

use std::sync::Arc;

use async_trait::async_trait;
use serde_json::Value;

use crate::ai::AiModule;
use crate::ai::provider::{ChatMessage, ChatRequest, TextProvider, VisionProvider, VisionRequest};
use crate::domain::relevance::{RejectReason, RelevanceConfig, RelevanceContext};
use crate::source_collector::SourceProduct;

use super::relevance_text as text;

/// 指纹缓存条目：同一 Ozon 商品的全部候选共享一次 LLM 翻译与关键词抽取。
struct FingerprintEntry {
    key: String,
    keywords: Vec<String>,
}

/// AI 运行期依赖。构造失败或配置缺失时调用方传 `None`，整层自动降级。
pub struct AiRuntime {
    pub module: Arc<AiModule>,
    fingerprint_cache: tokio::sync::Mutex<Option<FingerprintEntry>>,
}

impl AiRuntime {
    /// 从运行期配置装配。文本通道无凭证（或未配置）时返回 `None`，不抛错。
    ///
    /// 文本通道是整个 AI 层的前置：没有凭证时指纹、直判、嵌入三路信号必然全部失败，
    /// 此时必须让上层走「AI 未就绪」告警并退回基础规则，而不是伪装成 AI 已生效。
    pub async fn load() -> Option<Self> {
        let module = AiModule::load().await;
        if !module.config().text.has_api_key() {
            log::warn!("[相关性] 文本通道未配置 API Key，AI 信号整体降级");
            return None;
        }
        Some(AiRuntime {
            module: Arc::new(module),
            fingerprint_cache: tokio::sync::Mutex::new(None),
        })
    }

    /// 取商品指纹关键词。标题已是中文时本地抽取（零调用）；
    /// 否则 LLM 翻译 + 抽取，结果按商品缓存，同商品多候选只调一次。
    async fn fingerprint_keywords(&self, ctx: &RelevanceContext) -> Option<Vec<String>> {
        let full = ctx.full_text();
        if has_han(&full) {
            let kws = text::fingerprint_keywords(&full);
            return if kws.is_empty() { None } else { Some(kws) };
        }
        let key = full.clone();
        {
            let cache = self.fingerprint_cache.lock().await;
            if let Some(entry) = cache.as_ref() {
                if entry.key == key {
                    return Some(entry.keywords.clone());
                }
            }
        }
        let provider = self.module.text();
        let system = "你是电商商品比对助手。把外文商品信息翻译成中文，并抽取能唯一标识该商品的关键词（品类词、品牌、型号、核心规格），不要营销词。";
        let user = format!(
            "商品信息：{}\n只输出 JSON：{{\"title_zh\": \"...\", \"keywords\": [\"关键词1\", \"...\"]}}，keywords 最多 8 个，每个 2-6 字。",
            truncate(&full, 600)
        );
        let parsed = chat_json(&provider, &system, &user).await?;
        let mut kws: Vec<String> = parsed
            .get("keywords")
            .and_then(|v| v.as_array())
            .map(|a| {
                a.iter()
                    .filter_map(|x| x.as_str())
                    .map(|s| s.trim().to_lowercase())
                    .filter(|s| s.chars().count() >= 2)
                    .collect()
            })
            .unwrap_or_default();
        kws.sort();
        kws.dedup();
        if kws.is_empty() {
            return None;
        }
        let mut cache = self.fingerprint_cache.lock().await;
        *cache = Some(FingerprintEntry {
            key,
            keywords: kws.clone(),
        });
        Some(kws)
    }
}

/// 信号的输入快照。避免每个信号各自去读 DB / 重组文本 / 重复读配置。
pub struct AiInput<'a> {
    pub ctx: &'a RelevanceContext,
    pub sp: &'a SourceProduct,
    pub source_text: String,
    pub runtime: &'a AiRuntime,
    pub cfg: &'a RelevanceConfig,
}

#[async_trait]
pub trait AiSignal: Send + Sync {
    fn name(&self) -> &'static str;
    async fn check(&self, input: &AiInput<'_>) -> Option<RejectReason>;
}

/// AI 层入口：任一信号否决即返回拒因；全部不可用返回 `None`（保留基础层结论）。
pub async fn refine(
    runtime: Option<&AiRuntime>,
    ctx: &RelevanceContext,
    sp: &SourceProduct,
    source_text: &str,
    cfg: &RelevanceConfig,
) -> Option<RejectReason> {
    let runtime = runtime?;
    let input = AiInput {
        ctx,
        sp,
        source_text: source_text.to_string(),
        runtime,
        cfg,
    };
    for signal in signals(cfg) {
        let name = signal.name();
        if let Some(reason) = signal.check(&input).await {
            log::info!("[相关性][AI] 信号 {} 否决：{}", name, reason.as_str());
            return Some(reason);
        }
    }
    None
}

/// 按配置装配信号。成本升序：锚点（本地）→ 指纹 → 直判 → 嵌入 → 视觉。
fn signals(cfg: &RelevanceConfig) -> Vec<Box<dyn AiSignal>> {
    let mut list: Vec<Box<dyn AiSignal>> = Vec::new();
    if cfg.ai_signals.anchor {
        list.push(Box::new(AnchorSignal));
    }
    if cfg.ai_signals.fingerprint {
        list.push(Box::new(FingerprintSignal));
    }
    if cfg.ai_signals.llm_direct {
        list.push(Box::new(LlmDirectSignal));
    }
    if cfg.ai_signals.embedding {
        list.push(Box::new(EmbeddingSignal));
    }
    if cfg.ai_signals.vision {
        list.push(Box::new(VisionSignal));
    }
    if cfg.ai_signals.experimental {
        // 实验性信号：挂载桩以便日志可见「已启用但未生效」，实际判定恒 None。
        list.push(Box::new(PhashStub));
        list.push(Box::new(MultimodalEmbeddingStub));
        list.push(Box::new(CompositionStub));
    }
    list
}

// ---------------------------------------------------------------------------
// 信号实现
// ---------------------------------------------------------------------------

/// 锚点交集（本地，零调用）：AI 模式比基础层更严——
/// 两侧都有显著数字锚点却零交集、且归一化文本重合度极低时否决。
struct AnchorSignal;

#[async_trait]
impl AiSignal for AnchorSignal {
    fn name(&self) -> &'static str {
        "anchor"
    }

    async fn check(&self, input: &AiInput<'_>) -> Option<RejectReason> {
        let ozon_anchors = text::numeric_anchors(&input.ctx.full_text());
        let src_anchors = text::numeric_anchors(&input.source_text);
        if ozon_anchors.is_empty() || src_anchors.is_empty() {
            return None;
        }
        if text::anchor_coverage(&ozon_anchors, &src_anchors) > 0.0 {
            return None;
        }
        let dice = text::dice(
            &text::bigrams(&input.ctx.full_text()),
            &text::bigrams(&input.source_text),
        );
        if dice < 0.2 {
            Some(RejectReason::AnchorMismatch)
        } else {
            None
        }
    }
}

/// 商品指纹包含（AI 模式必要条件）：Ozon 标题译中文 → 抽关键词 →
/// 任一关键词被货源标题包含即相关；一个都不包含则否决。抽取失败降级放行。
struct FingerprintSignal;

#[async_trait]
impl AiSignal for FingerprintSignal {
    fn name(&self) -> &'static str {
        "fingerprint"
    }

    async fn check(&self, input: &AiInput<'_>) -> Option<RejectReason> {
        let keywords = input.runtime.fingerprint_keywords(input.ctx).await?;
        if text::any_keyword_contained(&keywords, &input.source_text) {
            None
        } else {
            Some(RejectReason::FingerprintMiss)
        }
    }
}

/// 跨语言 LLM 直判：明确判「不同商品」才否决，same / unsure 都放行。
struct LlmDirectSignal;

#[async_trait]
impl AiSignal for LlmDirectSignal {
    fn name(&self) -> &'static str {
        "llm_direct"
    }

    async fn check(&self, input: &AiInput<'_>) -> Option<RejectReason> {
        let provider = input.runtime.module.text();
        let system = "你是电商选品助手，判断两个商品是否为同一款商品（同款或同型号的不同卖家）。注意营销词堆砌，看品类、型号、核心规格。";
        let user = format!(
            "商品A（Ozon，可能是俄文）：{}\n商品B（1688/拼多多货源，中文）：{}\n只输出 JSON：{{\"verdict\": \"same\" 或 \"different\" 或 \"unsure\", \"reason\": \"一句话\"}}",
            truncate(&input.ctx.full_text(), 400),
            truncate(&input.source_text, 400)
        );
        let parsed = chat_json(&provider, &system, &user).await?;
        match parsed.get("verdict").and_then(|v| v.as_str()) {
            Some("different") => Some(RejectReason::AiDirectReject),
            _ => None,
        }
    }
}

/// 多语嵌入余弦：低于阈值否决。嵌入模型与 chat 模型不同，
/// 需在 `source.relevance.embedding_model` 配置且网关支持 `/embeddings`。
struct EmbeddingSignal;

#[async_trait]
impl AiSignal for EmbeddingSignal {
    fn name(&self) -> &'static str {
        "embedding"
    }

    async fn check(&self, input: &AiInput<'_>) -> Option<RejectReason> {
        let provider = input.runtime.module.text();
        let model = crate::config::relevance_embedding_model();
        let payload = serde_json::json!({
            "model": model,
            "input": [
                truncate(&input.ctx.full_text(), 500),
                truncate(&input.source_text, 500),
            ],
        });
        let resp = provider.embeddings(payload).await.ok()?;
        let a = embedding_at(&resp, 0)?;
        let b = embedding_at(&resp, 1)?;
        let sim = cosine(&a, &b);
        if sim < input.cfg.embedding_min_cosine {
            log::info!("[相关性][AI] embedding 余弦 {:.3} 低于阈值", sim);
            Some(RejectReason::EmbeddingTooLow)
        } else {
            None
        }
    }
}

/// 视觉 LLM 双图判定：Ozon 主图 vs 货源主图，明确判「不同款」才否决。
/// 依赖 `ai.vision` 段配置真多模态供应商且 `ai.flags.vision_enabled=true`；
/// DeepSeek 等无视觉能力的配置会被 provider 侧拒绝，这里按降级处理。
struct VisionSignal;

#[async_trait]
impl AiSignal for VisionSignal {
    fn name(&self) -> &'static str {
        "vision"
    }

    async fn check(&self, input: &AiInput<'_>) -> Option<RejectReason> {
        if !input.runtime.module.flags().vision_enabled {
            return None;
        }
        let ozon_img = input.ctx.images.first()?;
        let src_img: &str = {
            let s = input.sp.image.trim();
            if s.is_empty() {
                input.sp.images.first().map(|x| x.as_str())?
            } else {
                s
            }
        };
        if ozon_img.is_empty() {
            return None;
        }
        let vision = input.runtime.module.vision();
        let mut req = VisionRequest::new(
            "图1 是 Ozon 商品主图，图2 是货源商品主图。判断是否为同款商品（同款不同拍摄角度算 same）。只输出 JSON：{\"verdict\": \"same\" 或 \"different\" 或 \"unsure\"}",
            vec![ozon_img.to_string(), src_img.to_string()],
        );
        req.system = Some("你是商品图片比对助手。".to_string());
        let resp = vision.analyze(req).await.ok()?;
        let parsed = parse_json_object(&resp.content)?;
        match parsed.get("verdict").and_then(|v| v.as_str()) {
            Some("different") => Some(RejectReason::VisionMismatch),
            _ => None,
        }
    }
}

// ---------------------------------------------------------------------------
// 实验性信号桩（默认不挂载）
// ---------------------------------------------------------------------------

/// 感知哈希快筛：需 `image` crate 解码（Ozon CDN 返回 webp 还需转码），
/// 且只对「同图换水印」有效、同款不同拍摄无效，暂不启用。
struct PhashStub;

#[async_trait]
impl AiSignal for PhashStub {
    fn name(&self) -> &'static str {
        "phash(实验桩)"
    }
    async fn check(&self, _input: &AiInput<'_>) -> Option<RejectReason> {
        None
    }
}

/// 多模态嵌入（CLIP 类）：需外部向量服务，暂不启用。
struct MultimodalEmbeddingStub;

#[async_trait]
impl AiSignal for MultimodalEmbeddingStub {
    fn name(&self) -> &'static str {
        "multimodal_embedding(实验桩)"
    }
    async fn check(&self, _input: &AiInput<'_>) -> Option<RejectReason> {
        None
    }
}

/// 构图粗筛（主体占比 / 白底比例 / 主色分布）：需图像解码，暂不启用。
struct CompositionStub;

#[async_trait]
impl AiSignal for CompositionStub {
    fn name(&self) -> &'static str {
        "composition(实验桩)"
    }
    async fn check(&self, _input: &AiInput<'_>) -> Option<RejectReason> {
        None
    }
}

// ---------------------------------------------------------------------------
// 工具函数（纯函数，单测覆盖）
// ---------------------------------------------------------------------------

/// 是否含汉字。
pub fn has_han(text: &str) -> bool {
    text.chars().any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c))
}

/// 截断到 `max` 字符，避免超长描述撑爆 prompt。
fn truncate(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    text.chars().take(max).collect()
}

/// 从模型输出解析 JSON 对象。容忍 ```json 围栏与前后杂文。
pub fn parse_json_object(content: &str) -> Option<Value> {
    let trimmed = content.trim();
    let body = trimmed
        .strip_prefix("```json")
        .or_else(|| trimmed.strip_prefix("```"))
        .map(|s| s.trim())
        .unwrap_or(trimmed);
    // 直接解析失败时，截取首个 { 到末个 } 再试（模型偶尔在 JSON 前后加说明文字）。
    if let Ok(v) = serde_json::from_str::<Value>(body) {
        if v.is_object() {
            return Some(v);
        }
    }
    let start = body.find('{')?;
    let end = body.rfind('}')?;
    let slice = &body[start..=end];
    let v = serde_json::from_str::<Value>(slice).ok()?;
    v.is_object().then_some(v)
}

/// 发一次要求 JSON 输出的 chat completion 并解析。
async fn chat_json(
    provider: &crate::ai::provider::OpenAiCompatProvider,
    system: &str,
    user: &str,
) -> Option<Value> {
    let req = ChatRequest::new(vec![ChatMessage::system(system), ChatMessage::user(user)])
        .with_temperature(0.1)
        .with_json_object(true);
    let resp = provider.complete(req).await.ok()?;
    parse_json_object(&resp.content)
}

/// 取 `/embeddings` 响应中第 `idx` 个输入的向量。
pub fn embedding_at(resp: &Value, idx: usize) -> Option<Vec<f64>> {
    resp.get("data")?
        .get(idx)?
        .get("embedding")?
        .as_array()?
        .iter()
        .map(|v| v.as_f64())
        .collect()
}

/// 余弦相似度。任一向量长度为 0 返回 0（未知不等于相似）。
pub fn cosine(a: &[f64], b: &[f64]) -> f64 {
    if a.is_empty() || b.is_empty() || a.len() != b.len() {
        return 0.0;
    }
    let mut dot = 0.0;
    let mut na = 0.0;
    let mut nb = 0.0;
    for (x, y) in a.iter().zip(b.iter()) {
        dot += x * y;
        na += x * x;
        nb += y * y;
    }
    if na <= 0.0 || nb <= 0.0 {
        return 0.0;
    }
    dot / (na.sqrt() * nb.sqrt())
}
