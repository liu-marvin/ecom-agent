//! `listing_optimize_service.rs` 中 `mod tests` 的测试代码。
//!
//! 从生产文件抽出，避免实现与测试混排；模块内 `use super::*;` 指向原生产模块，
//! 语义与抽出前一致。

use super::*;
use crate::ai::provider::{ChatResponse, VisionResponse};
use crate::application::ozon_catalog::model::{CatalogNode, SOURCE_SELLER_API};
use crate::persistence::repositories::ozon_category_catalog_repository::OzonCategoryCatalogRepository;

// ── Stub provider ──

struct StubTextProvider {
    /// 按 field 返回内容（field 在 CallContext 中，测试通过 ai_prompt_logs 不易断言，
    /// 这里用简单计数器/顺序表）。
    responses: Vec<String>,
    cursor: std::sync::Mutex<usize>,
}

#[async_trait]
impl TextProvider for StubTextProvider {
    async fn complete(&self, _req: ChatRequest) -> Result<ChatResponse, AiError> {
        let mut cur = self.cursor.lock().unwrap();
        let idx = (*cur).min(self.responses.len().saturating_sub(1));
        *cur += 1;
        Ok(ChatResponse {
            content: self.responses[idx].clone(),
            raw: json!({}),
        })
    }
}

struct StubVisionProvider {
    response: String,
}

#[async_trait]
impl VisionProvider for StubVisionProvider {
    async fn analyze(&self, _req: VisionRequest) -> Result<VisionResponse, AiError> {
        Ok(VisionResponse {
            content: self.response.clone(),
            raw: json!({}),
        })
    }
}

struct StubAiPort {
    /// 按调用次数返回文本（顺序：category → attributes → params）。
    responses: Vec<String>,
    cursor: std::sync::Mutex<usize>,
}

#[async_trait]
impl crate::adapter_port::ai_port::AiPort for StubAiPort {
    async fn optimize_text(
        &self,
        _req: crate::adapter_port::ai_port::TextOptimizeRequest,
    ) -> Result<String, crate::adapter_port::ai_port::AiError> {
        let mut cur = self.cursor.lock().unwrap();
        let idx = (*cur).min(self.responses.len().saturating_sub(1));
        *cur += 1;
        Ok(self.responses[idx].clone())
    }
    async fn edit_image(
        &self,
        _req: crate::adapter_port::ai_port::ImageEditRequest,
    ) -> Result<Vec<String>, crate::adapter_port::ai_port::AiError> {
        Ok(vec![])
    }
}

// ── 构造辅助 ──

fn make_category_service(
    ai: Arc<dyn crate::adapter_port::ai_port::AiPort>,
) -> CategoryMappingService {
    // 预置 2 个候选类目到内存类目目录，便于 recommend_contextual 命中。
    let repo = OzonCategoryCatalogRepository::in_memory();
    repo.upsert_tree_fields(&[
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
    ])
    .unwrap();
    CategoryMappingService::new(ai).with_category_repo(repo)
}

fn make_attributes_service(
    ai: Arc<dyn crate::adapter_port::ai_port::AiPort>,
) -> AttributeFillService {
    AttributeFillService::new(ai)
}

fn make_service(
    text_responses: Vec<String>,
    ai_responses: Vec<String>,
    vision_enabled: bool,
    _use_vision: bool,
) -> (ListingOptimizeService, Arc<MemoryOptimizeRunStore>) {
    let store = Arc::new(MemoryOptimizeRunStore::new());
    let text = Arc::new(StubTextProvider {
        responses: text_responses,
        cursor: std::sync::Mutex::new(0),
    });
    let vision = Arc::new(StubVisionProvider {
        response: r#"{"selling_points":["保温12小时"],"audience":["上班族"],"pain_points":["重"],"advantages":["轻便"],"visual_summary":"白色保温杯","keywords":["термос","кружка"]}"#
            .to_string(),
    });
    let ai: Arc<dyn crate::adapter_port::ai_port::AiPort> = Arc::new(StubAiPort {
        responses: ai_responses,
        cursor: std::sync::Mutex::new(0),
    });
    let category = make_category_service(ai.clone());
    let attributes = make_attributes_service(ai);
    let svc = ListingOptimizeService::new(
        vision,
        text,
        store.clone(),
        AiFlags {
            selling_point_image_enabled: false,
            vision_enabled,
            llm_enabled: true,
        },
        category,
        attributes,
    )
    // 注入 product_info：含类目与图片，使 4 段在无全局 DB 数据时仍可跑通。
    .with_product_override(json!({
        "name": "保温杯 旅行杯 水壶",
        "title": "保温杯 旅行杯 水壶",
        "category_name": "厨房用品",
        "description": "316 不锈钢",
        "description_category_id": 17027813,
        "type_id": 94024,
        "images": ["https://img.example.com/thermos.jpg"],
        "notes": ""
    }))
    // 注入空 shop_config：固定走「无凭证 → schema 降级」路径，
    // 避免并发完整套件时被全局 DB 里的真实店铺污染（fill_attributes 触发网络）。
    .with_shop_override(json!({}));
    (svc, store)
}

fn sample_req() -> ListingOptimizeRequest {
    ListingOptimizeRequest {
        product_id: 1,
        draft_id: 2,
        shop_id: 0,
        force_rerun: false,
    }
}

/// category 段返回的 candidates（匹配预置类目）。
fn category_response() -> String {
    r#"{"candidates":[{"description_category_id":17027813,"type_id":94024,"confidence":0.92,"name_zh":"保温杯"}]}"#
        .to_string()
}

/// attributes 段返回（fill_attributes 无凭证 → 降级模式 → LLM 归纳 name/value 键值对）。
fn attributes_response() -> String {
    // ★ 属性名/值必须是拉丁或西里尔字符：parse_fallback_attributes 会拒绝含 CJK 的条目
    //   （Ozon 上架合规，前端编辑面板面向俄罗斯消费者），用中文 fixture 会让降级结果被清空、
    //   该段被判为 partial。
    r#"[{"name":"Материал","value":"нержавеющая сталь"},{"name":"Объем","value":"500 мл"}]"#
        .to_string()
}

/// params 段返回。
fn params_response() -> String {
    r#"{"target_audience":"成人","shelf_life_days":null,"warranty_period":"12个月","configuration":"黑色","product_weight_g":350,"items_per_package":1,"original_factory_quantity":null,"uei_quantity":null,"material":"316不锈钢","group_name":"保温杯","country_of_origin":"中国","child_min_age":null,"child_max_age":null,"tnved_code":"9617001900","dangerous_goods_class":null}"#
        .to_string()
}

// ── Store 测试 ──

#[tokio::test]
async fn test_store_create_save_load_roundtrip() {
    let conn = rusqlite::Connection::open_in_memory().unwrap();
    conn.execute_batch(CREATE_TABLE_SQL).unwrap();
    let store = SqliteOptimizeRunStore::new(Arc::new(std::sync::Mutex::new(conn)));

    let req = sample_req();
    let run = ListingOptimizeRun::new("run-1".to_string(), &req, "trace-1".to_string());
    store.create(&run).await.unwrap();

    let loaded = store.load("run-1").await.unwrap().unwrap();
    assert_eq!(loaded.run_id, "run-1");
    assert_eq!(loaded.trace_id, "trace-1");
    assert_eq!(loaded.product_id, 1);
    assert_eq!(loaded.vision_status, STATUS_PENDING);

    // save_stage。
    store
        .save_stage(
            "run-1",
            "vision",
            STATUS_SUCCESS,
            &json!({"selling_points":["x"]}),
            "",
        )
        .await
        .unwrap();
    let loaded = store.load("run-1").await.unwrap().unwrap();
    assert_eq!(loaded.vision_status, STATUS_SUCCESS);
    assert_eq!(loaded.vision_json["selling_points"][0].as_str(), Some("x"));

    // save_finished。
    store
        .save_finished("run-1", "2025-01-01 00:00:00")
        .await
        .unwrap();
    let loaded = store.load("run-1").await.unwrap().unwrap();
    assert_eq!(loaded.finished_at, "2025-01-01 00:00:00");

    // load_by_draft。
    let by_draft = store.load_by_draft(2).await.unwrap().unwrap();
    assert_eq!(by_draft.run_id, "run-1");

    // 未知 run。
    assert!(store.load("nope").await.unwrap().is_none());
}

#[tokio::test]
async fn test_store_save_stage_unknown_stage_errors() {
    let conn = rusqlite::Connection::open_in_memory().unwrap();
    conn.execute_batch(CREATE_TABLE_SQL).unwrap();
    let store = SqliteOptimizeRunStore::new(Arc::new(std::sync::Mutex::new(conn)));
    let req = sample_req();
    store
        .create(&ListingOptimizeRun::new(
            "run-1".to_string(),
            &req,
            "t".to_string(),
        ))
        .await
        .unwrap();
    let err = store
        .save_stage("run-1", "bogus", STATUS_SUCCESS, &json!({}), "")
        .await
        .unwrap_err();
    assert!(err.contains("未知段"));
}

// ── run_stages 测试 ──

/// 4 段全成功（vision_enabled=true 走 VisionProvider；text 用于降级仅当关闭时）。
#[tokio::test]
async fn test_run_stages_all_success() {
    let (svc, store) = make_service(
        vec![],
        vec![
            category_response(),
            attributes_response(),
            params_response(),
        ],
        true,
        true,
    );
    let req = sample_req();
    let mut run = ListingOptimizeRun::new("run-1".to_string(), &req, "trace-1".to_string());
    store.create(&run).await.unwrap();
    let statuses = svc.run_stages(&mut run).await;
    assert_eq!(
        statuses,
        vec![
            StageStatus::Success,
            StageStatus::Success,
            StageStatus::Success,
            StageStatus::Success,
            StageStatus::Success,
            StageStatus::Success,
        ]
    );
    assert_eq!(run.optimization_strategy, STRATEGY_VISION);

    // 6 段 trace_id 一致。
    assert_eq!(run.trace_id, "trace-1");
    // vision 段是 VisionProvider 输出。
    assert_eq!(run.vision_json["keywords"][0].as_str(), Some("термос"));
    // category 段解析出 candidates。
    assert_eq!(
        run.category_output["candidates"][0]["description_category_id"].as_i64(),
        Some(17027813)
    );
    // attributes 段。
    assert_eq!(run.attributes_output["ok"].as_bool(), Some(true));
    // params 段。
    assert_eq!(run.params_output["target_audience"].as_str(), Some("成人"));
    assert_eq!(run.params_output["dangerous_goods_class"].as_i64(), None);
    // ⑤/⑥ 段：best-effort 成功，且 ⑥ 产出 publish_readiness。
    assert_eq!(run.complete_status, STATUS_SUCCESS);
    assert_eq!(run.validate_status, STATUS_SUCCESS);
    assert!(
        run.validate_output["publish_readiness"].is_object(),
        "⑥ 应产出 publish_readiness"
    );

    // store 中已落库。
    let stored = store.peek("run-1").unwrap();
    assert_eq!(stored.vision_status, STATUS_SUCCESS);
    assert_eq!(stored.params_status, STATUS_SUCCESS);
    assert_eq!(stored.complete_status, STATUS_SUCCESS);
    assert_eq!(stored.validate_status, STATUS_SUCCESS);
}

/// 某段失败不中断后续段（vision 失败 → category/attributes/params 仍跑）。
#[tokio::test]
async fn test_run_stages_vision_failure_does_not_stop() {
    // text responses 为空 → vision 降级（vision_enabled=false）调用 text.complete
    // 且返回空串 → parse 失败 → vision 段失败。
    let (svc, store) = make_service(
        vec!["".to_string()],
        vec![
            category_response(),
            attributes_response(),
            params_response(),
        ],
        false,
        false,
    );
    let req = sample_req();
    let mut run = ListingOptimizeRun::new("run-1".to_string(), &req, "trace-1".to_string());
    store.create(&run).await.unwrap();
    let statuses = svc.run_stages(&mut run).await;
    assert_eq!(statuses[0], StageStatus::Failed, "vision 应失败（空输出）");
    assert_eq!(statuses[1], StageStatus::Success, "category 不应中断");
    assert_eq!(statuses[2], StageStatus::Success, "attributes 不应中断");
    assert_eq!(statuses[3], StageStatus::Success, "params 不应中断");
    assert_eq!(statuses[4], StageStatus::Success, "complete 不应中断");
    assert_eq!(statuses[5], StageStatus::Success, "validate 不应中断");
    assert_eq!(
        run.optimization_strategy, STRATEGY_TEXT_FALLBACK,
        "vision_enabled=false 应标记降级"
    );
    assert!(!run.vision_error.is_empty());
    let stored = store.peek("run-1").unwrap();
    assert_eq!(stored.vision_status, STATUS_FAILED);
    assert_eq!(stored.category_status, STATUS_SUCCESS);
    assert_eq!(stored.complete_status, STATUS_SUCCESS);
    assert_eq!(stored.validate_status, STATUS_SUCCESS);
}

/// vision_enabled=false 时降级标记 + 纯文本调用。
#[tokio::test]
async fn test_run_stages_text_fallback_strategy() {
    let (svc, store) = make_service(
        vec![r#"{"selling_points":["保温"],"keywords":["термос"]}"#.to_string()],
        vec![
            category_response(),
            attributes_response(),
            params_response(),
        ],
        false,
        false,
    );
    let req = sample_req();
    let mut run = ListingOptimizeRun::new("run-1".to_string(), &req, "trace-1".to_string());
    store.create(&run).await.unwrap();
    let statuses = svc.run_stages(&mut run).await;
    assert_eq!(run.optimization_strategy, STRATEGY_TEXT_FALLBACK);
    assert_eq!(statuses.len(), 6, "text 降级也应跑满 6 段");
    assert!(
        statuses.iter().all(|s| *s == StageStatus::Success),
        "text 降级 6 段均应成功"
    );
    assert_eq!(run.vision_json["selling_points"][0].as_str(), Some("保温"));
}

/// 4 段 trace_id 一致（单测通过 run 内 trace 断言；真实链路经 CallContext 埋点）。
#[tokio::test]
async fn test_run_stages_trace_id_consistent() {
    let (svc, store) = make_service(
        vec![r#"{"keywords":["термос"]}"#.to_string()],
        vec![
            category_response(),
            attributes_response(),
            params_response(),
        ],
        false,
        false,
    );
    let req = sample_req();
    let mut run = ListingOptimizeRun::new("run-1".to_string(), &req, "trace-abc".to_string());
    store.create(&run).await.unwrap();
    svc.run_stages(&mut run).await;
    assert_eq!(run.trace_id, "trace-abc");
    // 6 段 output 均来自同一个 run（run 内 trace 不变）。
    assert_eq!(run.vision_status, STATUS_SUCCESS);
    assert_eq!(run.complete_status, STATUS_SUCCESS);
    assert_eq!(run.validate_status, STATUS_SUCCESS);
}

// ── rerun_stage 测试 ──

/// rerun_stage：只重跑指定段，其他段保留。
#[tokio::test]
async fn test_rerun_stage_only_reruns_target() {
    let (svc, store) = make_service(
        vec![],
        vec![
            category_response(),
            attributes_response(),
            params_response(),
        ],
        true,
        true,
    );
    let req = sample_req();
    let mut run = ListingOptimizeRun::new("run-1".to_string(), &req, "trace-1".to_string());
    store.create(&run).await.unwrap();
    // 先全跑成功（6 段：vision/category/attributes/params/complete/validate）。
    let statuses = svc.run_stages(&mut run).await;
    assert_eq!(
        statuses
            .iter()
            .filter(|s| **s == StageStatus::Success)
            .count(),
        6
    );

    // 手工把 params 改成 failed（模拟 params 段后来失败）。
    run.params_status = STATUS_FAILED.to_string();
    run.params_error = "boom".to_string();
    store
        .save_stage("run-1", "params", STATUS_FAILED, &json!({}), "boom")
        .await
        .unwrap();

    // 只重跑 params。
    let res = svc.rerun_stage("run-1", "params").await.unwrap();
    assert_eq!(res["rerun_stage"].as_str(), Some("params"));
    let stored = store.peek("run-1").unwrap();
    assert_eq!(stored.params_status, STATUS_SUCCESS);
    assert_eq!(stored.params_error, "");
    // 其他段保留成功。
    assert_eq!(stored.vision_status, STATUS_SUCCESS);
    assert_eq!(stored.category_status, STATUS_SUCCESS);
    assert_eq!(stored.attributes_status, STATUS_SUCCESS);
}

/// rerun_stage 未知段报错。
#[tokio::test]
async fn test_rerun_stage_unknown_stage_errors() {
    let (svc, store) = make_service(
        vec![],
        vec![
            category_response(),
            attributes_response(),
            params_response(),
        ],
        true,
        true,
    );
    let req = sample_req();
    let run = ListingOptimizeRun::new("run-1".to_string(), &req, "trace-1".to_string());
    store.create(&run).await.unwrap();
    let err = svc.rerun_stage("run-1", "bogus").await.unwrap_err();
    assert!(err.message().contains("未知段"));
}

/// rerun_stage run 不存在报错。
#[tokio::test]
async fn test_rerun_stage_missing_run_errors() {
    let (svc, _store) = make_service(vec![], vec![], true, true);
    let err = svc.rerun_stage("nope", "vision").await.unwrap_err();
    assert!(err.message().contains("run 不存在"));
}

// ── get_run / run_optimization 测试 ──

#[tokio::test]
async fn test_get_run_returns_stages() {
    let (svc, store) = make_service(
        vec![],
        vec![
            category_response(),
            attributes_response(),
            params_response(),
        ],
        true,
        true,
    );
    let req = sample_req();
    let run = ListingOptimizeRun::new("run-1".to_string(), &req, "trace-1".to_string());
    store.create(&run).await.unwrap();
    let res = svc.get_run("run-1").await.unwrap();
    assert_eq!(res["ok"].as_bool(), Some(true));
    let run_v = &res["run"];
    assert_eq!(
        run_v["stages"]["vision"]["status"].as_str(),
        Some("pending")
    );
    assert_eq!(
        run_v["stages"]["params"]["status"].as_str(),
        Some("pending")
    );
    assert_eq!(run_v["trace_id"].as_str(), Some("trace-1"));
}

/// run_optimization 快速返回 run_id，后台编排在 spawn 中跑。
#[tokio::test]
async fn test_run_optimization_returns_run_id_and_background_completes() {
    let (svc, store) = make_service(
        vec![],
        vec![
            category_response(),
            attributes_response(),
            params_response(),
        ],
        true,
        true,
    );
    let res = svc.run_optimization(&sample_req()).await.unwrap();
    let run_id = res["run_id"].as_str().unwrap().to_string();
    assert!(res["trace_id"].as_str().unwrap().len() > 0);

    // 等后台编排完成（轮询 store，最多 5s）。
    for _ in 0..200 {
        if let Some(r) = store.peek(&run_id) {
            if !r.finished_at.is_empty() {
                let statuses = [
                    r.vision_status.as_str(),
                    r.category_status.as_str(),
                    r.attributes_status.as_str(),
                    r.params_status.as_str(),
                    r.complete_status.as_str(),
                    r.validate_status.as_str(),
                ];
                if statuses.iter().all(|s| *s != STATUS_PENDING) {
                    assert_eq!(r.params_status, STATUS_SUCCESS);
                    assert_eq!(r.complete_status, STATUS_SUCCESS);
                    assert_eq!(r.validate_status, STATUS_SUCCESS);
                    assert!(!r.finished_at.is_empty());
                    return;
                }
            }
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    panic!("后台编排未在超时内完成");
}

/// force_rerun=false 且存在未完成 run → 返回该 run_id。
#[tokio::test]
async fn test_run_optimization_reuses_unfinished_run() {
    let (svc, store) = make_service(vec![], vec![], true, true);
    // 预置一个未完成 run（draft_id=2，全 pending）。
    let req = sample_req();
    let run = ListingOptimizeRun::new("existing-run".to_string(), &req, "trace-x".to_string());
    store.create(&run).await.unwrap();

    let res = svc.run_optimization(&req).await.unwrap();
    assert_eq!(
        res["run_id"].as_str(),
        Some("existing-run"),
        "应复用未完成 run"
    );
}

/// force_rerun=true → 新建 run。
#[tokio::test]
async fn test_run_optimization_force_rerun_creates_new() {
    let (svc, store) = make_service(vec![], vec![], true, true);
    let mut req = sample_req();
    req.force_rerun = true;
    let res = svc.run_optimization(&req).await.unwrap();
    let run_id = res["run_id"].as_str().unwrap();
    assert_ne!(run_id, "existing-run");
    assert!(store.peek(run_id).is_some(), "新 run 应已创建");
}

// ── new_run_id 格式 ──

#[test]
fn test_new_run_id_is_uuid_v4_shape() {
    let id = new_run_id();
    assert_eq!(id.len(), 36);
    assert_eq!(id.chars().nth(14), Some('4'), "version 4: {}", id);
    let variant_char = id.as_bytes()[19];
    assert!(
        variant_char == b'8'
            || variant_char == b'9'
            || variant_char == b'a'
            || variant_char == b'b',
        "variant 应为 8/9/a/b: {}",
        id
    );
    // 两次生成不同。
    assert_ne!(id, new_run_id());
}

// ─────────────────────────────────────────────────────────────────────
// 回归测试：build_product_info 的 name/title 双向兜底（Bug#param-fill 数据组装层）。
//
// 根因：create 模式下用户未生成草稿（draft_id=0），build_product_info 只从
// collected_products（以 title 存商品名、无 name 列）读出 title；原代码只做了
// `title <- name` 单向兜底，缺 `name <- title`，导致下游 fill_params 因 name 为空失败。
//
// 修复后双向兜底：collected_products（仅 title）应补齐 name；listing_drafts（仅 name）
// 应补齐 title。验证用 db::reset_for_test 隔离到临时目录，避免触碰生产 app.db。
// ─────────────────────────────────────────────────────────────────────

#[tokio::test]
async fn test_build_product_info_bidirectional_name_title_fallback() {
    // 与所有会重置全局 DB / 改写 DATA_DIR 的测试共用同一把锁，
    // 否则两把锁各自放行会导致并发 reset 互相删除 app.db（disk I/O error）。
    let _guard = crate::tests_support::CONFIG_DB_LOCK.lock().unwrap();

    // 隔离 DB：临时目录 + reset_for_test（避免删除/触碰生产 app.db）。
    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("aipt-bpi-{}-{}", std::process::id(), ts));
    std::fs::create_dir_all(&dir).unwrap();
    std::env::set_var("DATA_DIR", &dir);
    crate::db::reset_for_test();

    // 场景1：collected_products 仅提供 title（该表无 name 列）→ 应双向兜底出 name。
    {
        let conn = crate::db::db().lock().unwrap();
        conn.execute(
            "INSERT INTO collected_products (id, title) VALUES (101, '保温杯A')",
            [],
        )
        .unwrap();
    }
    let info = build_product_info(101, 0).await;
    assert_eq!(
        info.get("title").and_then(|v| v.as_str()),
        Some("保温杯A"),
        "collected_products 的 title 应原样保留"
    );
    assert_eq!(
        info.get("name").and_then(|v| v.as_str()),
        Some("保温杯A"),
        "name 缺失时应由 title 兜底填充（修复核心）"
    );

    // 场景2：listing_drafts 仅提供 name（该表无 title 列）→ 应双向兜底出 title。
    {
        let conn = crate::db::db().lock().unwrap();
        conn.execute(
            "INSERT INTO listing_drafts (id, name) VALUES (202, '草稿名B')",
            [],
        )
        .unwrap();
    }
    let info2 = build_product_info(0, 202).await;
    assert_eq!(
        info2.get("name").and_then(|v| v.as_str()),
        Some("草稿名B"),
        "listing_drafts 的 name 应原样保留"
    );
    assert_eq!(
        info2.get("title").and_then(|v| v.as_str()),
        Some("草稿名B"),
        "title 缺失时应由 name 兜底填充（反向兜底）"
    );

    // 场景3：create 模式真实触发路径——collected_products 仅 title、draft_id=0，
    // build_product_info 产出的 product_info 必须同时含 name 与 title 且相等，
    // 否则下游 fill_params 会因 name 为空而失败（红 X）。
    assert_eq!(
        info.get("name"),
        info.get("title"),
        "create 模式：name 与 title 应一致，避免 params 段失败"
    );
}

#[tokio::test]
async fn test_run_optimization_rejected_when_llm_disabled() {
    let (mut svc, store) = make_service(vec![], vec![], false, false);
    svc.flags.llm_enabled = false;

    let err = svc.run_optimization(&sample_req()).await.unwrap_err();
    assert_eq!(err.code(), "DISABLED");
    assert!(err.message().contains("LLM 请求已在系统设置中关闭"));
    assert!(
        store
            .load_by_draft(sample_req().draft_id)
            .await
            .unwrap()
            .is_none(),
        "LLM 关闭时不应创建无效的优化 run"
    );
}
