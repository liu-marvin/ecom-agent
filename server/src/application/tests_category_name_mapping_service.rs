use super::*;
use crate::adapter_port::ai_port::AiPort;
use crate::application::category_name_matcher::{direct_decide, DirectDecision, MatchCandidate};
use crate::application::ozon_catalog::model::{CatalogNode, SOURCE_SELLER_COOKIE};

fn query() -> CategoryQuery {
    CategoryQuery {
        site_id: "site-9".to_string(),
        leaf_name: "Бабочка".to_string(),
        full_path: "Одежда > Аксессуары > Бабочка".to_string(),
        product_info: json!({"name": "Бабочка"}),
    }
}

/// 往统一类目目录塞一行叶子（测试夹具）。
fn seed_catalog(catalog: &OzonCategoryCatalogRepository, cid: i64, tid: i64, name: &str) {
    catalog
        .upsert_tree_fields(&[CatalogNode {
            description_category_id: cid,
            type_id: tid,
            parent_category_id: 0,
            depth: 0,
            is_leaf: true,
            disabled: false,
            name_ru: name.to_string(),
            name_zh: String::new(),
            path_ru: format!("Одежда > Аксессуары > {name}"),
            path_zh: String::new(),
            source: SOURCE_SELLER_COOKIE.to_string(),
        }])
        .unwrap();
}

#[test]
fn query_norm_is_russian_and_stable() {
    let q = query();
    let key = q.query_norm();
    assert!(key.contains("бабочка"));
    assert!(key.contains('|'));
    assert_eq!(key, query().query_norm(), "规范化应稳定");
    assert!(!key.contains("Б"), "应已转小写");
}

#[test]
fn cache_manual_confirm_then_hit() {
    // 用纯 repository 验证缓存语义（service 的 match_and_cache 需要 AiPort，AI 分支另测）。
    let repo = OzonCategoryRepository::in_memory();
    let q = query();
    let key = q.query_norm();
    repo.cache_put(
        &key,
        "site-9",
        &q.leaf_name,
        &q.full_path,
        "111",
        "93037",
        1.0,
        "manual",
        "[]",
        1,
    )
    .unwrap();
    let c = repo.cache_get(&key).unwrap().unwrap();
    assert_eq!(c["cid"], "111");
    assert_eq!(c["manual_confirmed"], 1);
}

#[test]
fn direct_decide_threshold_reexport_matches_matcher() {
    assert!((DIRECT_MIN_SCORE_REEXPORT - 0.90).abs() < 1e-9);
    assert!((DIRECT_MIN_MARGIN_REEXPORT - 0.10).abs() < 1e-9);
    let c = MatchCandidate {
        cid: "1".into(),
        type_ids: vec![1],
        name_ru: "x".into(),
        path_ru: "y".into(),
        score: 0.95,
    };
    assert!(matches!(direct_decide(&[c]), DirectDecision::Pass(_)));
}

#[test]
fn strip_json_fence_handles_markdown() {
    assert_eq!(
        strip_json_fence("```json\n{\"cid\":\"1\"}\n```"),
        "{\"cid\":\"1\"}"
    );
    assert_eq!(strip_json_fence("  {\"cid\":\"1\"}  "), "{\"cid\":\"1\"}");
}

// AiPort 在单测中不直接构造；AI 精排的"编造 cid 回退"逻辑通过 service 的
// resolve_type_id 与 matcher 的 direct_decide 组合覆盖（见上），真实 AI 调用走集成验证。
#[allow(dead_code)]
fn _assert_ai_port_is_dyn(_: &Arc<dyn AiPort>) {}

/// 回归：AI 鉴权失败（HTTP 401）时必须降级到本地 Top1（need_manual），
/// 不能让整个类目匹配失败——本地 JW 召回才是主路径，AI 仅作精排增强。
#[tokio::test]
async fn ai_http_401_falls_back_to_local_top1() {
    use crate::adapter_port::ai_port::{AiError as PortAiError, ImageEditRequest};
    use async_trait::async_trait;

    struct UnauthorizedAi;
    #[async_trait]
    impl AiPort for UnauthorizedAi {
        async fn optimize_text(&self, _req: TextOptimizeRequest) -> Result<String, PortAiError> {
            Err(PortAiError::RequestFailed(
                "HTTP 401: 鉴权失败：API Key 无效".to_string(),
            ))
        }
        async fn edit_image(&self, _req: ImageEditRequest) -> Result<Vec<String>, PortAiError> {
            Ok(vec![])
        }
    }

    let repo = OzonCategoryRepository::in_memory();
    let catalog = OzonCategoryCatalogRepository::in_memory();
    // 两个得分接近的候选 → 不满足直通领先 0.10 → 触发 AI 精排分支。
    seed_catalog(&catalog, 111, 93037, "Бабочка");
    seed_catalog(&catalog, 222, 93038, "Бабочки");

    let svc = CategoryNameMappingService::new(Arc::new(UnauthorizedAi), repo).with_catalog(catalog);
    let out = svc
        .match_and_cache(&query())
        .await
        .expect("AI 鉴权失败不应导致整个类目匹配失败");
    assert_eq!(out["ok"], true);
    assert_eq!(out["method"], "need_manual", "应标注本地匹配待人工确认");
    assert_eq!(out["cid"], "111", "应降级为本地 Top1 候选");
}

/// 核心回归：非人工确认的缓存**不得**直通。
///
/// 旧实现命中条件是 `manual_confirmed==1 || cid 非空`，AI 错误结果一旦写入就永久固化
/// （实测缓存里躺着 `cid=75971892, score=0.64, method=ai`）。
#[tokio::test]
async fn ai_cached_result_does_not_short_circuit() {
    use crate::adapter_port::ai_port::{AiError as PortAiError, ImageEditRequest};
    use async_trait::async_trait;

    struct UnauthorizedAi;
    #[async_trait]
    impl AiPort for UnauthorizedAi {
        async fn optimize_text(&self, _req: TextOptimizeRequest) -> Result<String, PortAiError> {
            Err(PortAiError::RequestFailed("HTTP 401".to_string()))
        }
        async fn edit_image(&self, _req: ImageEditRequest) -> Result<Vec<String>, PortAiError> {
            Ok(vec![])
        }
    }

    let repo = OzonCategoryRepository::in_memory();
    let catalog = OzonCategoryCatalogRepository::in_memory();
    seed_catalog(&catalog, 111, 93037, "Бабочка");

    let q = query();
    // 预置一条 AI 结果缓存（manual_confirmed=0），cid 是错的。
    repo.cache_put(
        &q.query_norm(),
        "site-9",
        &q.leaf_name,
        &q.full_path,
        "999",
        "1",
        0.64,
        "ai",
        "[]",
        0,
    )
    .unwrap();

    let svc = CategoryNameMappingService::new(Arc::new(UnauthorizedAi), repo).with_catalog(catalog);
    let out = svc.match_and_cache(&q).await.unwrap();

    assert_eq!(out["cached"], false, "AI 缓存不应直通，必须重新召回");
    assert_eq!(out["cid"], "111", "应命中真实候选而非缓存里的错误 cid");
}

/// 人工确认的缓存仍然直通（这是缓存唯一的存在意义）。
#[tokio::test]
async fn manual_confirmed_cache_still_short_circuits() {
    let repo = OzonCategoryRepository::in_memory();
    let catalog = OzonCategoryCatalogRepository::in_memory();
    let q = query();
    repo.cache_put(
        &q.query_norm(),
        "site-9",
        &q.leaf_name,
        &q.full_path,
        "111",
        "93037",
        1.0,
        "manual",
        "[]",
        1,
    )
    .unwrap();

    let svc = CategoryNameMappingService::with_repo(repo).with_catalog(catalog);
    let out = svc.match_and_cache(&q).await.unwrap();
    assert_eq!(out["cached"], true);
    assert_eq!(out["cid"], "111");
}

/// 类目目录为空时给出可操作提示，而非笼统失败。
#[tokio::test]
async fn empty_catalog_returns_actionable_error() {
    let repo = OzonCategoryRepository::in_memory();
    let catalog = OzonCategoryCatalogRepository::in_memory();
    let svc = CategoryNameMappingService::with_repo(repo).with_catalog(catalog);
    let err = svc.match_and_cache(&query()).await.unwrap_err();
    assert!(
        err.to_string().contains("设置页同步类目"),
        "错误文案应指向设置页: {err}"
    );
}

/// 匹配结果必须带 `type_ids`（一个 cid 可挂多个 type_id，前端据此决定是否二次选择）。
#[tokio::test]
async fn match_result_exposes_all_type_ids() {
    let repo = OzonCategoryRepository::in_memory();
    let catalog = OzonCategoryCatalogRepository::in_memory();
    // 同一 cid 挂两个 type_id。
    seed_catalog(&catalog, 111, 93037, "Бабочка");
    seed_catalog(&catalog, 111, 93038, "Бабочка");

    let svc = CategoryNameMappingService::with_repo(repo).with_catalog(catalog);
    let out = svc.match_and_cache(&query()).await.unwrap();
    let tids = out["type_ids"].as_array().expect("应返回 type_ids 数组");
    assert_eq!(tids.len(), 2, "同 cid 的两个 type_id 都应返回");
}
