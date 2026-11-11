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

/// logistics::calculate_tail 直接调用：未提供尺寸时按实际重量计费。
#[test]
fn test_logistics_calculate_tail_no_dimensions() {
    let res = logistics::calculate_tail(2.0, 0.0, 0.0, 0.0, "Москва");
    assert_eq!(res["ok"].as_bool(), Some(true));
    // 无尺寸，按实际重量 2.0 kg 计费：8.0 + 2.0*18.0 = 44.0
    let freight = res.get("freight").and_then(|v| v.as_f64()).unwrap_or(0.0);
    assert!(
        (freight - 44.0).abs() < 1e-6,
        "无尺寸时应返回 44.0，实际 {}",
        freight
    );
    assert_eq!(res["used_volumetric"].as_bool(), Some(false));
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
        source_status: collectors::SourceStatus::Pending,
        plugin_weight_kg: 0.0,
        plugin_length_cm: 0.0,
        plugin_width_cm: 0.0,
        plugin_height_cm: 0.0,
        maozi: None,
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
