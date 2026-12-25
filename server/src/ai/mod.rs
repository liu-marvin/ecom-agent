//! AI 模块（P1：抽象收敛）。
//!
//! 三层抽象的 L1 + L2 地基：
//!
//! ```text
//! L3 UseCase   application/*_service.rs      业务编排
//! L2 Capability ai/capability/*              重试 / 并发闸 / 埋点        ← P3 已落地
//!               ai/prompt/*                  prompt 治理                ← P2 已落地
//! L1 Provider   ai/provider/*                协议 / 鉴权 / 传输          ← P1 已落地
//! ```
//!
//! [`AiModule`] 是本模块的装配根：
//! - 持有**进程级单例** `reqwest::Client`（连接池全局复用，替代 P1 前 6 处裸建 client）；
//! - 三路并发闸（text / vision / image）统一取自
//!   [`capability::concurrency`]，与 provider 实际 `acquire` 的是**同一批**信号量
//!   （P1 曾出现「AiModule 建了闸、provider 却没门」的空转，P3 已闭合）；
//! - 首次装配时触发 prompt 启动自检，并把 `prompt_overrides` 表载入覆盖层（收口项 A）；
//! - 直接实现既有 [`AiPort`] 契约，使 4 个业务服务零改动即切换到新 provider。
pub mod capability;
pub mod config;
pub mod error;
pub mod prompt;
pub mod provider;

use std::collections::HashMap;
use std::sync::{Arc, OnceLock};

use async_trait::async_trait;
use serde_json::{json, Value};
use tokio::sync::Semaphore;

use crate::adapter_port::ai_port::{
    AiError as PortError, AiPort, ImageEditRequest as PortImageEditRequest, TextOptimizeRequest,
};

pub use config::{
    is_llm_enabled_live, AiConfig, AiFlags, Capability, ProviderConfig, LLM_DISABLED_MESSAGE,
};
pub use error::{AiError, AiResult};
pub use provider::{
    ImageEditRequest, ImageGenRequest, ImageProvider, OpenAiCompatProvider, OpenAiImageProvider,
    OpenAiVisionProvider, TextProvider, VisionProvider, VisionRequest, VisionResponse,
};

/// 图片生成默认尺寸（与已删除的 `OpenAiAdapter::edit_image` 逐字对齐）。
const DEFAULT_IMAGE_SIZE: &str = "1024x1024";

/// 按 provider + field 选择默认 system 提示，保持 P1 前两套适配器的文案差异。
///
/// P2 起默认 system 统一收敛到 [`crate::ai::prompt`] 的内置集
/// （`ID_TITLE_OPTIMIZE` / `ID_TITLE_OPTIMIZE_DEEPSEEK` / `ID_DESCRIPTION_GENERATE`），
/// 单一真相源，不再在 `ai/mod.rs` 内联两份近乎相同的长串。
/// P5 起 `field="description"` 走简介生成 system（纯俄文富文本），
/// 避免把标题优化 JSON 提示发给描述入口。
fn default_text_system_prompt(provider: &str, field: &str) -> String {
    let id = crate::ai::prompt::default_text_prompt_id(provider, field);
    crate::ai::prompt::registry()
        .get(id)
        .map(|p| p.system.clone())
        .expect("内置默认文本 prompt 缺失（启动自检应已拦截：缺失则进程无法启动）")
}

/// 渲染文本优化入口的 user 信封（**P3 收口项 B**）。
///
/// P3 前这里是一句硬编码的 `format!`，导致 registry 只是 system 侧的真相源。
/// 现在模板落在 [`crate::ai::prompt::builtin::USER_TEXT_OPTIMIZE_ENVELOPE`]，
/// 本函数只负责把 `TextOptimizeRequest` 的三个字段喂进去。
///
/// 渲染失败（理论上只可能是有人删了模板变量）时回落到原 `format!`——
/// 信封是传输格式，绝不能因为 prompt 配置问题让整个文本能力不可用。
fn render_text_envelope(prompt_id: &str, req: &TextOptimizeRequest) -> String {
    use crate::ai::prompt::{VAR_CONTEXT, VAR_FIELD, VAR_ORIGINAL};

    let context_text = req.context.to_string();
    let vars: HashMap<&str, &str> = HashMap::from([
        (VAR_FIELD, req.field.as_str()),
        (VAR_ORIGINAL, req.original.as_str()),
        (VAR_CONTEXT, context_text.as_str()),
    ]);
    crate::ai::prompt::registry()
        .render(prompt_id, &vars)
        .unwrap_or_else(|e| {
            log::warn!(
                "[AI] user 信封渲染失败，回落内联格式 | prompt_id={} err={}",
                prompt_id,
                e
            );
            format!(
                "字段：{}\n原始内容：{}\n上下文：{}",
                req.field, req.original, context_text
            )
        })
}

/// 取当前埋点上下文并补齐空缺字段（P3 可观测）。
///
/// 见 [`merge_call_context`] 的合并规则。
fn current_call_context(field: &str, prompt_id: Option<&str>) -> capability::CallContext {
    merge_call_context(capability::current_context(), field, prompt_id)
}

/// 合并埋点上下文：**L3 已设置的字段优先，本函数只填空缺**。
///
/// 为什么不能直接覆盖：`review_summary_service` 这类调用方会显式声明自己的
/// `prompt_id`；若在这里无条件写成默认标题 prompt，日志里 7 个入口会全部
/// 显示成 `ozon.title.optimize.v1`，可观测性等于没做。
///
/// 反过来，未设置上下文的调用方（如旧路由 `/api/llm/optimize`）也不能没有
/// `field` / `prompt_id`——所以这里补默认值，而不是留空。
fn merge_call_context(
    existing: Option<capability::CallContext>,
    field: &str,
    prompt_id: Option<&str>,
) -> capability::CallContext {
    let mut ctx = existing.unwrap_or_default();
    if ctx.field.is_empty() {
        ctx.field = field.to_string();
    }
    if ctx.prompt_id.is_none() {
        ctx.prompt_id = prompt_id.map(|id| id.to_string());
    }
    ctx
}

static SHARED_CLIENT: OnceLock<reqwest::Client> = OnceLock::new();

/// 取（并在首次调用时初始化）进程级共享 HTTP client。
///
/// client 不设全局超时：各路超时按 `ProviderConfig::timeout_secs` 逐请求下发，
/// 避免「三路共用一个超时」的错配。
///
/// P3 起并发闸不再由本函数持有——闸门的唯一真相源是
/// [`capability::concurrency`]，[`AiModule`] 与 provider 从同一处取，
/// 杜绝「两套信号量各限各的」。
fn shared_client() -> &'static reqwest::Client {
    SHARED_CLIENT.get_or_init(|| {
        crate::egress::direct_builder()
            .pool_max_idle_per_host(8)
            .build()
            .unwrap_or_else(|e| {
                log::warn!("[AI] 共享 reqwest::Client 构建失败，回落默认配置: {}", e);
                crate::egress::direct_client()
            })
    })
}

/// 进程级单例 HTTP client。
///
/// 全仓 AI 相关的 HTTP 调用都应经由此处取 client，禁止再 `reqwest::Client::new()`。
pub fn http_client() -> reqwest::Client {
    shared_client().clone()
}

/// AI 模块装配根。
///
/// 轻量值类型：`reqwest::Client` 与 `Arc<Semaphore>` 均为共享句柄，
/// 每请求构造一个 `AiModule` 的开销可忽略（不会新建连接池、不会新建信号量）。
pub struct AiModule {
    client: reqwest::Client,
    config: AiConfig,
    text_limit: Arc<Semaphore>,
    vision_limit: Arc<Semaphore>,
    image_limit: Arc<Semaphore>,
}

impl AiModule {
    /// 由三路配置装配（复用进程级单例 client 与并发闸）。
    pub fn new(config: AiConfig) -> Self {
        // 启动自检落点：首次装配时触发 prompt registry 自检（缺失 required prompt 即 panic），
        // 保证「代码引用的 prompt 一定存在」在进程早期而非用户点击时才暴露。
        let _registry = crate::ai::prompt::registry();

        // P3 收口项 A：把 `prompt_overrides` 表载入覆盖层。
        // 进程内最多真正执行一次；无 tokio 运行时（同步单测）时自动跳过；
        // 读库失败时保持内置 prompt 生效——热更通道故障绝不能让 AI 能力整体不可用。
        crate::ai::prompt::spawn_overrides_load();

        // 初始化熔断器（进程级单例，幂等）：首次装配的配置生效。
        capability::init_circuit_breaker(config.circuit_breaker);

        // P3：三路闸门按当前配置定容（幂等：已建过的通道保持原容量）。
        let (text_limit, vision_limit, image_limit) = capability::install_limits(&config);
        Self {
            client: shared_client().clone(),
            text_limit,
            vision_limit,
            image_limit,
            config,
        }
    }

    /// 由 `app_config` 表异步装配（新形态 `ai` 段优先，回退存量 `llm` / `image_provider`）。
    pub async fn load() -> Self {
        Self::new(AiConfig::load().await)
    }

    /// 由**单个旧版配置段**装配（`app_config` 的 `llm` / `image_provider`）。
    ///
    /// 这是 P1 收敛 6 处散点 client 的统一入口：调用方保持原有的
    /// 「取出单段配置」写法，但底层不再各自 `Client::new()`。
    pub fn from_legacy_section(section: &Value) -> Self {
        Self::new(AiConfig::from_legacy_section(section))
    }

    /// 由旧版单段配置产出满足既有 [`AiPort`] 契约的实例。
    ///
    /// 取代 P1 前的 `adapter_port::factory::build_ai`（该函数现委托到本方法）。
    pub fn port_from_legacy(section: &Value) -> Arc<dyn AiPort> {
        Arc::new(Self::from_legacy_section(section))
    }

    /// 进程级单例 HTTP client。
    pub fn client(&self) -> &reqwest::Client {
        &self.client
    }

    /// 三路配置。
    pub fn config(&self) -> &AiConfig {
        &self.config
    }

    /// 能力开关。
    pub fn flags(&self) -> &AiFlags {
        &self.config.flags
    }

    async fn is_llm_enabled(&self) -> bool {
        if !self.config.flags.llm_enabled {
            return false;
        }
        config::is_llm_enabled_live().await
    }

    fn llm_override(&self) -> Option<bool> {
        if self.config.flags.llm_enabled {
            None
        } else {
            Some(false)
        }
    }

    /// 文本 provider（`ai.text`）。
    pub fn text(&self) -> OpenAiCompatProvider {
        OpenAiCompatProvider::new(self.client.clone(), self.config.text.clone())
            .with_llm_enabled_override(self.llm_override())
    }

    /// 视觉 provider（`ai.vision`）。
    pub fn vision(&self) -> OpenAiVisionProvider {
        OpenAiVisionProvider::new(
            OpenAiCompatProvider::new(self.client.clone(), self.config.vision.clone())
                .with_llm_enabled_override(self.llm_override()),
        )
    }

    /// 图像 provider（`ai.image`）。
    pub fn image(&self) -> OpenAiImageProvider {
        OpenAiImageProvider::new(OpenAiCompatProvider::new(
            self.client.clone(),
            self.config.image.clone(),
        ))
    }

    /// 文本路并发闸（P3 接入限流）。
    pub fn text_limit(&self) -> Arc<Semaphore> {
        self.text_limit.clone()
    }

    /// 视觉路并发闸（P3 接入限流）。
    pub fn vision_limit(&self) -> Arc<Semaphore> {
        self.vision_limit.clone()
    }

    /// 图像路并发闸（P3 接入限流）。
    pub fn image_limit(&self) -> Arc<Semaphore> {
        self.image_limit.clone()
    }

    /// 按能力取并发闸。
    pub fn limit_for(&self, cap: Capability) -> Arc<Semaphore> {
        match cap {
            Capability::Text => self.text_limit(),
            Capability::Vision => self.vision_limit(),
            Capability::Image => self.image_limit(),
        }
    }
}

/// 兼容适配：让 [`AiModule`] 直接满足既有 [`AiPort`] 契约。
///
/// P1 保留 `AiPort` trait 作为 L3 业务服务的稳定边界，但把**实现**整体换到新
/// provider 上——全仓由此只剩一份 AI HTTP 实现。
///
/// prompt 组装暂留于此（属 L2 职责），P2 将迁入 `ai/capability/text.rs`。
#[async_trait]
impl AiPort for AiModule {
    async fn optimize_text(&self, req: TextOptimizeRequest) -> Result<String, PortError> {
        if !self.is_llm_enabled().await {
            return Err(AiError::Disabled(config::LLM_DISABLED_MESSAGE.to_string()).into());
        }
        let cfg = &self.config.text;
        let start = std::time::Instant::now();

        // 默认 prompt 与信封模板取自同一条 registry 记录（P3 收口项 B）。
        // P5：按 `req.field` 分发——`description` 走简介生成，其余走标题优化。
        let prompt_id = crate::ai::prompt::default_text_prompt_id(&cfg.provider, &req.field);
        let system = req
            .system
            .clone()
            .unwrap_or_else(|| default_text_system_prompt(&cfg.provider, &req.field));
        let user = render_text_envelope(prompt_id, &req);
        let payload = json!({
            "model": cfg.model,
            "messages": [
                {"role": "system", "content": system},
                {"role": "user", "content": user}
            ],
            "temperature": 0.7
        });

        let text_provider = self.text();
        log::info!(
            "[AI] optimize_text 请求开始 | provider={} model={} endpoint={} field={} user_len={}",
            cfg.provider,
            cfg.model,
            cfg.endpoint("/chat/completions"),
            req.field,
            user.chars().count()
        );

        // P3 可观测：把业务字段补进 task-local 上下文，L2 埋点据此填
        // `field` / `prompt_id` / `trace_id`。已有上下文（L3 显式设置）优先。
        let ctx = current_call_context(&req.field, Some(prompt_id));

        let data = match capability::with_call_context(ctx, text_provider.chat_completions(payload))
            .await
        {
            Ok(v) => v,
            Err(e) => {
                log::warn!(
                    "[AI] optimize_text 失败 | model={} 耗时{}ms err={}",
                    cfg.model,
                    start.elapsed().as_millis(),
                    e
                );
                return Err(e.into());
            }
        };

        log::info!(
            "[AI] optimize_text 成功 | model={} 耗时{}ms",
            cfg.model,
            start.elapsed().as_millis()
        );
        provider::extract_message_content(&data).map_err(PortError::from)
    }

    async fn edit_image(&self, req: PortImageEditRequest) -> Result<Vec<String>, PortError> {
        // P4：`mode` / `image_urls` / `reference_image_urls` 三字段真正生效——
        // 有图走 `images/edits`（multipart），无图回落 `images/generations`
        // （即 P1–P3 的既有路径，纯文生图调用方行为逐字不变）。
        // provider 不支持图片生成（如 DeepSeek）时，由 OpenAiImageProvider 内部
        // 用与改造前逐字一致的文案拒绝。
        let image_provider = self.image();
        let request = ImageEditRequest {
            mode: req.mode,
            prompt: req.prompt,
            image_urls: req.image_urls,
            reference_image_urls: req.reference_image_urls,
            count: req.count,
            size: DEFAULT_IMAGE_SIZE.to_string(),
        };

        // 与 optimize_text 同款：只补空缺，不覆盖 L3 已设置的上下文。
        // 通用图片入口无专属 prompt（卖点图链路有自己的 prompt_id），故传 None。
        let ctx = current_call_context("image", None);

        let urls = capability::with_call_context(ctx, image_provider.edit(request))
            .await
            .map_err(PortError::from)?;

        // 行为等价：改造前 `OpenAiAdapter::edit_image` 在无图时返回 NoImage。
        if urls.is_empty() {
            return Err(PortError::NoImage);
        }
        Ok(urls)
    }
}

#[cfg(test)]
mod tests_ai;
