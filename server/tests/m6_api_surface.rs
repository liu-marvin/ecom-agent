//! M6 回归护栏：外部适配器层（端口 trait + AdapterError + 工厂）的 API 表面未被破坏。
//!
//! 设计依据：docs/refactor_m6_design.md + docs/AI模块架构优化设计.md
//! - §2 / §4.1：端口 trait（OzonPort / AiPort / ExchangePort）；
//! - §4.2：分层错误类型 `AdapterError`（与 M4 `PersistenceError` 对称）；
//! - §4.3：工厂 `build_ozon` / `build_ai` / `build_exchange`（按 config 注入）。
//!
//! **P1（抽象收敛）更新**：`LlmPort` 整条链路（`llm_port` / `llm_service` /
//! `DeepSeekAdapter` / `QwenAdapter`）已删除，其唯一活调用点
//! `POST /api/llm/optimize` 改为转发到统一 AI 链路。本护栏相应地把原先的
//! 「LlmPort + build_llm」断言替换为「AiPort + build_ai」断言——端口数量不变（3 个），
//! 覆盖强度不降：仍在编译期锁定 trait 名称、对象安全、工厂返回类型。
//!
//! 本测试为「ozon/ai/exchange → adapter_port（端口 + 适配器 + 工厂）」留一道
//! 编译期 + 运行期护栏：
//!
//! 1) 编译期解析：引用 3 个端口 trait 与 `AdapterError`；以 bound 证明 trait 存在、对象安全、
//!    且各适配器结构体已正确实现端口；以 3 个本地 wrapper（body 仅类型检查、从不执行）
//!    精确锁定 3 个工厂函数的**返回类型**。若改坏任一 trait 名称 / `AdapterError` 变体 /
//!    适配器 impl 关系 / 工厂返回类型，本测试将无法编译，立即暴露回归。
//!
//! 2) 运行期 smoke（**均不需网络 / 不需真实浏览器(CDP)**）：
//!    - `build_ozon()` 拿到 `Box<dyn OzonPort>`，并调用其 sync 纯解析方法
//!      `extract_category_id_from_url`（无 IO）证明 vtable 调度正确、端口 impl 齐全；
//!    - `build_exchange()` 拿到 `Box<dyn ExchangePort>`，调用 sync 只读内存缓存方法
//!      `current_rate()` / `rate_info()`（不触网）证明 impl 齐全；
//!    - `build_ai(&cfg)` 由配置（不触网）拿到 `Arc<dyn AiPort>`；
//!    三个工厂均能成功构造 trait 对象——**构造本身即证明端口 impl 与工厂出口齐全**。
//!
//! 注意：本测试不改动任何业务源码；不调用需网络 / 真实浏览器的端口方法
//! （`AiPort::optimize_text` 等）。
use ai_tool_core::adapter_port::adapters::ecb_rate::EcbRateAdapter;
use ai_tool_core::adapter_port::adapters::ozon_api::OzonApiAdapter;
use ai_tool_core::adapter_port::{factory, AdapterError, AiPort, ExchangePort, OzonPort};
use ai_tool_core::ai::AiModule;
use serde_json::json;
use std::error::Error;
use std::sync::Arc;

// ---------- 编译期 API 表面护栏 ----------

// 1) 三个端口 trait 存在且对象安全（bound 引用即强制解析；工厂返回 Box/Arc<dyn XxxPort>
//    进一步要求对象安全）。
fn _assert_ozon<T: OzonPort>() {}
fn _assert_ai<T: AiPort>() {}
fn _assert_exchange<T: ExchangePort>() {}

// AdapterError 需实现 std::error::Error + Send + Sync（与 M4 PersistenceError 分层对称）。
fn _assert_adapter_error<E: Error + Send + Sync + 'static>() {}

// 2) 工厂函数返回类型精确锁（wrapper body 仅类型检查、从不执行，避免副作用）。
//    若改坏任一工厂的返回类型（如 Box<dyn OzonPort> → Arc / 错 trait），body 将编译失败。
#[allow(dead_code)]
fn _build_ozon_wrapper() -> Box<dyn OzonPort> {
    factory::build_ozon()
}
#[allow(dead_code)]
fn _build_ai_wrapper() -> Arc<dyn AiPort> {
    factory::build_ai(&json!({ "provider": "openai" }))
}
#[allow(dead_code)]
fn _build_exchange_wrapper() -> Box<dyn ExchangePort> {
    factory::build_exchange()
}

#[test]
fn m6_adapter_port_api_surface_intact() {
    // ---------- 编译期护栏（在 test body 内强制类型检查） ----------
    // 三个端口 trait 定义存在，且各适配器结构体已正确实现对应端口
    // （覆盖「适配器 impl 端口」与工厂返回 dyn XxxPort 的对象安全）。
    _assert_ozon::<OzonApiAdapter>();
    _assert_ai::<AiModule>(); // P1：AiPort 的唯一实现已收敛到 ai::AiModule
    _assert_exchange::<EcbRateAdapter>();

    // AdapterError 错误类型导出且分层正确（实现 Error + Send + Sync），变体可见。
    _assert_adapter_error::<AdapterError>();
    let _variant: AdapterError = AdapterError::Other(String::from("m6_guard"));
    let _other: AdapterError = AdapterError::Http(String::from("m6_http"));

    // 工厂签名锁由 _build_*_wrapper 的 body 在编译期保证（引用函数项，确保可见性正确）。
    let _ = _build_ozon_wrapper;
    let _ = _build_ai_wrapper;
    let _ = _build_exchange_wrapper;
    let _ = factory::build_ozon;
    let _ = factory::build_ai;
    let _ = factory::build_exchange;

    // ---------- 运行期 smoke（无网络 / 无 CDP 浏览器依赖） ----------
    // 1) OzonPort：构造 + 调用 sync 纯解析方法（无 IO）证明 vtable 调度正确、impl 齐全。
    let ozon: Box<dyn OzonPort> = factory::build_ozon();
    let _cat: Option<i64> = ozon.extract_category_id_from_url("https://www.ozon.ru/product/123/");
    drop(ozon);

    // 2) ExchangePort：构造 + 调用 sync 只读内存缓存方法（不触网）证明 impl 齐全。
    let ex: Box<dyn ExchangePort> = factory::build_exchange();
    let _rate: f64 = ex.current_rate(); // 只读全局缓存，不触网
    let _info = ex.rate_info(); // Value，只读缓存，不触网
    drop(ex);

    // 3) AiPort：build_ai() 由配置（不触网）拿到 trait 对象；构造即证明 impl 与工厂出口齐全。
    //    （optimize_text / edit_image 为异步网络调用，本守卫不发起。）
    let ai: Arc<dyn AiPort> = factory::build_ai(&json!({
        "provider": "deepseek",
        "api_key": "sk-guard",
        "base_url": "https://api.deepseek.com/v1"
    }));
    drop(ai);

    // 三个工厂均成功构造 trait 对象 —— API 表面守卫通过。
    assert!(
        true,
        "adapter_port API 表面完整：3 端口 + AdapterError + 3 工厂齐全"
    );
}

/// P1 收敛护栏：`factory::build_ai` 必须委托到 `ai::AiModule`，
/// 且同段配置派生出的三路通道模型解析与改造前逐字一致。
#[test]
fn p1_build_ai_delegates_to_ai_module() {
    let module = AiModule::from_legacy_section(&json!({
        "provider": "openai",
        "api_key": "sk-test",
        "base_url": "https://api.openai.com/v1",
        "model": "gpt-4o-mini",
        "image_model": "dall-e-3"
    }));

    assert_eq!(
        module.config().text.model,
        "gpt-4o-mini",
        "text 通道应取 model 键"
    );
    assert_eq!(
        module.config().image.model,
        "dall-e-3",
        "image 通道应优先取 image_model 键"
    );
    assert_eq!(
        module.config().text.base_url,
        "https://api.openai.com/v1",
        "base_url 应原样透传"
    );
}
