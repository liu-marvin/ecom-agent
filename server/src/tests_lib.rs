//! `lib.rs` 中 `mod tests` 的测试代码。
//!
//! 从生产文件抽出，避免实现与测试混排；模块内 `use super::*;` 指向原生产模块，
//! 语义与抽出前一致。

// ---------------- 未迁移单测（领域/适配模块与 create_task 契约） ----------------
//
// 以下测试直接验证 crate 级领域/适配模块（config / logistics / rule_engine /
// collectors）与 create_task 契约，不属于某个被迁出的服务，故保留在 lib.rs。

use super::*;
use serde_json::json;

// 串行持有环境变量锁，避免并发改环境变量竞态（与 maozi 路径覆盖测试互斥）。
static ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// 插件路径解析（config::maozi_plugin_path）返回 Ok（默认硬编码路径存在且含 manifest.json）。
#[test]
fn test_maozi_plugin_path_default() {
    // 与 env 覆盖测试互斥：串行持有 ENV_LOCK，避免并发改环境变量互相干扰。
    let _g = ENV_LOCK.lock().unwrap();
    // 清除环境变量，确保走默认/配置路径（不强制等于硬编码值，避免测试机 config.json 干扰）
    std::env::remove_var("MAOZI_PLUGIN_PATH");
    let p = config::maozi_plugin_path();
    assert!(p.is_ok(), "maozi_plugin_path 应至少返回默认路径: {:?}", p);
    assert!(!p.unwrap().is_empty());
}

/// 环境变量 MAOZI_PLUGIN_PATH 应覆盖默认/配置路径（设计 §1.1 优先级 env > config > 默认）。
/// 与 default 测试共用 ENV_LOCK 串行化，避免并发改环境变量竞态。
/// 由于改为必须加载有效插件，临时目录需包含 manifest.json。
#[test]
fn test_maozi_plugin_path_env_override() {
    let _g = ENV_LOCK.lock().unwrap();
    let override_path = "/tmp/my-maozi-plugin-override-env";
    // 准备有效的临时插件目录（含 manifest.json）
    let _ = std::fs::create_dir_all(override_path);
    let _ = std::fs::write(
        std::path::Path::new(override_path).join("manifest.json"),
        r#"{"name":"test-ext","version":"1.0"}"#,
    );
    std::env::set_var("MAOZI_PLUGIN_PATH", override_path);
    let p = config::maozi_plugin_path();
    std::env::remove_var("MAOZI_PLUGIN_PATH");
    let _ = std::fs::remove_dir_all(override_path);
    assert_eq!(
        p.as_deref(),
        Ok(override_path),
        "MAOZI_PLUGIN_PATH 应优先于默认/配置路径"
    );
}

/// logistics::calculate 直接调用：验证体积重量命中场景（OGL 标准大件按 max(实重,体积重)）。
#[test]
fn test_logistics_calculate_volumetric() {
    let res = logistics::calculate("ogl", "ogl_big", 0.2, 30.0, 20.0, 20.0);
    assert_eq!(res["ok"].as_bool(), Some(true));
    // 体积重量 = 30*20*20/12000 = 1.0 kg > 0.2 kg
    // OGL 官方 ogl_big: fixed=34.82, per_kg=16.4
    // 运费 = 34.82 + 1.0 * 16.4 = 51.22
    let freight = res.get("freight").and_then(|v| v.as_f64()).unwrap_or(0.0);
    assert!(
        (freight - 51.22).abs() < 1e-6,
        "应返回 51.22，实际 {}",
        freight
    );
    assert_eq!(res["used_volumetric"].as_bool(), Some(true));
}

/// logistics::calculate：OGL「按实际重量」评分组，即使体积重更大也不取体积重。
#[test]
fn test_logistics_calculate_physical_weight_basis() {
    // 50*40*30/12000 = 5.0 kg 体积重 > 实重 0.5 kg，但 ogl_small 按实际重量计费
    let res = logistics::calculate("ogl", "ogl_small", 0.5, 50.0, 40.0, 30.0);
    assert_eq!(res["ok"].as_bool(), Some(true));
    // OGL 官方 ogl_small: fixed=15.48, per_kg=24.2 → 15.48 + 0.5*24.2 = 27.58
    let freight = res.get("freight").and_then(|v| v.as_f64()).unwrap_or(0.0);
    assert!(
        (freight - 27.58).abs() < 1e-6,
        "按实际重量应返回 27.58，实际 {}",
        freight
    );
    assert_eq!(res["used_volumetric"].as_bool(), Some(false));
}

/// logistics 尾程计价：当前仅有 OGL（Ozon Global Logistics）一种物流商，
/// 其官方费率已为门到门全含，包含俄罗斯境内尾程派送费用。
/// 因此 calculate_tail 应返回 0 运费和提示信息（不再依赖配置）。
#[test]
fn test_logistics_calculate_tail_no_dimensions() {
    // 直接调用公共 API，不再依赖测试配置
    let res = logistics::calculate_tail(2.0, 0.0, 0.0, 0.0, "Москва");
    assert_eq!(res["ok"].as_bool(), Some(true));
    // OGL 官方费率已包含尾程，不再单独计算
    let freight = res.get("freight").and_then(|v| v.as_f64()).unwrap_or(0.0);
    assert!(
        freight.abs() < 1e-6,
        "OGL 已含尾程，应返回 0，实际 {}",
        freight
    );
    assert_eq!(res.get("message").and_then(|v| v.as_str()), Some("当前物流商为 OGL（Ozon Global Logistics），官方费率已为门到门全含，包含俄罗斯境内尾程派送费用，无需单独计算尾程运费。"));
}

// ---------------- rule_matches shipping_mode 匹配单测 ----------------

/// 辅助函数：构造一个最小化的 RawOzonItem，仅设置 shipping_mode 字段。
fn make_item_with_shipping_mode(mode: &str) -> collectors::RawOzonItem {
    collectors::RawOzonItem {
        sku: 0,
        skus: vec![],
        title: String::new(),
        url: String::new(),
        image: String::new(),
        images: Vec::new(),
        price: 0.0,
        old_price: 0.0,
        rating: 0.0,
        review_count: 0,
        seo_url: String::new(),
        has_list_carousel: false,
        follow_lowest: 0.0,
        follow_highest: 0.0,
        follow_sellers: 0,
        follow_offers: vec![],
        weight_kg: 0.0,
        category_id: 0,
        description_category_id: 0,
        category_name: String::new(),
        length_cm: 0.0,
        width_cm: 0.0,
        height_cm: 0.0,
        brand: String::new(),
        shipping_mode: mode.to_string(),
        delivery_scope: String::new(),
        origin_country: String::new(),
        delivery_text: String::new(),
        has_cn_cross_border_seller: false,
        source_status: collectors::SourceStatus::Pending,
        plugin_weight_kg: 0.0,
        plugin_length_cm: 0.0,
        plugin_width_cm: 0.0,
        plugin_height_cm: 0.0,
        maozi: None,
        maozi_panel_state: collectors::MaoziPanelState::NotChecked,
        pdp: None,
        available_stock: -1,
    }
}

/// 辅助函数：构造仅包含 shipping_mode 规则的 Value。
fn make_rules_with_shipping_mode(mode: &str) -> Value {
    json!({ "shipping_mode": mode })
}

/// 辅助函数：将 Value 规则解析为 CustomRules。
fn parse_rules_for_test(rules: &Value) -> rule_engine::CustomRules {
    rule_engine::CustomRules::from_value(rules)
}

/// shipping_mode = "any" 时应始终匹配成功（返回 None）。
#[test]
fn test_rule_matches_shipping_mode_any() {
    let item = make_item_with_shipping_mode("FBS");
    let rules = parse_rules_for_test(&make_rules_with_shipping_mode("any"));
    assert!(
        rule_engine::rule_matches(&item, &rules).is_none(),
        "any 应匹配任意 shipping_mode"
    );
}

/// shipping_mode = "fbs" 应精确匹配 "FBS"（大小写不敏感）。
#[test]
fn test_rule_matches_shipping_mode_exact_fbs() {
    let item = make_item_with_shipping_mode("FBS");
    let rules = parse_rules_for_test(&make_rules_with_shipping_mode("fbs"));
    assert!(
        rule_engine::rule_matches(&item, &rules).is_none(),
        "fbs 应匹配 FBS"
    );
}

/// shipping_mode = "fbs" 应包含匹配 "rFBS"（复合值）。
#[test]
fn test_rule_matches_shipping_mode_contains_rfbs() {
    let item = make_item_with_shipping_mode("rFBS");
    let rules = parse_rules_for_test(&make_rules_with_shipping_mode("fbs"));
    assert!(
        rule_engine::rule_matches(&item, &rules).is_none(),
        "fbs 应包含匹配 rFBS"
    );
}

/// shipping_mode = "fbo" 应精确匹配 "FBO"。
#[test]
fn test_rule_matches_shipping_mode_exact_fbo() {
    let item = make_item_with_shipping_mode("FBO");
    let rules = parse_rules_for_test(&make_rules_with_shipping_mode("fbo"));
    assert!(
        rule_engine::rule_matches(&item, &rules).is_none(),
        "fbo 应匹配 FBO"
    );
}

/// shipping_mode = "fbm" 应精确匹配 "FBM"。
#[test]
fn test_rule_matches_shipping_mode_exact_fbm() {
    let item = make_item_with_shipping_mode("FBM");
    let rules = parse_rules_for_test(&make_rules_with_shipping_mode("fbm"));
    assert!(
        rule_engine::rule_matches(&item, &rules).is_none(),
        "fbm 应匹配 FBM"
    );
}

/// shipping_mode = "fbs" 不应匹配 "FBP"（完全不同的模式）。
#[test]
fn test_rule_matches_shipping_mode_mismatch_fbp() {
    let item = make_item_with_shipping_mode("FBP");
    let rules = parse_rules_for_test(&make_rules_with_shipping_mode("fbs"));
    assert!(
        rule_engine::rule_matches(&item, &rules).is_some(),
        "fbs 不应匹配 FBP"
    );
}

/// shipping_mode = "fbs" 不应匹配空字符串（实际 shipping_mode 为空时不过滤）。
#[test]
fn test_rule_matches_shipping_mode_empty_actual() {
    let item = make_item_with_shipping_mode("");
    let rules = parse_rules_for_test(&make_rules_with_shipping_mode("fbs"));
    assert!(
        rule_engine::rule_matches(&item, &rules).is_none(),
        "实际 shipping_mode 为空时应跳过过滤"
    );
}

/// 非法 shipping_mode 值（如 "invalid"）应视为 "any" 处理，不阻塞匹配。
#[test]
fn test_rule_matches_shipping_mode_invalid_value() {
    let item = make_item_with_shipping_mode("FBS");
    let rules = parse_rules_for_test(&make_rules_with_shipping_mode("invalid_mode"));
    // 非法值应视为 any，匹配成功（返回 None）
    assert!(
        rule_engine::rule_matches(&item, &rules).is_none(),
        "非法 shipping_mode 应视为 any"
    );
}

/// shipping_mode 规则缺失时应默认为 "any"，匹配成功。
#[test]
fn test_rule_matches_shipping_mode_missing_rule() {
    let item = make_item_with_shipping_mode("FBS");
    let rules = parse_rules_for_test(&json!({})); // 无 shipping_mode 字段
    assert!(
        rule_engine::rule_matches(&item, &rules).is_none(),
        "缺失 shipping_mode 规则时应默认 any"
    );
}

/// shipping_mode = "fbs" 应匹配小写的 "fbs"。
#[test]
fn test_rule_matches_shipping_mode_lowercase() {
    let item = make_item_with_shipping_mode("fbs");
    let rules = parse_rules_for_test(&make_rules_with_shipping_mode("fbs"));
    assert!(
        rule_engine::rule_matches(&item, &rules).is_none(),
        "fbs 应匹配小写 fbs"
    );
}

/// shipping_mode = "fbs" 应匹配混合大小写的 "Fbs"。
#[test]
fn test_rule_matches_shipping_mode_mixed_case() {
    let item = make_item_with_shipping_mode("Fbs");
    let rules = parse_rules_for_test(&make_rules_with_shipping_mode("fbs"));
    assert!(
        rule_engine::rule_matches(&item, &rules).is_none(),
        "fbs 应匹配混合大小写 Fbs"
    );
}

/// create_task 应拒绝非法自定义规则。
#[tokio::test]
async fn test_create_task_rejects_invalid_rules() {
    let payload = json!({
        "name": "测试任务",
        "custom_rules": json!({
            "price_min": 500.0,
            "price_max": 100.0,
            "shipping_mode": "invalid"
        }).to_string(),
        "target_urls": "https://ozon.ru/product/1"
    });
    let res = create_task(&payload).await;
    assert!(res.get("error").is_some(), "非法规则应返回 error");
    let err = res["error"].as_str().unwrap_or("");
    assert!(err.contains("price_min 不能大于 price_max") || err.contains("shipping_mode"));
}

/// create_task 对合法规则应正常创建（返回含 id 的对象）。
#[tokio::test]
async fn test_create_task_accepts_valid_rules() {
    let payload = json!({
        "name": "测试任务-合法规则",
        "custom_rules": json!({
            "brand_option": "brand",
            "price_min": 100.0,
            "price_max": 500.0,
            "shipping_mode": "fbs"
        }).to_string(),
        "target_urls": "https://ozon.ru/product/1"
    });
    let res = create_task(&payload).await;
    assert!(
        res.get("error").is_none(),
        "合法规则不应返回 error: {:?}",
        res.get("error")
    );
    assert!(res.get("id").is_some(), "创建成功后应返回 id");
}

// ---------------- T3-2：策略快照与全局成本快照固化 ----------------

/// 临时改写全局 pricing 段的字段，并在 `Drop` 时恢复原值。
/// 用 RAII 保证即使断言失败也不会把测试配置污染到后续用例。
struct PricingOverrideGuard {
    original: serde_json::Value,
}

impl PricingOverrideGuard {
    fn new() -> Self {
        let cfg = config::load();
        let original = cfg.get("pricing").cloned().unwrap_or_else(|| json!({}));
        Self { original }
    }

    /// 基于原始 pricing 段覆盖单个字段后写回（只写 pricing 键，不触碰其它配置段）。
    fn set_field(&self, field: &str, value: serde_json::Value) {
        let mut pricing = self.original.clone();
        pricing[field] = value;
        config::save(&json!({ "pricing": pricing }));
    }
}

impl Drop for PricingOverrideGuard {
    fn drop(&mut self) {
        config::save(&json!({ "pricing": self.original.clone() }));
    }
}

/// T3-2：新建任务应在请求体不传成本时读取全局配置，并固化策略快照与成本快照。
#[tokio::test]
async fn test_create_task_snapshots_policy_and_global_cost() {
    let guard = PricingOverrideGuard::new();
    guard.set_field("default_agent_fee", json!(77.77));

    // 旧格式最小请求：不传 platform / policy_id / 任何成本字段
    let payload = json!({
        "name": "T3-2-快照测试",
        "target_urls": "https://ozon.ru/product/1"
    });
    let res = create_task(&payload).await;
    assert!(
        res.get("error").is_none(),
        "建单不应失败: {:?}",
        res.get("error")
    );
    let id = res["id"].as_i64().expect("应返回任务 id");
    let task = get_task(id).await.expect("应能读回任务");

    // 策略快照：默认平台与默认策略，快照内容含完整策略定义
    assert_eq!(task["platform"].as_str(), Some("ozon"));
    assert_eq!(task["policy_id"].as_str(), Some("ozon-balanced-v1"));
    // 注意：db::to_json 会把以 '{' 开头的 TEXT 文本自动解析为 JSON 对象，
    // 因此读回的 policy_snapshot_json / strategy_overrides 均为对象而非字符串。
    let snapshot = task["policy_snapshot_json"]
        .as_object()
        .expect("策略快照应为 JSON 对象");
    assert_eq!(snapshot["policy_id"].as_str(), Some("ozon-balanced-v1"));
    assert!(
        snapshot["gates"].as_array().is_some_and(|g| !g.is_empty()),
        "策略快照应含门禁规则"
    );

    // 成本快照：取自全局配置而非写死默认值
    assert_eq!(task["agent_fee"].as_f64(), Some(77.77));
    assert!(
        task["strategy_overrides"]
            .as_object()
            .is_some_and(|o| o.is_empty()),
        "无覆盖时策略覆盖应为空对象"
    );
}

/// T3-2：建单后修改全局配置，历史任务的成本快照不得被污染。
#[tokio::test]
async fn test_create_task_cost_snapshot_not_polluted_by_config_change() {
    let guard = PricingOverrideGuard::new();
    guard.set_field("default_agent_fee", json!(33.33));

    let payload = json!({
        "name": "T3-2-防污染测试",
        "target_urls": "https://ozon.ru/product/1"
    });
    let res = create_task(&payload).await;
    let id = res["id"].as_i64().expect("应返回任务 id");

    // 建单后把全局配置改成另一个值
    guard.set_field("default_agent_fee", json!(99.99));
    let task = get_task(id).await.expect("应能读回任务");

    assert_eq!(
        task["agent_fee"].as_f64(),
        Some(33.33),
        "历史任务成本快照不得随全局配置变化"
    );
}

/// T3-2：旧格式请求（custom_rules 为字符串、无新策略字段）仍正常建单并拿到默认策略。
#[tokio::test]
async fn test_create_task_legacy_payload_still_works() {
    let payload = json!({
        "name": "T3-2-旧格式测试",
        "custom_rules": json!({
            "price_min": 100.0,
            "price_max": 500.0
        }).to_string(),
        "target_urls": "https://ozon.ru/product/1"
    });
    let res = create_task(&payload).await;
    assert!(
        res.get("error").is_none(),
        "旧格式建单不应失败: {:?}",
        res.get("error")
    );
    let id = res["id"].as_i64().expect("应返回任务 id");
    let task = get_task(id).await.expect("应能读回任务");
    assert_eq!(task["platform"].as_str(), Some("ozon"));
    assert_eq!(task["policy_id"].as_str(), Some("ozon-balanced-v1"));
}

/// T3-2：不存在的策略 ID 必须拒绝建单，禁止静默替换为默认均衡策略。
#[tokio::test]
async fn test_create_task_rejects_unknown_policy_id() {
    let payload = json!({
        "name": "T3-2-非法策略测试",
        "target_urls": "https://ozon.ru/product/1",
        "policy_id": "not-exist-policy"
    });
    let res = create_task(&payload).await;
    let err = res.get("error").and_then(|v| v.as_str()).unwrap_or("");
    assert!(err.contains("策略包"), "应返回清晰策略不存在错误: {err}");
    assert!(res.get("id").is_none(), "非法策略不得创建任务");
}

/// T3-2：缺省 price_basis 必须保持旧口径 collection_price，避免「运行」回退链路落到 P25。
#[tokio::test]
async fn test_create_task_default_price_basis_keeps_legacy_collection_price() {
    let payload = json!({
        "name": "T3-2-默认基准测试",
        "target_urls": "https://ozon.ru/product/1"
    });
    let res = create_task(&payload).await;
    let id = res["id"].as_i64().expect("应返回任务 id");
    let task = get_task(id).await.expect("应能读回任务");
    assert_eq!(task["price_basis"].as_str(), Some("collection_price"));
}

/// T3-2：strategy_overrides 必须经 with_overrides 写入门禁规则，而非平铺到策略顶层。
#[tokio::test]
async fn test_create_task_applies_overrides_to_snapshot() {
    let payload = json!({
        "name": "T3-2-覆盖测试",
        "target_urls": "https://ozon.ru/product/1",
        "strategy_overrides": json!({ "max_competition_count": 50 })
    });
    let res = create_task(&payload).await;
    assert!(
        res.get("error").is_none(),
        "建单不应失败: {:?}",
        res.get("error")
    );
    let id = res["id"].as_i64().expect("应返回任务 id");
    let task = get_task(id).await.expect("应能读回任务");

    let snapshot = task["policy_snapshot_json"]
        .as_object()
        .expect("策略快照应为 JSON 对象");
    // 覆盖键不得被平铺到策略顶层（那是旧实现的错误行为）
    assert!(snapshot.get("max_competition_count").is_none());
    // 覆盖值应写入 competition.count 门禁规则
    let competition = snapshot["gates"]
        .as_array()
        .and_then(|gates| {
            gates
                .iter()
                .find(|g| g["id"].as_str() == Some("red_ocean_sellers"))
        })
        .expect("应存在竞争门禁");
    assert_eq!(competition["value"]["type"].as_str(), Some("int"));
    assert_eq!(competition["value"]["value"].as_i64(), Some(50));
}
