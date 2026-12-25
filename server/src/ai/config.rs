//! AI 三路配置模型（设计 §2.3）。
//!
//! 文本 / 视觉 / 图像三条通道**各自独立配置**：DeepSeek 无视觉能力，与文本共用一套
//! provider 会导致语义不明的 400，因此必须分开。
//!
//! ```toml
//! [ai.text]
//! provider = "deepseek"
//! base_url = "https://api.deepseek.com/v1"
//! api_key_env = "DEEPSEEK_API_KEY"
//! model = "deepseek-chat"
//! timeout_secs = 60
//! max_concurrency = 8
//!
//! [ai.vision]
//! provider = "openai"
//! model = "gpt-4o"
//! timeout_secs = 90
//! max_concurrency = 4
//!
//! [ai.image]
//! provider = "openai"
//! model = "gpt-image-1"
//! timeout_secs = 120
//! max_concurrency = 2
//! retry = false            # 图片零重试，防重复计费
//! ```
//!
//! **向后兼容**：存量用户的配置只有单 provider 的 `llm` / `image_provider` 两段。
//! [`AiConfig::load`] 优先读新的 `ai` 三路段，缺失时自动把 `llm` 映射到 `text`（兼作
//! `vision` 兜底）、把 `image_provider` 映射到 `image`，用户无需改任何配置。

use serde_json::{json, Value};

use crate::ai::capability::CircuitBreakerConfig;
use crate::application::app_config_service::AppConfigService;

/// 文本通道默认超时（秒）。
pub const DEFAULT_TEXT_TIMEOUT_SECS: u64 = 60;
/// 视觉通道默认超时（秒）：读图请求体更大、推理更慢。
pub const DEFAULT_VISION_TIMEOUT_SECS: u64 = 90;
/// 图像通道默认超时（秒）：生成/编辑耗时最长。
pub const DEFAULT_IMAGE_TIMEOUT_SECS: u64 = 120;

/// 文本通道默认并发闸（设计 D 决策：文 8）。
pub const DEFAULT_TEXT_CONCURRENCY: usize = 8;
/// 视觉通道默认并发闸。
pub const DEFAULT_VISION_CONCURRENCY: usize = 4;
/// 图像通道默认并发闸（设计 D 决策：图 2）。
pub const DEFAULT_IMAGE_CONCURRENCY: usize = 2;

const OPENAI_BASE_URL: &str = "https://api.openai.com/v1";
const DEEPSEEK_BASE_URL: &str = "https://api.deepseek.com/v1";
const QWEN_BASE_URL: &str = "https://dashscope.aliyuncs.com/compatible-mode/v1";

/// AI 能力通道。决定默认模型、默认超时与默认并发。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Capability {
    /// 纯文本 chat completions。
    Text,
    /// 多模态视觉理解。
    Vision,
    /// 图像生成 / 编辑。
    Image,
}

impl Capability {
    /// 通道名（日志 / 埋点用）。
    pub fn as_str(&self) -> &'static str {
        match self {
            Capability::Text => "text",
            Capability::Vision => "vision",
            Capability::Image => "image",
        }
    }

    fn default_timeout_secs(&self) -> u64 {
        match self {
            Capability::Text => DEFAULT_TEXT_TIMEOUT_SECS,
            Capability::Vision => DEFAULT_VISION_TIMEOUT_SECS,
            Capability::Image => DEFAULT_IMAGE_TIMEOUT_SECS,
        }
    }

    fn default_concurrency(&self) -> usize {
        match self {
            Capability::Text => DEFAULT_TEXT_CONCURRENCY,
            Capability::Vision => DEFAULT_VISION_CONCURRENCY,
            Capability::Image => DEFAULT_IMAGE_CONCURRENCY,
        }
    }

    /// 图片生成/编辑零重试（防重复计费，设计 §5.2）。
    fn default_retry(&self) -> bool {
        !matches!(self, Capability::Image)
    }

    /// 该通道从配置里读取模型名的键优先级（沿用存量配置的键名，保证向后兼容）。
    fn model_keys(&self) -> &'static [&'static str] {
        match self {
            Capability::Text => &["model", "text_model"],
            Capability::Vision => &["vision_model", "model", "text_model"],
            Capability::Image => &["image_model", "model"],
        }
    }

    fn default_model(&self, provider: &str) -> &'static str {
        match self {
            // 与改造前 `factory::build_ai` 的默认值逐字对齐。
            Capability::Text => match provider {
                "deepseek" => "deepseek-chat",
                "qwen" => "qwen-plus",
                _ => "gpt-4o-mini",
            },
            Capability::Vision => "gpt-4o",
            Capability::Image => "dall-e-3",
        }
    }
}

/// 单条通道的供应商配置。
#[derive(Debug, Clone)]
pub struct ProviderConfig {
    /// 供应商标识：openai / deepseek / qwen / 自建中转网关。
    pub provider: String,
    /// OpenAI 兼容 API 根地址（不含末尾 `/`）。
    pub base_url: String,
    /// 明文 API Key（存量配置直接落库于此）。优先级高于 `api_key_env`。
    pub api_key: String,
    /// 环境变量名。`api_key` 为空时从该环境变量读取。
    pub api_key_env: String,
    /// 主模型名。
    pub model: String,
    /// 备选模型列表（开发阶段自动探活/切换用）。按顺序尝试，首个可用者胜出。
    /// 仅对 text 通道生效；vision/image 通道忽略此字段。
    pub model_candidates: Vec<String>,
    /// 单请求超时（秒）。
    pub timeout_secs: u64,
    /// 该通道并发上限（P1 仅建闸，实际 acquire 在 P3 接入）。
    pub max_concurrency: usize,
    /// 是否允许重试（图像通道固定 false，防重复计费）。
    pub retry: bool,
    /// 所属能力通道。
    pub capability: Capability,
}

impl ProviderConfig {
    /// 构造某通道的纯默认配置（无 Key，供缺省兜底）。
    pub fn defaults_for(capability: Capability) -> Self {
        let provider = "openai".to_string();
        let model = capability.default_model(&provider).to_string();
        Self {
            base_url: OPENAI_BASE_URL.to_string(),
            api_key: String::new(),
            api_key_env: String::new(),
            model,
            model_candidates: Vec::new(),
            timeout_secs: capability.default_timeout_secs(),
            max_concurrency: capability.default_concurrency(),
            retry: capability.default_retry(),
            capability,
            provider,
        }
    }

    /// 从一段 JSON 配置解析该通道的供应商配置。
    ///
    /// `section` 为 `null` / 非对象时全部落默认值。模型名按
    /// [`Capability::model_keys`] 的优先级取，与存量键名（`text_model` /
    /// `image_model`）完全兼容。
    pub fn from_value(section: &Value, capability: Capability) -> Self {
        let mut cfg = Self::defaults_for(capability);
        let Some(obj) = section.as_object() else {
            return cfg;
        };

        let str_of = |key: &str| -> Option<String> {
            obj.get(key)
                .and_then(|v| v.as_str())
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
        };

        if let Some(provider) = str_of("provider") {
            cfg.provider = provider;
        }
        cfg.base_url = str_of("base_url").unwrap_or_else(|| default_base_url(&cfg.provider));
        cfg.api_key = str_of("api_key").unwrap_or_default();
        cfg.api_key_env = str_of("api_key_env").unwrap_or_default();
        cfg.model = capability
            .model_keys()
            .iter()
            .find_map(|k| str_of(k))
            .unwrap_or_else(|| capability.default_model(&cfg.provider).to_string());

        // 仅 text 通道支持 model_candidates
        if capability == Capability::Text {
            if let Some(arr) = obj.get("model_candidates").and_then(|v| v.as_array()) {
                cfg.model_candidates = arr
                    .iter()
                    .filter_map(|v| v.as_str())
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .collect();
            }
        }

        if let Some(secs) = obj.get("timeout_secs").and_then(|v| v.as_u64()) {
            if secs > 0 {
                cfg.timeout_secs = secs;
            }
        }
        if let Some(n) = obj.get("max_concurrency").and_then(|v| v.as_u64()) {
            if n > 0 {
                cfg.max_concurrency = n as usize;
            }
        }
        // 图像通道强制零重试，配置无法覆盖（防重复计费，设计 §5.2）。
        if capability != Capability::Image {
            if let Some(retry) = obj.get("retry").and_then(|v| v.as_bool()) {
                cfg.retry = retry;
            }
        }

        cfg.base_url = cfg.base_url.trim_end_matches('/').to_string();
        cfg
    }

    /// 解析实际使用的 API Key：明文优先，其次环境变量。
    pub fn resolve_api_key(&self) -> String {
        if !self.api_key.is_empty() {
            return self.api_key.clone();
        }
        if self.api_key_env.is_empty() {
            return String::new();
        }
        std::env::var(&self.api_key_env).unwrap_or_default()
    }

    /// 是否已具备可调用的凭证。
    pub fn has_api_key(&self) -> bool {
        !self.resolve_api_key().trim().is_empty()
    }

    /// 拼接完整端点地址。`path` 以 `/` 开头，如 `/chat/completions`。
    pub fn endpoint(&self, path: &str) -> String {
        format!("{}{}", self.base_url.trim_end_matches('/'), path)
    }

    /// 该供应商是否支持图像生成 / 编辑（DeepSeek 为纯文本模型）。
    pub fn supports_image_generation(&self) -> bool {
        !matches!(self.provider.as_str(), "deepseek")
    }

    /// 该供应商是否支持多模态视觉（DeepSeek 无视觉能力，设计 B 决策）。
    pub fn supports_vision(&self) -> bool {
        !matches!(self.provider.as_str(), "deepseek")
    }

    /// 供应商展示名（错误文案用，保持与改造前一致的大小写）。
    pub fn provider_display(&self) -> String {
        match self.provider.as_str() {
            "deepseek" => "DeepSeek".to_string(),
            "openai" => "OpenAI".to_string(),
            "qwen" => "Qwen".to_string(),
            other => other.to_string(),
        }
    }

    /// 导出为既有 `Value` 形态（供 application 层日志字段与 Key 存在性判断复用）。
    pub fn to_value(&self) -> Value {
        json!({
            "provider": self.provider,
            "base_url": self.base_url,
            "api_key": self.resolve_api_key(),
            "model": self.model,
            "timeout_secs": self.timeout_secs,
            "max_concurrency": self.max_concurrency,
            "retry": self.retry,
        })
    }
}

/// 供应商缺省根地址。
fn default_base_url(provider: &str) -> String {
    match provider {
        "deepseek" => DEEPSEEK_BASE_URL,
        "qwen" => QWEN_BASE_URL,
        _ => OPENAI_BASE_URL,
    }
    .to_string()
}

/// LLM 总开关关闭时的统一中文提示。
pub const LLM_DISABLED_MESSAGE: &str =
    "LLM 请求已在系统设置中关闭，请先在「系统设置 → LLM 智能服务」开启「启用 LLM 请求」开关后再试。";

/// AI 能力开关（feature flag，设计 §2.3）。
///
/// 新能力默认**关闭**，灰度开启后再改默认值，保证 P1 上线对存量用户零影响。
/// `llm_enabled` 为文本与视觉 LLM 请求总开关，默认开启以保持向后兼容。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AiFlags {
    /// 卖点图生成（P4 能力）。P1 默认关闭。
    pub selling_point_image_enabled: bool,
    /// 视觉读图（真多模态）。P1 已具备实现，但默认关闭，避免存量用户被动产生视觉计费。
    pub vision_enabled: bool,
    /// LLM（文本与视觉）请求总开关。默认开启（向后兼容存量用户）；
    /// 关闭后所有文本与视觉 LLM 请求立即拦截不发网，保留独立图片生成服务可用。
    pub llm_enabled: bool,
}

impl Default for AiFlags {
    fn default() -> Self {
        Self {
            selling_point_image_enabled: false,
            vision_enabled: false,
            llm_enabled: true,
        }
    }
}

impl AiFlags {
    /// 从 `ai.flags` 段解析；缺失字段落默认（`llm_enabled=true`，其余关闭）。
    pub fn from_value(section: &Value) -> Self {
        let mut flags = Self::default();
        let Some(obj) = section.as_object() else {
            return flags;
        };
        if let Some(v) = obj
            .get("selling_point_image_enabled")
            .and_then(|v| v.as_bool())
        {
            flags.selling_point_image_enabled = v;
        }
        if let Some(v) = obj.get("vision_enabled").and_then(|v| v.as_bool()) {
            flags.vision_enabled = v;
        }
        if let Some(v) = obj.get("llm_enabled").and_then(|v| v.as_bool()) {
            flags.llm_enabled = v;
        }
        flags
    }
}

/// 实时从 `app_config["ai"].flags.llm_enabled` 读取 LLM 总开关状态（默认 true）。
///
/// 每次调用直接点查本地 SQLite `app_config` 主键，确保用户在设置页切换开关后，
/// 正在运行中的采集任务与所有旧入口无需重启即可即时生效。
pub async fn is_llm_enabled_live() -> bool {
    let ai_section = AppConfigService::get("ai").await;
    let flags_val = ai_section.get("flags").unwrap_or(&Value::Null);
    AiFlags::from_value(flags_val).llm_enabled
}

/// 三路 AI 配置。
#[derive(Debug, Clone)]
pub struct AiConfig {
    /// 文本通道。
    pub text: ProviderConfig,
    /// 视觉通道。
    pub vision: ProviderConfig,
    /// 图像通道。
    pub image: ProviderConfig,
    /// 能力开关。
    pub flags: AiFlags,
    /// LLM 熔断配置（多模型 fallback 用）。
    pub circuit_breaker: CircuitBreakerConfig,
}

impl Default for AiConfig {
    fn default() -> Self {
        Self {
            text: ProviderConfig::defaults_for(Capability::Text),
            vision: ProviderConfig::defaults_for(Capability::Vision),
            image: ProviderConfig::defaults_for(Capability::Image),
            flags: AiFlags::default(),
            circuit_breaker: CircuitBreakerConfig::default(),
        }
    }
}

impl AiConfig {
    /// 从**单段**存量配置派生三路配置（向后兼容路径）。
    ///
    /// 改造前 `factory::build_ai(&cfg)` 接收的既可能是 `llm` 段（文本入口），
    /// 也可能是 `image_provider` 段（图片入口），且同一段里同时含 `model` /
    /// `text_model` / `image_model`。此处沿用同一段派生三条通道，
    /// 模型名解析优先级与改造前逐字对齐，保证行为零差异。
    pub fn from_legacy_section(section: &Value) -> Self {
        Self {
            text: ProviderConfig::from_value(section, Capability::Text),
            vision: ProviderConfig::from_value(section, Capability::Vision),
            image: ProviderConfig::from_value(section, Capability::Image),
            flags: AiFlags::default(),
            circuit_breaker: CircuitBreakerConfig::default(),
        }
    }

    /// 从三段原始配置装配（新形态 `ai` 段 + 存量 `llm` / `image_provider` 段）。
    ///
    /// 逐通道独立回退，任一通道缺失都不影响其他通道：
    /// 1. 新形态 `ai.text` / `ai.vision` / `ai.image`；
    /// 2. 存量 `llm` 段 → `text`（同时兼作 `vision` 兜底）；
    /// 3. 存量 `image_provider` 段 → `image`。
    ///
    /// 同步纯函数，无 IO：异步入口 [`AiConfig::load`] 与同步入口
    /// [`crate::config::ai_config`] 共用本函数，保证两条路径解析结果一致。
    pub fn from_sections(ai_section: &Value, legacy_text: &Value, legacy_image: &Value) -> Self {
        let pick = |key: &str, fallback: &Value| -> Value {
            ai_section
                .get(key)
                .filter(|v| v.is_object())
                .cloned()
                .unwrap_or_else(|| fallback.clone())
        };

        Self {
            text: ProviderConfig::from_value(&pick("text", legacy_text), Capability::Text),
            vision: ProviderConfig::from_value(&pick("vision", legacy_text), Capability::Vision),
            image: ProviderConfig::from_value(&pick("image", legacy_image), Capability::Image),
            flags: AiFlags::from_value(&pick("flags", &Value::Null)),
            circuit_breaker: CircuitBreakerConfig::from_value(&pick(
                "circuit_breaker",
                &Value::Null,
            )),
        }
    }

    /// 从 `config::load()` 的**全量合并配置**派生三路配置（同步路径）。
    pub fn from_runtime(runtime_cfg: &Value) -> Self {
        let empty = Value::Null;
        Self::from_sections(
            runtime_cfg.get("ai").unwrap_or(&empty),
            runtime_cfg.get("llm").unwrap_or(&empty),
            runtime_cfg.get("image_provider").unwrap_or(&empty),
        )
    }

    /// 从 `app_config` 表异步加载三路配置。
    ///
    /// 全程走异步 `AppConfigService`，不再像已删除的 `llm.rs` 那样在 async 上下文里
    /// 同步阻塞读 SQLite（修复现状缺口 §1.2#5）。
    pub async fn load() -> Self {
        let ai_section = AppConfigService::get("ai").await;
        let legacy_text = AppConfigService::get("llm").await;
        let legacy_image = AppConfigService::get("image_provider").await;
        Self::from_sections(&ai_section, &legacy_text, &legacy_image)
    }

    /// 按通道取配置。
    pub fn for_capability(&self, capability: Capability) -> &ProviderConfig {
        match capability {
            Capability::Text => &self.text,
            Capability::Vision => &self.vision,
            Capability::Image => &self.image,
        }
    }
}

#[cfg(test)]
#[path = "tests_config.rs"]
mod tests_config;
