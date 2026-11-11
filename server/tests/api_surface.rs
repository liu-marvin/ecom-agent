//! 回归护栏：M2 重构（lib.rs 上帝模块按用例拆进 application/ 11 个服务 + 薄委托 shim）后，
//! crate 根公共 API 表面未被破坏。
//!
//! 设计依据：docs/refactor_m2_design.md §3.2「REST 契约不变」与 §9.6「main.rs 的
//! `use ai_tool_core as core; core::xxx` 调用不变」。本测试为「纯搬运、行为等价」留一道护栏：
//!
//! 1) 编译期解析：引用所有被迁移函数的 pub 名字与签名。若重构改坏了任意一项的
//!    可见性或签名（例如把 shim 改成私有、改了参数类型），本测试将无法编译，立即暴露回归。
//! 2) 运行期 smoke：仅调用两个不依赖外部资源（无 SQLite / 无网络）的 shim——
//!    `config_get()`（纯配置读取）与 `logistics_price()`（纯运费计算，返回含 ok 字段），
//!    确认 shim → application::*_service → 底层模块的调用链在重构后仍可正常返回。
//!
//! 注意：本测试不改动任何业务源码；若某 smoke 需要外部资源而当前环境不满足，应标注跳过原因，
//! 而非为通过而削弱断言。
use ai_tool_core::*;
use serde_json::Value;

#[test]
fn crate_root_public_api_surface_intact() {
    // ---------- 编译期解析护栏（仅取函数项引用，不执行，证明名字/可见性仍在） ----------
    // M1（Full）后：原 16 个 sync shim 已翻为 async（D2 闭环要求，见 docs/refactor_m1_design.md
    // §1.2）。async fn 返回 opaque Future，无法在此命名具体类型，故仅取函数项引用——名字/
    // 可见性仍在即证明 REST 契约符号未被破坏；若 M1 改坏任一符号（改私有/改名），下方引用
    // 将编译失败，立即暴露回归。其余 logistics_*/config_*/extract_category_id_from_url 等
    // 不含 Tier B db:: 的 shim 仍保持 sync，继续精确绑定 fn 指针类型（见下方）。
    let _ = create_task;
    let _ = list_tasks;
    let _ = get_task;
    let _ = copy_task;
    let _ = delete_task;
    let _ = list_products;
    let _ = delete_product;
    let _ = clear_products;
    let _ = export_products;
    let _ = get_sources;
    let _ = select_source;
    let _ = delete_source;
    let _ = clear_sources;
    let _ = list_shops;
    let _ = create_shop;
    let _ = delete_shop;
    let _ = logistics_providers as fn() -> Value;
    let _ = get_logistics_config as fn() -> Value;
    let _ = save_logistics_config as fn(&Value) -> Value;
    let _ = logistics_price as fn(&str, &str, f64, f64, f64, f64) -> Value;
    let _ = logistics_tail_price as fn(f64, f64, f64, f64, &str) -> Value;
    let _ = extract_category_id_from_url as fn(&str) -> Option<i64>;
    let _ = config_get as fn() -> Value;
    let _ = config_set as fn(&Value) -> Value;

    // 异步 shim：async fn 返回 opaque future，无法在此命名其具体类型；
    // 仅取函数项引用以证明名字/可见性仍在。其签名由 main.rs 的编译共同保证。
    let _ = stop_task;
    let _ = run_task;
    let _ = run_source_collection;
    let _ = add_source;
    let _ = update_pricing;
    let _ = list_product;
    let _ = batch_list;
    let _ = ozon_commission_rate;
    let _ = llm_optimize_api;

    // ---------- 运行期 smoke（仅调用无外部资源依赖的 shim） ----------
    // 1) config_get：纯配置读取（config::load），不触 DB / 网络。
    let cfg = config_get();
    assert!(cfg.is_object(), "config_get() 应返回配置对象而非 null/错误");
    assert!(
        cfg.get("llm").is_some() && cfg.get("ozon").is_some(),
        "config_get() 返回结构应含 llm / ozon 段"
    );

    // 2) logistics_price：纯运费计算（logistics::calculate），无 DB / 网络，返回含 ok 字段。
    let lp = logistics_price("ogl", "ogl_big", 0.2, 30.0, 20.0, 20.0);
    assert_eq!(
        lp.get("ok").and_then(|v| v.as_bool()),
        Some(true),
        "logistics_price() 应返回 ok=true（shim→LogisticsService→logistics::calculate 调用链正常）"
    );
}
