//! `category_mapping_service.rs` 中 `mod tests` 的测试代码。
//!
//! 从生产文件抽出，避免实现与测试混排；模块内 `use super::*;` 指向原生产模块，
//! 语义与抽出前一致。

use super::*;
use crate::ai::prompt::builtin::SYSTEM_CATEGORY_RECOMMEND_SOURCE;

// ── P3 收口项 C：system + user 均出自 registry ──

/// 契约：system 取自内置 prompt，user 由 `USER_CATEGORY_RECOMMEND_SOURCE`
/// 渲染而来（模板是 `{source_category}`，故渲染结果等于原文）。
///
/// 后半句正是「行为不变」的凭据：P3 前 `original` 就是 `source_category` 原文。
#[test]
fn test_build_recommend_request_pulls_both_sides_from_registry() {
    let req = build_recommend_request("运动鞋").expect("内置 prompt 必然存在");
    assert_eq!(
        req.system.as_deref(),
        Some(SYSTEM_CATEGORY_RECOMMEND_SOURCE),
        "system 必须取自 registry"
    );
    assert_eq!(req.original, "运动鞋", "user 渲染结果应与 P3 前逐字一致");
    assert_eq!(req.field, FIELD_CATEGORY_MAPPING);
    assert_eq!(req.context, json!({}));
}

/// 两条类目 prompt 极易混用：这里必须是「中文类目名」那条，不是商品类目那条。
#[test]
fn test_build_recommend_request_uses_source_variant_prompt() {
    let req = build_recommend_request("水杯").unwrap();
    let system = req.system.unwrap_or_default();
    assert!(system.contains("请将中文类目名映射到"), "{}", system);
    assert!(
        !system.contains("请将商品类目映射到"),
        "不得错用 ID_CATEGORY_RECOMMEND"
    );
}

/// 类目名里带大括号时不得被当成占位符二次替换。
#[test]
fn test_build_recommend_request_keeps_braces_in_category_name() {
    let req = build_recommend_request("促销{name}专区").unwrap();
    assert_eq!(req.original, "促销{name}专区");
}

#[test]
fn test_parse_category_json_pure_object() {
    let v = parse_category_json(r#"{"description_category_id":123,"type_id":45,"confidence":0.9}"#);
    assert!(v.is_object(), "纯 JSON 应解析为对象: {:?}", v);
    assert_eq!(v["description_category_id"].as_i64(), Some(123));
    assert_eq!(v["type_id"].as_i64(), Some(45));
    assert!((v["confidence"].as_f64().unwrap_or(0.0) - 0.9).abs() < 1e-9);
}

#[test]
fn test_parse_category_json_markdown_fenced() {
    let text = "```json\n{\"description_category_id\":123,\"type_id\":45,\"confidence\":0.9}\n```";
    let v = parse_category_json(text);
    assert!(v.is_object(), "markdown 包裹的 JSON 应解析成功: {:?}", v);
    assert_eq!(v["description_category_id"].as_i64(), Some(123));
    assert_eq!(v["type_id"].as_i64(), Some(45));
}

#[test]
fn test_parse_category_json_with_surrounding_noise() {
    let text =
        "好的，结果：\n{\"description_category_id\":7,\"type_id\":8,\"confidence\":0.5}\n以上。";
    let v = parse_category_json(text);
    assert!(v.is_object(), "前后带噪声的 JSON 应解析成功: {:?}", v);
    assert_eq!(v["description_category_id"].as_i64(), Some(7));
    assert_eq!(v["type_id"].as_i64(), Some(8));
    assert!((v["confidence"].as_f64().unwrap_or(0.0) - 0.5).abs() < 1e-9);
}

// ── P2 · 上下文化类目推荐（recommend_contextual） ──

use crate::adapter_port::ai_port::{AiError as PortAiError, AiPort, ImageEditRequest};
use crate::ai::prompt::ID_CATEGORY_RECOMMEND_CONTEXTUAL;
use crate::application::ozon_catalog::model::{CatalogNode, SOURCE_SELLER_API};
use crate::persistence::repositories::ozon_category_catalog_repository::OzonCategoryCatalogRepository;
use async_trait::async_trait;

/// Stub AiPort：返回固定文本。
struct StubAiPort {
    response: String,
}

#[async_trait]
impl AiPort for StubAiPort {
    async fn optimize_text(&self, _req: TextOptimizeRequest) -> Result<String, PortAiError> {
        Ok(self.response.clone())
    }
    async fn edit_image(&self, _req: ImageEditRequest) -> Result<Vec<String>, PortAiError> {
        Ok(vec![])
    }
}

/// 构造内存类目目录 repo（预置行）。
fn make_category_repo(nodes: Vec<CatalogNode>) -> OzonCategoryCatalogRepository {
    let repo = OzonCategoryCatalogRepository::in_memory();
    repo.upsert_tree_fields(&nodes).unwrap();
    repo
}

/// 保温杯类目候选（叶子带 type_id）。
fn category_rows_fixture() -> Vec<CatalogNode> {
    vec![
        CatalogNode {
            description_category_id: 17027813,
            type_id: 94024,
            parent_category_id: 0,
            depth: 0,
            is_leaf: true,
            disabled: false,
            name_zh: "保温杯".to_string(),
            name_ru: "Термос".to_string(),
            path_zh: "家居/厨房/保温杯".to_string(),
            path_ru: "Дом/Кухня/Термос".to_string(),
            source: SOURCE_SELLER_API.to_string(),
        },
        CatalogNode {
            description_category_id: 17027814,
            type_id: 94025,
            parent_category_id: 0,
            depth: 0,
            is_leaf: true,
            disabled: false,
            name_zh: "旅行杯".to_string(),
            name_ru: "Дорожная кружка".to_string(),
            path_zh: "家居/厨房/旅行杯".to_string(),
            path_ru: "Дом/Кухня/Дорожная кружка".to_string(),
            source: SOURCE_SELLER_API.to_string(),
        },
        CatalogNode {
            description_category_id: 17027815,
            type_id: 0,
            parent_category_id: 0,
            depth: 0,
            is_leaf: false,
            disabled: false,
            name_zh: "水壶".to_string(),
            name_ru: "Чайник".to_string(),
            path_zh: "家居/厨房/水壶".to_string(),
            path_ru: "Дом/Кухня/Чайник".to_string(),
            source: SOURCE_SELLER_API.to_string(),
        },
    ]
}

/// 从商品信息提取关键词（P2 辅助函数）。
#[test]
fn test_extract_keywords_from_product_info() {
    let product_info = json!({
        "name": "316不锈钢保温杯 500ml",
        "category_name": "厨房用品",
        "description": "轻便防漏，适合户外旅行"
    });
    let kws = extract_keywords(&product_info);
    // 完整 token。
    assert!(
        kws.contains(&"316不锈钢保温杯".to_string()),
        "应包含完整商品名: {:?}",
        kws
    );
    assert!(
        kws.contains(&"厨房用品".to_string()),
        "应包含类目词: {:?}",
        kws
    );
    // 中文 token 的尾部 n-gram：能拆出「保温杯」供 LIKE 匹配候选行。
    assert!(
        kws.contains(&"保温杯".to_string()),
        "应包含末 3 字符 n-gram: {:?}",
        kws
    );
    assert!(
        kws.contains(&"钢保温杯".to_string()),
        "应包含末 4 字符 n-gram: {:?}",
        kws
    );
    assert!(kws.len() <= 20, "关键词数量应受限: {:?}", kws);
}

/// recommend_contextual 正常路径：stub 返回固定 candidates → 解析、校验、排序。
#[tokio::test]
async fn test_recommend_contextual_parses_and_sorts() {
    let repo = make_category_repo(category_rows_fixture());
    // 模型返回乱序 candidates（含候选集内的 id）。
    let stub = StubAiPort {
        response: r#"{
            "candidates": [
                {"description_category_id": 17027815, "type_id": 0, "confidence": 0.65, "name_zh": "水壶"},
                {"description_category_id": 17027813, "type_id": 94024, "confidence": 0.92, "name_zh": "保温杯"},
                {"description_category_id": 17027814, "type_id": 94025, "confidence": 0.78, "name_zh": "旅行杯"}
            ]
        }"#
        .to_string(),
    };
    let svc = CategoryMappingService::new(Arc::new(stub)).with_category_repo(repo);
    // 名称覆盖 3 个候选关键词（保温杯/旅行杯/水壶），确保候选集含全部 3 行。
    let product_info = json!({"name": "保温杯 旅行杯 水壶", "description": "316 不锈钢"});
    let result = svc
        .recommend_contextual(&product_info, &json!({}))
        .await
        .unwrap();

    let candidates = result["candidates"].as_array().unwrap();
    assert_eq!(candidates.len(), 3);
    // 按 confidence 降序：0.92 > 0.78 > 0.65。
    assert_eq!(
        candidates[0]["description_category_id"].as_i64(),
        Some(17027813)
    );
    assert_eq!(candidates[0]["confidence"].as_f64().unwrap(), 0.92);
    assert_eq!(candidates[0]["name_zh"].as_str(), Some("保温杯"));
    assert_eq!(
        candidates[1]["description_category_id"].as_i64(),
        Some(17027814)
    );
    assert_eq!(
        candidates[2]["description_category_id"].as_i64(),
        Some(17027815)
    );
}

/// 防编造：模型返回候选集之外的 id 必须被过滤，只保留合法候选。
#[tokio::test]
async fn test_recommend_contextual_rejects_fabricated_id() {
    let repo = make_category_repo(category_rows_fixture());
    // 模型编造 99999999（不在候选集）。
    let stub = StubAiPort {
        response: r#"{
            "candidates": [
                {"description_category_id": 99999999, "type_id": 1, "confidence": 0.99, "name_zh": "编造类目"},
                {"description_category_id": 17027813, "type_id": 94024, "confidence": 0.91, "name_zh": "保温杯"}
            ]
        }"#
        .to_string(),
    };
    let svc = CategoryMappingService::new(Arc::new(stub)).with_category_repo(repo);
    let result = svc
        .recommend_contextual(&json!({"name": "保温杯"}), &json!({}))
        .await
        .unwrap();

    let candidates = result["candidates"].as_array().unwrap();
    assert_eq!(candidates.len(), 1, "编造 ID 应被过滤");
    assert_eq!(
        candidates[0]["description_category_id"].as_i64(),
        Some(17027813)
    );
}

/// 全部被过滤（模型全部编造）→ 报错。
#[tokio::test]
async fn test_recommend_contextual_all_fabricated_errors() {
    let repo = make_category_repo(category_rows_fixture());
    let stub = StubAiPort {
        response: r#"{
            "candidates": [
                {"description_category_id": 1, "type_id": 1, "confidence": 0.9, "name_zh": "x"},
                {"description_category_id": 2, "type_id": 2, "confidence": 0.8, "name_zh": "y"}
            ]
        }"#
        .to_string(),
    };
    let svc = CategoryMappingService::new(Arc::new(stub)).with_category_repo(repo);
    let err = svc
        .recommend_contextual(&json!({"name": "保温杯"}), &json!({}))
        .await
        .unwrap_err();
    assert!(err.message().contains("合法候选"), "{}", err.message());
}

/// 类目目录未同步（空表）→ 报错而非静默返回空。
#[tokio::test]
async fn test_recommend_contextual_empty_tree_errors() {
    let repo = make_category_repo(vec![]);
    let stub = StubAiPort {
        response: r#"{"candidates": []}"#.to_string(),
    };
    let svc = CategoryMappingService::new(Arc::new(stub)).with_category_repo(repo);
    let err = svc
        .recommend_contextual(&json!({"name": "保温杯"}), &json!({}))
        .await
        .unwrap_err();
    assert!(
        err.message().contains("设置页同步类目"),
        "{}",
        err.message()
    );
}

/// 模型返回的 name_zh 为空时，从候选行补齐（保证与候选一致）。
#[tokio::test]
async fn test_recommend_contextual_fills_name_from_candidate() {
    let repo = make_category_repo(category_rows_fixture());
    // 模型没给 name_zh。
    let stub = StubAiPort {
        response: r#"{
            "candidates": [
                {"description_category_id": 17027813, "type_id": 0, "confidence": 0.9, "name_zh": ""}
            ]
        }"#
        .to_string(),
    };
    let svc = CategoryMappingService::new(Arc::new(stub)).with_category_repo(repo);
    let result = svc
        .recommend_contextual(&json!({"name": "保温杯"}), &json!({}))
        .await
        .unwrap();
    let c = &result["candidates"][0];
    assert_eq!(
        c["name_zh"].as_str(),
        Some("保温杯"),
        "name_zh 应从候选行补齐"
    );
    // type_id 未给时也从候选行补齐（94024）。
    assert_eq!(c["type_id"].as_i64(), Some(94024));
}

/// contextual prompt 已注册且进自检清单。
#[test]
fn test_contextual_prompt_registered_and_required() {
    let reg = crate::ai::prompt::registry();
    let p = reg.builtin_get(ID_CATEGORY_RECOMMEND_CONTEXTUAL).unwrap();
    assert_eq!(p.capability, crate::ai::prompt::PromptCapability::Text);
    assert!(
        crate::ai::prompt::REQUIRED_PROMPT_IDS.contains(&ID_CATEGORY_RECOMMEND_CONTEXTUAL),
        "新 prompt 必须进 REQUIRED_PROMPT_IDS（启动自检）"
    );
}

// ── Bug 修复：recommend 在 AI 未返回 / manual 缺 type_id 时从类目树兜底补齐 ──

/// AI 未返回 type_id（type_id: 0）时，service 应从注入的类目树补齐为非 0。
#[tokio::test]
async fn test_recommend_fills_type_id_from_tree_when_ai_omits() {
    let _guard = crate::tests_support::CONFIG_DB_LOCK.lock().unwrap();
    crate::tests_support::setup_test_db();
    let repo = make_category_repo(category_rows_fixture());
    // 模型返回 description_category_id 但未给 type_id。
    let stub = StubAiPort {
        response: r#"{"description_category_id": 17027813, "type_id": 0, "confidence": 0.9}"#
            .to_string(),
    };
    let svc = CategoryMappingService::new(Arc::new(stub)).with_category_repo(repo);
    let result = svc.recommend("ZTEST_AI_OMITS").await;
    assert_eq!(result["ok"].as_bool(), Some(true));
    assert_eq!(result["source"].as_str(), Some("ai"));
    let m = &result["mapping"];
    assert_eq!(m["description_category_id"].as_i64(), Some(17027813));
    assert_eq!(
        m["type_id"].as_i64(),
        Some(94024),
        "AI 未返回 type_id 时应从类目树补齐"
    );
}

/// AI 返回了有效的 type_id 时，应被保留（不覆盖）。
#[tokio::test]
async fn test_recommend_keeps_type_id_when_ai_provides() {
    let _guard = crate::tests_support::CONFIG_DB_LOCK.lock().unwrap();
    crate::tests_support::setup_test_db();
    let repo = make_category_repo(category_rows_fixture());
    let stub = StubAiPort {
        response: r#"{"description_category_id": 17027813, "type_id": 999, "confidence": 0.9}"#
            .to_string(),
    };
    let svc = CategoryMappingService::new(Arc::new(stub)).with_category_repo(repo);
    let result = svc.recommend("ZTEST_AI_PROVIDES").await;
    assert_eq!(
        result["mapping"]["type_id"].as_i64(),
        Some(999),
        "AI 提供的 type_id 应被保留"
    );
}

/// category_mappings 中已存在 manual_confirmed=1 但 type_id=0 的映射，
/// recommend 返回时应从类目树补齐 type_id，并持久化回 DB。
#[tokio::test]
async fn test_recommend_manual_mapping_fills_type_id_from_tree() {
    let _guard = crate::tests_support::CONFIG_DB_LOCK.lock().unwrap();
    crate::tests_support::setup_test_db();
    let repo = make_category_repo(category_rows_fixture());
    // 模拟：表中已存在一条 manual_confirmed=1 但 type_id=0 的映射。
    let mapping = json!({
        "source_category": "ZTEST_MANUAL_缺type_id",
        "description_category_id": 17027813,
        "type_id": 0,
        "confidence": 1.0,
        "manual_confirmed": true,
    });
    RusqliteCategoryMappingRepository::upsert(&mapping)
        .await
        .expect("写入测试映射");
    // Stub 不返回任何内容（命中 manual 映射，不会走到 AI 分支）。
    let svc = CategoryMappingService::new(Arc::new(StubAiPort {
        response: String::new(),
    }))
    .with_category_repo(repo);
    let result = svc.recommend("ZTEST_MANUAL_缺type_id").await;
    assert_eq!(result["ok"].as_bool(), Some(true));
    assert_eq!(result["source"].as_str(), Some("manual"));
    let m = &result["mapping"];
    assert_eq!(m["description_category_id"].as_i64(), Some(17027813));
    assert_eq!(
        m["type_id"].as_i64(),
        Some(94024),
        "manual_confirmed 但缺 type_id 时应从类目树补齐"
    );
    // 补齐结果应已持久化到 DB，后续读取同样带 type_id。
    let persisted = RusqliteCategoryMappingRepository::find_by_source("ZTEST_MANUAL_缺type_id")
        .await
        .expect("读取测试映射")
        .expect("映射应存在");
    assert_eq!(persisted["type_id"].as_i64(), Some(94024));
}
