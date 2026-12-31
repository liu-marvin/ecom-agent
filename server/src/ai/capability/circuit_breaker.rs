//! 熔断器：防止 LLM 持续失败拖累主采集流程。
//!
//! 设计目标：
//! - 进程级单例，按模型维度独立熔断
//! - 连续失败 N 次（可配）触发 Open 状态
//! - Open 状态下直接跳过该模型，返回 Err 让上层 fallback 到下一个候选
//! - Cooldown 后进入 HalfOpen 探测，成功则 Close，失败则继续 Open
//! - 所有状态变更打日志，便于可观测

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::ai::error::AiError;

/// 熔断器状态
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CircuitState {
    /// 正常：允许请求通过
    Closed,
    /// 熔断：直接拒绝请求，不发起 HTTP 调用
    Open,
    /// 半开：冷却期结束，允许单次探测请求
    HalfOpen,
}

/// 单模型熔断器
#[derive(Debug)]
pub struct ModelCircuitBreaker {
    model: String,
    state: Mutex<CircuitState>,
    failure_count: Mutex<u32>,
    last_failure_time: Mutex<Option<Instant>>,
    last_success_time: Mutex<Option<Instant>>,
    config: CircuitBreakerConfig,
}

impl ModelCircuitBreaker {
    pub fn new(model: String, config: CircuitBreakerConfig) -> Self {
        Self {
            model,
            state: Mutex::new(CircuitState::Closed),
            failure_count: Mutex::new(0),
            last_failure_time: Mutex::new(None),
            last_success_time: Mutex::new(None),
            config,
        }
    }

    /// 检查是否允许请求通过
    pub fn allow_request(&self) -> bool {
        if !self.config.enabled {
            return true;
        }
        let mut state = self.state.lock().unwrap();
        match *state {
            CircuitState::Closed => true,
            CircuitState::Open => {
                // 检查是否过了冷却期
                if let Some(last_failure) = *self.last_failure_time.lock().unwrap() {
                    if last_failure.elapsed() >= self.config.cooldown {
                        *state = CircuitState::HalfOpen;
                        log::info!("[AI][circuit] {} 进入半开状态，允许探测请求", self.model);
                        return true;
                    }
                }
                false
            }
            CircuitState::HalfOpen => true, // 允许单次探测
        }
    }

    /// 记录成功
    pub fn record_success(&self) {
        let mut state = self.state.lock().unwrap();
        let mut failure_count = self.failure_count.lock().unwrap();
        let mut last_success = self.last_success_time.lock().unwrap();

        *last_success = Some(Instant::now());
        *failure_count = 0;

        if *state == CircuitState::HalfOpen {
            *state = CircuitState::Closed;
            log::info!("[AI][circuit] {} 探测成功，熔断器关闭", self.model);
        }
    }

    /// 某类错误是否应计入该模型的熔断计数。
    ///
    /// 判定口径是「这个模型是否持续不可用」，而不是「是否值得重试」：
    /// - 429 / 超时 / 5xx / 网络错误：模型暂时不可用，计入；
    /// - 404 / 410：模型在该网关不存在（如列表里有但实际 404），持续不可用，计入；
    /// - 401 / 403：鉴权问题，影响所有模型而非单个模型，不计入（否则会误熔断全部候选）；
    /// - Config / Disabled / ParseJson 等：配置或解析问题，与模型健康度无关，不计入。
    fn counts_toward_breaker(err: &AiError) -> bool {
        match err {
            AiError::RateLimited(_) | AiError::Timeout | AiError::Network(_) => true,
            AiError::ProviderHttp(status, _) => {
                let code = status.as_u16();
                code == 404 || code == 410 || status.is_server_error()
            }
            _ => false,
        }
    }

    /// 记录失败
    pub fn record_failure(&self, err: &AiError) {
        if !self.config.enabled {
            return;
        }
        // 只统计「模型不可用」类错误，且计数递增与状态判定必须在同一分支内，
        // 避免非计入错误污染 failure_count 导致后续超时提前熔断。
        if !Self::counts_toward_breaker(err) {
            return;
        }

        let mut state = self.state.lock().unwrap();
        let mut failure_count = self.failure_count.lock().unwrap();
        let mut last_failure = self.last_failure_time.lock().unwrap();

        *failure_count += 1;
        *last_failure = Some(Instant::now());

        match *state {
            CircuitState::Closed => {
                if *failure_count >= self.config.failure_threshold {
                    *state = CircuitState::Open;
                    log::warn!(
                        "[AI][circuit] {} 连续失败 {} 次，熔断器打开（冷却 {:?}）",
                        self.model,
                        *failure_count,
                        self.config.cooldown
                    );
                }
            }
            CircuitState::HalfOpen => {
                // 探测失败，重新打开
                *state = CircuitState::Open;
                *failure_count = self.config.failure_threshold; // 保持在阈值
                log::warn!("[AI][circuit] {} 半开探测失败，熔断器重新打开", self.model);
            }
            CircuitState::Open => {
                // 已经是 Open 状态，只更新时间
            }
        }
    }

    /// 获取当前状态（用于日志/监控）
    pub fn state(&self) -> CircuitState {
        *self.state.lock().unwrap()
    }

    /// 获取模型名
    pub fn model(&self) -> &str {
        &self.model
    }
}

/// 全局熔断器注册表（进程级单例）
pub struct CircuitBreakerRegistry {
    breakers: Mutex<HashMap<String, Arc<ModelCircuitBreaker>>>,
    config: CircuitBreakerConfig,
}

impl CircuitBreakerRegistry {
    pub fn new(config: CircuitBreakerConfig) -> Self {
        Self {
            breakers: Mutex::new(HashMap::new()),
            config,
        }
    }

    /// 获取或创建某模型的熔断器
    pub fn get_or_create(&self, model: &str) -> Arc<ModelCircuitBreaker> {
        let mut breakers = self.breakers.lock().unwrap();
        breakers
            .entry(model.to_string())
            .or_insert_with(|| Arc::new(ModelCircuitBreaker::new(model.to_string(), self.config)))
            .clone()
    }

    /// 检查模型是否可用（未熔断）
    pub fn is_available(&self, model: &str) -> bool {
        if let Some(breaker) = self.breakers.lock().unwrap().get(model) {
            breaker.allow_request()
        } else {
            true // 从未用过的模型默认可用
        }
    }

    /// 记录调用结果（自动创建熔断器）
    pub fn record_result(&self, model: &str, result: &Result<(), AiError>) {
        let breaker = self.get_or_create(model);
        match result {
            Ok(_) => breaker.record_success(),
            Err(e) => breaker.record_failure(e),
        }
    }

    /// 获取所有熔断器状态快照（用于日志/诊断）
    pub fn snapshot(&self) -> Vec<(String, CircuitState, u32)> {
        self.breakers
            .lock()
            .unwrap()
            .iter()
            .map(|(model, breaker)| {
                (
                    model.clone(),
                    breaker.state(),
                    *breaker.failure_count.lock().unwrap(),
                )
            })
            .collect()
    }
}

/// 熔断器配置
#[derive(Debug, Clone, Copy)]
pub struct CircuitBreakerConfig {
    /// 连续失败多少次触发熔断（默认 3）
    pub failure_threshold: u32,
    /// 冷却时长（默认 60s）
    pub cooldown: Duration,
    /// 是否启用熔断（默认 true）
    pub enabled: bool,
}

impl Default for CircuitBreakerConfig {
    fn default() -> Self {
        Self {
            failure_threshold: 3,
            cooldown: Duration::from_secs(60),
            enabled: true,
        }
    }
}

impl CircuitBreakerConfig {
    /// 从 `ai.circuit_breaker` 段解析。缺失字段落默认值，配置损坏也不会影响主链路。
    pub fn from_value(section: &Value) -> Self {
        let mut cfg = Self::default();
        let Some(obj) = section.as_object() else {
            return cfg;
        };
        if let Some(n) = obj.get("failure_threshold").and_then(|v| v.as_u64()) {
            if n > 0 {
                cfg.failure_threshold = n as u32;
            }
        }
        if let Some(secs) = obj.get("cooldown_secs").and_then(|v| v.as_u64()) {
            if secs > 0 {
                cfg.cooldown = Duration::from_secs(secs);
            }
        }
        if let Some(enabled) = obj.get("enabled").and_then(|v| v.as_bool()) {
            cfg.enabled = enabled;
        }
        cfg
    }
}

/// 全局单例
static CIRCUIT_BREAKER_REGISTRY: std::sync::OnceLock<CircuitBreakerRegistry> =
    std::sync::OnceLock::new();

/// 初始化全局熔断器注册表（应用启动时调用一次）
pub fn init_circuit_breaker(config: CircuitBreakerConfig) {
    CIRCUIT_BREAKER_REGISTRY.get_or_init(|| CircuitBreakerRegistry::new(config));
}

/// 获取全局熔断器注册表
pub fn circuit_breaker_registry() -> &'static CircuitBreakerRegistry {
    CIRCUIT_BREAKER_REGISTRY
        .get_or_init(|| CircuitBreakerRegistry::new(CircuitBreakerConfig::default()))
}

#[cfg(test)]
mod tests_circuit_breaker {
    use super::*;
    use crate::ai::error::AiError;

    #[test]
    fn test_circuit_breaker_basic_flow() {
        let config = CircuitBreakerConfig {
            failure_threshold: 2,
            cooldown: Duration::from_millis(100),
            enabled: true,
        };
        let registry = CircuitBreakerRegistry::new(config);

        let model = "test-model";
        assert!(registry.is_available(model), "初始应可用");

        // 失败 1 次
        registry.record_result(model, &Err(AiError::Timeout));
        assert!(registry.is_available(model), "第 1 次失败不应熔断");

        // 失败第 2 次 -> 熔断
        registry.record_result(model, &Err(AiError::Timeout));
        assert!(!registry.is_available(model), "第 2 次失败应触发熔断");
    }

    #[test]
    fn test_circuit_breaker_half_open() {
        let config = CircuitBreakerConfig {
            failure_threshold: 1,
            cooldown: Duration::from_millis(50),
            enabled: true,
        };
        let registry = CircuitBreakerRegistry::new(config);

        let model = "test-model-2";
        registry.record_result(model, &Err(AiError::Timeout));
        assert!(!registry.is_available(model));

        // 等待冷却
        std::thread::sleep(Duration::from_millis(100));

        // 应该进入 HalfOpen 并允许探测
        assert!(registry.is_available(model), "冷却后应允许探测");

        // 探测成功 -> Close
        registry.record_result(model, &Ok(()));
        assert!(registry.is_available(model), "探测成功应关闭熔断器");
    }

    #[test]
    fn test_non_retryable_error_does_not_trip() {
        let config = CircuitBreakerConfig {
            failure_threshold: 1,
            cooldown: Duration::from_secs(60),
            enabled: true,
        };
        let registry = CircuitBreakerRegistry::new(config);

        let model = "test-model-3";
        // 401 Unauthorized - 鉴权问题影响所有模型，不应熔断单个模型
        registry.record_result(
            model,
            &Err(AiError::ProviderHttp(
                reqwest::StatusCode::UNAUTHORIZED,
                "invalid key".to_string(),
            )),
        );
        assert!(registry.is_available(model), "401 不应触发熔断");
    }

    #[test]
    fn test_404_trips_breaker() {
        // 模型在网关里实际不存在（列表里但调用 404），应计入熔断，
        // 让 fallback 后续请求直接跳过它。
        let config = CircuitBreakerConfig {
            failure_threshold: 1,
            cooldown: Duration::from_secs(60),
            enabled: true,
        };
        let registry = CircuitBreakerRegistry::new(config);
        let model = "test-model-404";
        registry.record_result(
            model,
            &Err(AiError::ProviderHttp(
                reqwest::StatusCode::NOT_FOUND,
                "model not found".to_string(),
            )),
        );
        assert!(!registry.is_available(model), "404 应触发熔断");
    }

    #[test]
    fn test_disabled_breaker_never_trips() {
        let config = CircuitBreakerConfig {
            failure_threshold: 1,
            cooldown: Duration::from_secs(60),
            enabled: false,
        };
        let registry = CircuitBreakerRegistry::new(config);
        let model = "test-model-disabled";
        registry.record_result(model, &Err(AiError::Timeout));
        assert!(registry.is_available(model), "enabled=false 时不应熔断");
    }
}
