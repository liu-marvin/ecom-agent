//! 参数化的 OpenAI 兼容 Provider（设计 §2.1 L1）。
//!
//! 一份实现覆盖 OpenAI / DeepSeek / Qwen / 自建中转网关：厂商差异全部收敛到
//! [`ProviderConfig`]（base_url / model / api_key / timeout），协议本身完全一致。
//!
//! 关键改造点（对应现状缺口 §1.2#4）：
//! - `reqwest::Client` 由 [`crate::ai::AiModule`] 提供**进程级单例**，连接池复用；
//! - 每请求按通道配置设置超时（`ProviderConfig::timeout_secs`），不再无限等待；
//! - HTTP 错误统一分级（429 → `RateLimited`，其余 4xx/5xx → `ProviderHttp`）。
//!
//! # P3 · 横切关注点接入
//!
//! 4 个公开 HTTP 方法（`chat_completions` / `vision_completions` /
//! `image_generations` / `image_edits`）**全部**经
//! [`crate::ai::capability::guarded_json_call`] 包裹，因此天然具备：
//! 并发闸（按通道限流）、按幂等分档的重试、以及 `ai_prompt_logs` 埋点。
//!
//! 私有的 [`OpenAiCompatProvider::post_json`] 保持"纯传输"语义（只发一次、不记录、
//! 不限流），是重试闭包每次调用的对象——横切逻辑绝不下沉到它内部，否则
//! 「重试 3 次 = 写 3 条日志」。

use std::time::{Duration, Instant};

use async_trait::async_trait;
use reqwest::Client;
use serde_json::{json, Value};

use crate::ai::capability::{circuit_breaker_registry, digest_payload, guarded_json_call};
use crate::ai::config::{Capability, ProviderConfig};
use crate::ai::error::AiError;
use crate::ai::provider::multipart::MultipartForm;
use crate::ai::provider::{
    extract_message_content, unwrap_response, ChatRequest, ChatResponse, TextProvider,
};

/// chat completions 端点路径。
const PATH_CHAT_COMPLETIONS: &str = "/chat/completions";
/// embeddings 端点路径。
const PATH_EMBEDDINGS: &str = "/embeddings";
/// images generations 端点路径。
const PATH_IMAGE_GENERATIONS: &str = "/images/generations";
/// images edits 端点路径。
const PATH_IMAGE_EDITS: &str = "/images/edits";

/// OpenAI 兼容协议 Provider。
///
/// 持有的 `client` 是进程级单例的克隆（`reqwest::Client` 内部为 `Arc`，
/// 克隆共享同一连接池），因此本结构可被自由构造，不会产生新的连接池。
pub struct OpenAiCompatProvider {
    client: Client,
    config: ProviderConfig,
    /// 候选模型列表（首个为主模型，后续为 fallback）
    model_candidates: Vec<String>,
    /// 显式覆盖 LLM 总开关；为 None 时每次请求实时读取 DB。
    llm_enabled_override: Option<bool>,
}

impl OpenAiCompatProvider {
    /// 用单例 client + 通道配置构造。
    pub fn new(client: Client, config: ProviderConfig) -> Self {
        let model_candidates = if config.capability == Capability::Text {
            // 主模型 + 候选模型，去重保持顺序
            let mut candidates = vec![config.model.clone()];
            for m in &config.model_candidates {
                if !candidates.contains(m) {
                    candidates.push(m.clone());
                }
            }
            candidates
        } else {
            vec![config.model.clone()]
        };
        Self {
            client,
            config,
            model_candidates,
            llm_enabled_override: None,
        }
    }

    /// 显式覆盖 LLM 总开关（供 `AiModule` 静态关闭配置或单元测试在不触碰数据库时使用）。
    pub fn with_llm_enabled_override(mut self, enabled: Option<bool>) -> Self {
        self.llm_enabled_override = enabled;
        self
    }

    /// 只读访问通道配置。
    pub fn config(&self) -> &ProviderConfig {
        &self.config
    }

    /// 获取候选模型列表（用于 fallback 逻辑）
    pub fn model_candidates(&self) -> &[String] {
        &self.model_candidates
    }

    /// 构造一个「单次尝试」版本的 provider：关掉内部重试。
    ///
    /// fallback 逐模型探测时，每个候选只应发一次请求——内部再重试 3 次会让
    /// N 个候选放大成 3N 次 HTTP 调用（超时场景 3N×timeout），既拖垮主流程，
    /// 也让熔断计数失真（一次逻辑调用被记成一次，实际打了 3 次）。重试交给
    /// fallback 自身的「换下一个候选」承担。
    fn single_attempt_clone(&self) -> Self {
        let mut cfg = self.config.clone();
        cfg.retry = false;
        Self {
            client: self.client.clone(),
            config: cfg,
            model_candidates: self.model_candidates.clone(),
            llm_enabled_override: self.llm_enabled_override,
        }
    }

    /// 检查当前能力是否允许发送 LLM 请求。
    ///
    /// 仅管控文本（`Text`）与视觉（`Vision`）LLM 通道，放行独立图片生成/改图通道（`Image`）。
    pub(crate) async fn ensure_llm_enabled(&self, capability: Capability) -> Result<(), AiError> {
        if capability == Capability::Image {
            return Ok(());
        }
        let enabled = match self.llm_enabled_override {
            Some(v) => v,
            None => crate::ai::config::is_llm_enabled_live().await,
        };
        if !enabled {
            log::info!(
                "[AI] {} 请求已拦截：LLM 请求总开关已关闭",
                capability.as_str()
            );
            return Err(AiError::Disabled(
                crate::ai::config::LLM_DISABLED_MESSAGE.to_string(),
            ));
        }
        Ok(())
    }

    /// 底层 client 的克隆（共享连接池），供在其之上封装的视觉/图像 Provider 复用。
    pub fn client(&self) -> Client {
        self.client.clone()
    }

    /// `POST /chat/completions`（文本通道：限流 + 退避重试 2 次 + 埋点）。
    pub async fn chat_completions(&self, payload: Value) -> Result<Value, AiError> {
        self.guarded_post(Capability::Text, PATH_CHAT_COMPLETIONS, payload)
            .await
    }

    /// `POST /chat/completions`（多模态视觉；协议同 chat，语义独立以便分别限流与埋点）。
    pub async fn vision_completions(&self, payload: Value) -> Result<Value, AiError> {
        self.guarded_post(Capability::Vision, PATH_CHAT_COMPLETIONS, payload)
            .await
    }

    /// `POST /embeddings`（文本通道：限流 + 重试 + 埋点）。
    ///
    /// 货源相关性「多语嵌入余弦」信号使用。模型名由调用方经 payload 指定，
    /// 不用 `ProviderConfig::model`（文本通道默认是 chat 模型，不能直接当嵌入模型）。
    pub async fn embeddings(&self, payload: Value) -> Result<Value, AiError> {
        self.guarded_post(Capability::Text, PATH_EMBEDDINGS, payload)
            .await
    }

    /// `POST /images/generations`（图像通道：限流 + **零重试** + 埋点）。
    ///
    /// 零重试是硬约束：`images/generations` 每次调用都真实出图并真实计费，
    /// 重试一次就是重复扣费 + 产生用户没要的图。
    pub async fn image_generations(&self, payload: Value) -> Result<Value, AiError> {
        self.guarded_post(Capability::Image, PATH_IMAGE_GENERATIONS, payload)
            .await
    }

    /// `POST /images/edits`（JSON 形态；图像通道：限流 + **零重试** + 埋点）。
    ///
    /// 保留给使用 JSON 体的兼容网关；OpenAI 官方要求 multipart，走
    /// [`Self::image_edits_multipart`]。
    pub async fn image_edits(&self, payload: Value) -> Result<Value, AiError> {
        self.guarded_post(Capability::Image, PATH_IMAGE_EDITS, payload)
            .await
    }

    /// `POST /images/edits`（**multipart 形态**，P4 做实主体替换 / 编辑链）。
    ///
    /// 与 [`Self::image_edits`] 共享同一套横切保障：并发闸 + 零重试 + 埋点。
    /// `request_digest` 由调用方给出（不能用 [`digest_payload`]——multipart 体是
    /// 裸图片字节，直接摘要会把几 MB 二进制塞进 `ai_prompt_logs`）。
    pub async fn image_edits_multipart(
        &self,
        form: &MultipartForm,
        request_digest: &str,
    ) -> Result<Value, AiError> {
        let content_type = form.content_type();
        let body = form.finish();
        guarded_json_call(&self.config, Capability::Image, request_digest, || {
            // 每次尝试都克隆一份 body：`reqwest` 的 body 会被消费掉。
            self.post_multipart(PATH_IMAGE_EDITS, &content_type, body.clone())
        })
        .await
    }

    /// P3 装配点：把一次 HTTP POST 包进「并发闸 → 重试 → 埋点」。
    ///
    /// `capability` **按端点语义**给定而非取 `self.config.capability`：
    /// 这样即便有人用文本配置误调图像端点，也仍走图像的零重试策略。
    async fn guarded_post(
        &self,
        capability: Capability,
        path: &str,
        payload: Value,
    ) -> Result<Value, AiError> {
        self.ensure_llm_enabled(capability).await?;
        // 摘要在闭包外算一次：重试不改变请求内容，没必要重复剥离 base64。
        let digest = digest_payload(&payload);
        guarded_json_call(&self.config, capability, &digest, || {
            self.post_json(path, &payload)
        })
        .await
    }

    /// 统一的 JSON POST：Bearer 鉴权 + 通道超时 + 错误分级。
    ///
    /// **纯传输**：只发一次、不限流、不埋点。横切逻辑一律由
    /// [`Self::guarded_post`] 在外层负责（见本模块文档）。
    async fn post_json(&self, path: &str, payload: &Value) -> Result<Value, AiError> {
        let url = self.config.endpoint(path);
        let started = Instant::now();

        let resp = self
            .client
            .post(&url)
            .header(
                "Authorization",
                format!("Bearer {}", self.config.resolve_api_key()),
            )
            .header("Content-Type", "application/json")
            .timeout(Duration::from_secs(self.config.timeout_secs))
            .json(payload)
            .send()
            .await
            .map_err(|e| {
                let err = AiError::from(e);
                log::error!(
                    "[AI] {} 请求失败 | provider={} endpoint={} 耗时{}ms err={}",
                    self.config.capability.as_str(),
                    self.config.provider,
                    url,
                    started.elapsed().as_millis(),
                    err
                );
                err
            })?;

        let status = resp.status();
        let data: Value = resp
            .json()
            .await
            .map_err(|e| AiError::ParseJson(e.to_string()))?;

        if !status.is_success() {
            let provider_msg = unwrap_response(&data)["error"]["message"]
                .as_str()
                .unwrap_or("unknown error")
                .to_string();
            let err = AiError::from_http(status, provider_msg);
            log::warn!(
                "[AI] {} 失败 | HTTP {} provider={} model={} 耗时{}ms code={}",
                self.config.capability.as_str(),
                status.as_u16(),
                self.config.provider,
                self.config.model,
                started.elapsed().as_millis(),
                err.code()
            );
            return Err(err);
        }

        log::info!(
            "[AI] {} 成功 | HTTP {} provider={} model={} 耗时{}ms",
            self.config.capability.as_str(),
            status.as_u16(),
            self.config.provider,
            self.config.model,
            started.elapsed().as_millis()
        );
        Ok(data)
    }

    /// 统一的 multipart POST：Bearer 鉴权 + 通道超时 + 错误分级。
    ///
    /// 与 [`Self::post_json`] 同为**纯传输**语义（只发一次、不限流、不埋点），
    /// 差别仅在于 body 是预编码好的 `multipart/form-data` 字节而非 JSON。
    /// 响应解析、HTTP 错误分级、日志格式与 `post_json` 逐字一致——两条链路
    /// 对上层暴露完全相同的 `AiError` 契约。
    async fn post_multipart(
        &self,
        path: &str,
        content_type: &str,
        body: Vec<u8>,
    ) -> Result<Value, AiError> {
        let url = self.config.endpoint(path);
        let started = Instant::now();
        let body_len = body.len();

        let resp = self
            .client
            .post(&url)
            .header(
                "Authorization",
                format!("Bearer {}", self.config.resolve_api_key()),
            )
            .header("Content-Type", content_type)
            .timeout(Duration::from_secs(self.config.timeout_secs))
            .body(body)
            .send()
            .await
            .map_err(|e| {
                let err = AiError::from(e);
                log::error!(
                    "[AI] {} multipart 请求失败 | provider={} endpoint={} bytes={} 耗时{}ms err={}",
                    self.config.capability.as_str(),
                    self.config.provider,
                    url,
                    body_len,
                    started.elapsed().as_millis(),
                    err
                );
                err
            })?;

        let status = resp.status();
        let data: Value = resp
            .json()
            .await
            .map_err(|e| AiError::ParseJson(e.to_string()))?;

        if !status.is_success() {
            let provider_msg = unwrap_response(&data)["error"]["message"]
                .as_str()
                .unwrap_or("unknown error")
                .to_string();
            let err = AiError::from_http(status, provider_msg);
            log::warn!(
                "[AI] {} multipart 失败 | HTTP {} provider={} model={} bytes={} 耗时{}ms code={}",
                self.config.capability.as_str(),
                status.as_u16(),
                self.config.provider,
                self.config.model,
                body_len,
                started.elapsed().as_millis(),
                err.code()
            );
            return Err(err);
        }

        log::info!(
            "[AI] {} multipart 成功 | HTTP {} provider={} model={} bytes={} 耗时{}ms",
            self.config.capability.as_str(),
            status.as_u16(),
            self.config.provider,
            self.config.model,
            body_len,
            started.elapsed().as_millis()
        );
        Ok(data)
    }

    /// 组装 chat completions 请求体。
    fn build_chat_payload(&self, req: &ChatRequest) -> Value {
        let model = req
            .model_override
            .clone()
            .unwrap_or_else(|| self.config.model.clone());
        let messages: Vec<Value> = req.messages.iter().map(|m| m.to_value()).collect();
        let mut payload = json!({
            "model": model,
            "messages": messages,
            "temperature": req.temperature,
        });
        if req.json_object {
            payload["response_format"] = json!({ "type": "json_object" });
        }
        payload
    }
}

#[async_trait]
impl TextProvider for OpenAiCompatProvider {
    async fn complete(&self, req: ChatRequest) -> Result<ChatResponse, AiError> {
        self.ensure_llm_enabled(Capability::Text).await?;
        // 单模型（无候选）：也走熔断器，确保 404/超时/5xx 持续失败时能熔断，
        // 不再无限重试同一个坏模型。熔断打开时快速失败，不发起 HTTP 调用。
        if self.model_candidates.len() <= 1 {
            let model = &self.config.model;
            let registry = circuit_breaker_registry();
            if !registry.is_available(model) {
                log::warn!(
                    "[AI][circuit] 单模型 {} 已熔断，跳过本次调用",
                    model
                );
                return Err(AiError::Config(format!("模型 {} 已熔断", model)));
            }
            let payload = self.build_chat_payload(&req);
            let result = self.chat_completions(payload).await;
            let parsed = result.and_then(|data| {
                extract_message_content(&data)
                    .map(|content| (content, data))
            });
            registry.record_result(
                model,
                &parsed.as_ref().map(|_| ()).map_err(|e| e.clone()),
            );
            let (content, data) = parsed?;
            return Ok(ChatResponse { content, raw: data });
        }

        // 多模型：逐个尝试，结合熔断器。每个候选单次尝试（无内部重试），
        // 避免 3N×timeout 拖垮主流程；重试交给「换下一个候选」承担。
        let registry = circuit_breaker_registry();
        let single = self.single_attempt_clone();
        let mut last_err = None;

        for (idx, model) in self.model_candidates.iter().enumerate() {
            // 检查熔断器：该模型是否可用
            if !registry.is_available(model) {
                log::info!(
                    "[AI][fallback] 跳过熔断模型: {} ({}/{})",
                    model,
                    idx + 1,
                    self.model_candidates.len()
                );
                continue;
            }

            // 构造带 model_override 的请求
            let mut req_with_model = req.clone();
            req_with_model.model_override = Some(model.clone());

            let payload = self.build_chat_payload(&req_with_model);
            let result = single.chat_completions(payload).await;

            // HTTP 成功但 content 解析失败也算该候选失败，继续尝试下一个，
            // 不能因为一个模型的响应格式问题就放弃整个 fallback 链。
            let parsed = result.and_then(|data| {
                extract_message_content(&data)
                    .map(|content| (content, data))
                    .map_err(|e| {
                        log::warn!(
                            "[AI][fallback] 模型 {} 响应缺少可用 content，尝试下一个: {}",
                            model,
                            e
                        );
                        e
                    })
            });

            // 记录熔断器结果
            registry.record_result(
                model,
                &parsed.as_ref().map(|_| ()).map_err(|e| e.clone()),
            );

            match parsed {
                Ok((content, data)) => {
                    if idx > 0 {
                        log::info!(
                            "[AI][fallback] 模型切换成功: {} -> {} (第 {} 个候选)",
                            self.model_candidates[0],
                            model,
                            idx + 1
                        );
                    }
                    return Ok(ChatResponse { content, raw: data });
                }
                Err(err) => {
                    log::warn!(
                        "[AI][fallback] 模型 {} 调用失败 ({}/{})，尝试下一个: {}",
                        model,
                        idx + 1,
                        self.model_candidates.len(),
                        err
                    );
                    last_err = Some(err);
                    // 继续尝试下一个模型
                }
            }
        }

        // 所有候选都失败
        Err(last_err.unwrap_or_else(|| AiError::Config("无可用模型候选".to_string())))
    }
}

#[cfg(test)]
#[path = "tests_openai_compat.rs"]
mod tests_openai_compat;
