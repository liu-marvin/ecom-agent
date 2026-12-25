//! `selling_point_image_service.rs` 中 `mod tests` 的测试代码。
//!
//! 从生产文件抽出，避免实现与测试混排；模块内 `use super::*;` 指向原生产模块，
//! 语义与抽出前一致。

use super::*;
use crate::ai::provider::{ChatResponse, VisionResponse};
use std::sync::atomic::{AtomicUsize, Ordering};

// ── stub providers ──

/// stub 视觉 provider：返回预设文本，并记录被调次数。
struct StubVision {
    reply: String,
    fail: bool,
    calls: AtomicUsize,
}

impl StubVision {
    fn ok(reply: &str) -> Arc<Self> {
        Arc::new(Self {
            reply: reply.to_string(),
            fail: false,
            calls: AtomicUsize::new(0),
        })
    }
    fn failing() -> Arc<Self> {
        Arc::new(Self {
            reply: String::new(),
            fail: true,
            calls: AtomicUsize::new(0),
        })
    }
    fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }
}

#[async_trait]
impl VisionProvider for StubVision {
    async fn analyze(&self, req: VisionRequest) -> Result<VisionResponse, AiError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        assert!(!req.image_urls.is_empty(), "vision 段必须真的把参考图带上");
        assert!(req.json_object, "vision 段应要求 JSON 输出");
        if self.fail {
            return Err(AiError::ProviderHttp(
                reqwest::StatusCode::BAD_GATEWAY,
                "vision boom".to_string(),
            ));
        }
        Ok(VisionResponse {
            content: self.reply.clone(),
            raw: json!({}),
        })
    }
}

/// stub 文本 provider。
struct StubText {
    reply: String,
    fail: bool,
    calls: AtomicUsize,
    last_user: std::sync::Mutex<String>,
}

impl StubText {
    fn ok(reply: &str) -> Arc<Self> {
        Arc::new(Self {
            reply: reply.to_string(),
            fail: false,
            calls: AtomicUsize::new(0),
            last_user: std::sync::Mutex::new(String::new()),
        })
    }
    fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }
    fn last_user(&self) -> String {
        self.last_user.lock().map(|g| g.clone()).unwrap_or_default()
    }
}

#[async_trait]
impl TextProvider for StubText {
    async fn complete(&self, req: ChatRequest) -> Result<ChatResponse, AiError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        if let Some(u) = req.messages.iter().find(|m| m.role == "user") {
            if let Ok(mut g) = self.last_user.lock() {
                *g = u.content.as_str().unwrap_or("").to_string();
            }
        }
        if self.fail {
            return Err(AiError::Timeout);
        }
        Ok(ChatResponse {
            content: self.reply.clone(),
            raw: json!({}),
        })
    }
}

/// stub 生图 provider：可配置「前 N 次失败」，用于验证 image 段独立重跑。
struct StubImage {
    urls: Vec<String>,
    fail_times: AtomicUsize,
    calls: AtomicUsize,
    last_prompt: std::sync::Mutex<String>,
}

impl StubImage {
    fn ok(urls: &[&str]) -> Arc<Self> {
        Arc::new(Self {
            urls: urls.iter().map(|s| s.to_string()).collect(),
            fail_times: AtomicUsize::new(0),
            calls: AtomicUsize::new(0),
            last_prompt: std::sync::Mutex::new(String::new()),
        })
    }
    fn failing_first(n: usize, urls: &[&str]) -> Arc<Self> {
        let s = Self {
            urls: urls.iter().map(|x| x.to_string()).collect(),
            fail_times: AtomicUsize::new(n),
            calls: AtomicUsize::new(0),
            last_prompt: std::sync::Mutex::new(String::new()),
        };
        Arc::new(s)
    }
    fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }
    fn last_prompt(&self) -> String {
        self.last_prompt
            .lock()
            .map(|g| g.clone())
            .unwrap_or_default()
    }
}

#[async_trait]
impl ImageProvider for StubImage {
    async fn generate(&self, req: ImageGenRequest) -> Result<Vec<String>, AiError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        if let Ok(mut g) = self.last_prompt.lock() {
            *g = req.prompt.clone();
        }
        // fail_times 递减：模拟「先失败几次，之后恢复」。
        let remaining = self.fail_times.load(Ordering::SeqCst);
        if remaining > 0 {
            self.fail_times.store(remaining - 1, Ordering::SeqCst);
            return Err(AiError::ProviderHttp(
                reqwest::StatusCode::INTERNAL_SERVER_ERROR,
                "image boom".to_string(),
            ));
        }
        Ok(self.urls.clone())
    }

    async fn edit(&self, _req: crate::ai::ImageEditRequest) -> Result<Vec<String>, AiError> {
        Ok(self.urls.clone())
    }
}

// ── fixtures ──

fn vision_reply() -> &'static str {
    r#"{"selling_points":["保温 12 小时"],"audience":["白领"],"pain_points":["水凉得快"],"advantages":["316 不锈钢"],"visual_summary":"白底银色保温杯"}"#
}

fn reason_reply() -> &'static str {
    r#"```json
{"title_ru":"Термокружка 500 мл","headline_ru":"12 часов тепла","bullets_ru":["Сталь 316","Не течёт"],"image_prompt":"a silver thermos on marble","negative_prompt":"text, watermark"}
```"#
}

fn enabled_flags() -> AiFlags {
    AiFlags {
        selling_point_image_enabled: true,
        vision_enabled: true,
        llm_enabled: true,
    }
}

fn request() -> SellingPointRequest {
    SellingPointRequest {
        product_id: 42,
        product_name: "保温杯".to_string(),
        category: "水杯".to_string(),
        notes: "白底主图".to_string(),
        reference_image_urls: vec!["https://a/ref.png".to_string()],
        count: 1,
        size: DEFAULT_SIZE.to_string(),
    }
}

/// 组装一套「全成功」的服务。
fn service_ok() -> (
    SellingPointImageService,
    Arc<StubVision>,
    Arc<StubText>,
    Arc<StubImage>,
    Arc<MemoryDraftStore>,
) {
    let v = StubVision::ok(vision_reply());
    let t = StubText::ok(reason_reply());
    let i = StubImage::ok(&["https://cdn/out1.png"]);
    let s = Arc::new(MemoryDraftStore::new());
    let svc =
        SellingPointImageService::new(v.clone(), t.clone(), i.clone(), s.clone(), enabled_flags());
    (svc, v, t, i, s)
}

// ── flag ──

/// 验收项：flag 默认关闭时立即返回 `DISABLED`，且**一次模型都不调**。
#[tokio::test]
async fn test_flag_default_closed_returns_disabled_without_calling_models() {
    let v = StubVision::ok(vision_reply());
    let t = StubText::ok(reason_reply());
    let i = StubImage::ok(&["https://cdn/x.png"]);
    let store = Arc::new(MemoryDraftStore::new());
    let svc = SellingPointImageService::new(
        v.clone(),
        t.clone(),
        i.clone(),
        store.clone(),
        AiFlags::default(),
    );

    let err = svc.run(request()).await.unwrap_err();
    assert_eq!(err.code(), "DISABLED");
    assert_eq!(err.http_status(), 403);
    assert_eq!(err.message(), DISABLED_MESSAGE);
    assert!(
        err.message().contains("selling_point_image_enabled"),
        "错误必须点名要开哪个开关: {}",
        err.message()
    );
    assert_eq!(v.calls(), 0, "flag 关闭时不得调用 vision");
    assert_eq!(t.calls(), 0, "flag 关闭时不得调用 text");
    assert_eq!(i.calls(), 0, "flag 关闭时不得调用生图（不得产生费用）");
    assert!(store.is_empty(), "flag 关闭时不应写任何草稿");
}

#[tokio::test]
async fn test_rerun_also_guarded_by_flag() {
    let svc = SellingPointImageService::new(
        StubVision::ok(vision_reply()),
        StubText::ok(reason_reply()),
        StubImage::ok(&["https://cdn/x.png"]),
        Arc::new(MemoryDraftStore::new()),
        AiFlags::default(),
    );
    let err = svc
        .rerun_image_stage("whatever", None, None)
        .await
        .unwrap_err();
    assert_eq!(err.code(), "DISABLED");
}

#[tokio::test]
async fn test_analyze_image_guarded_by_vision_flag() {
    let v = StubVision::ok(vision_reply());
    let svc = SellingPointImageService::new(
        v.clone(),
        StubText::ok(reason_reply()),
        StubImage::ok(&[]),
        Arc::new(MemoryDraftStore::new()),
        AiFlags::default(),
    );
    let err = svc.analyze_image(&request()).await.unwrap_err();
    assert_eq!(err.code(), "DISABLED");
    assert!(
        err.message().contains("vision_enabled"),
        "{}",
        err.message()
    );
    assert_eq!(v.calls(), 0);
}

// ── 三段链端到端 ──

/// 验收项：三段链端到端跑通，且中间态**逐段**落库。
#[tokio::test]
async fn test_three_stage_chain_end_to_end() {
    let (svc, v, t, i, store) = service_ok();
    let draft = svc.run(request()).await.expect("三段应全部成功");

    assert_eq!(v.calls(), 1);
    assert_eq!(t.calls(), 1);
    assert_eq!(i.calls(), 1);

    assert!(draft.is_complete());
    assert_eq!(draft.image_urls, vec!["https://cdn/out1.png".to_string()]);
    assert_eq!(
        draft.vision_json["selling_points"][0].as_str(),
        Some("保温 12 小时")
    );
    assert_eq!(
        draft.reason_json["title_ru"].as_str(),
        Some("Термокружка 500 мл")
    );

    // 中间态确实落了库，且三段共享同一个 trace_id。
    let saved = store.peek(&draft.trace_id).expect("草稿应已落库");
    assert_eq!(saved.trace_id, draft.trace_id);
    assert_eq!(saved.vision_status, STATUS_SUCCESS);
    assert_eq!(saved.reason_status, STATUS_SUCCESS);
    assert_eq!(saved.image_status, STATUS_SUCCESS);
    assert_eq!(saved.product_id, 42);
    assert_eq!(
        saved.source_image_urls,
        vec!["https://a/ref.png".to_string()]
    );
}

/// 第 ② 段确实吃到了第 ① 段的 JSON（两段之间的数据流是通的）。
#[tokio::test]
async fn test_reason_stage_consumes_vision_output() {
    let (svc, _v, t, _i, _s) = service_ok();
    svc.run(request()).await.unwrap();
    let user = t.last_user();
    assert!(
        user.contains("保温 12 小时"),
        "reason 段应收到 vision 卖点: {}",
        user
    );
    assert!(user.contains("视觉分析结果"), "{}", user);
}

/// 第 ③ 段确实用了第 ② 段的 `image_prompt`，并套上了 gen 信封。
#[tokio::test]
async fn test_image_stage_uses_reason_image_prompt() {
    let (svc, _v, _t, i, _s) = service_ok();
    svc.run(request()).await.unwrap();
    let prompt = i.last_prompt();
    assert!(
        prompt.starts_with("a silver thermos on marble"),
        "{}",
        prompt
    );
    assert!(
        prompt.contains("no text, no watermark"),
        "信封约束应生效: {}",
        prompt
    );
    assert!(prompt.ends_with("Avoid: text, watermark"), "{}", prompt);
}

/// 输出 JSON 形态稳定（前端契约）。
#[tokio::test]
async fn test_outcome_value_shape() {
    let (svc, _v, _t, _i, _s) = service_ok();
    let v = svc.run(request()).await.unwrap().to_value();
    assert_eq!(v["ok"].as_bool(), Some(true));
    assert!(!v["trace_id"].as_str().unwrap_or("").is_empty());
    assert_eq!(
        v["stages"]["vision"]["status"].as_str(),
        Some(STATUS_SUCCESS)
    );
    assert_eq!(
        v["stages"]["image"]["status"].as_str(),
        Some(STATUS_SUCCESS)
    );
    assert_eq!(v["image_urls"][0].as_str(), Some("https://cdn/out1.png"));
}

// ── image 段独立重跑（分段持久化的存在理由）──

/// 验收项：image 段失败后，只重跑 image 段——**vision / reason 不得被再次调用**。
#[tokio::test]
async fn test_image_stage_can_be_rerun_alone_after_failure() {
    let v = StubVision::ok(vision_reply());
    let t = StubText::ok(reason_reply());
    // 第一次生图失败，第二次成功。
    let i = StubImage::failing_first(1, &["https://cdn/retry.png"]);
    let store = Arc::new(MemoryDraftStore::new());
    let svc = SellingPointImageService::new(
        v.clone(),
        t.clone(),
        i.clone(),
        store.clone(),
        enabled_flags(),
    );

    // 第一次：前两段成功、第三段失败。
    let err = svc.run(request()).await.unwrap_err();
    assert!(err.message().contains("image boom"), "{}", err.message());
    assert_eq!(v.calls(), 1);
    assert_eq!(t.calls(), 1);
    assert_eq!(i.calls(), 1);

    // 中间态：前两段 success，第三段 error 且记了原因。
    let trace = store
        .rows
        .lock()
        .unwrap()
        .keys()
        .next()
        .cloned()
        .expect("应有草稿");
    let saved = store.peek(&trace).unwrap();
    assert_eq!(saved.vision_status, STATUS_SUCCESS);
    assert_eq!(saved.reason_status, STATUS_SUCCESS);
    assert_eq!(saved.image_status, STATUS_ERROR);
    assert!(saved.image_error.contains("image boom"));
    assert!(!saved.is_complete());

    // 第二次：只重跑 image 段。
    let redone = svc.rerun_image_stage(&trace, None, None).await.unwrap();
    assert_eq!(redone.image_urls, vec!["https://cdn/retry.png".to_string()]);
    assert!(redone.is_complete());
    assert!(redone.image_error.is_empty(), "重跑成功应清空上次的错误");

    assert_eq!(v.calls(), 1, "重跑 image 段不得再调 vision（省钱的关键）");
    assert_eq!(t.calls(), 1, "重跑 image 段不得再调 text");
    assert_eq!(i.calls(), 2, "只有生图被再调用一次");

    // 重跑沿用原 trace_id，链路可审计。
    assert_eq!(redone.trace_id, trace);
    assert_eq!(store.peek(&trace).unwrap().image_status, STATUS_SUCCESS);
}

#[tokio::test]
async fn test_rerun_unknown_trace_is_config_error() {
    let (svc, _v, _t, _i, _s) = service_ok();
    let err = svc
        .rerun_image_stage("no-such-trace", None, None)
        .await
        .unwrap_err();
    assert_eq!(err.code(), "CONFIG");
    assert!(err.message().contains("no-such-trace"), "{}", err.message());
}

/// reason 段没成功时不许只重跑 image 段（否则会拿着空 prompt 去生图付费）。
#[tokio::test]
async fn test_rerun_rejected_when_reason_stage_not_ready() {
    let v = StubVision::failing();
    let t = StubText::ok(reason_reply());
    let i = StubImage::ok(&["https://cdn/x.png"]);
    let store = Arc::new(MemoryDraftStore::new());
    let svc =
        SellingPointImageService::new(v, t.clone(), i.clone(), store.clone(), enabled_flags());

    assert!(svc.run(request()).await.is_err());
    let trace = store.rows.lock().unwrap().keys().next().cloned().unwrap();

    let err = svc.rerun_image_stage(&trace, None, None).await.unwrap_err();
    assert_eq!(err.code(), "CONFIG");
    assert!(
        err.message().contains("第 ② 段尚未成功"),
        "{}",
        err.message()
    );
    assert_eq!(i.calls(), 0, "不得在缺 prompt 的情况下调用生图");
}

// ── 失败传播与落库 ──

#[tokio::test]
async fn test_vision_failure_short_circuits_and_persists() {
    let v = StubVision::failing();
    let t = StubText::ok(reason_reply());
    let i = StubImage::ok(&["https://cdn/x.png"]);
    let store = Arc::new(MemoryDraftStore::new());
    let svc = SellingPointImageService::new(
        v.clone(),
        t.clone(),
        i.clone(),
        store.clone(),
        enabled_flags(),
    );

    let err = svc.run(request()).await.unwrap_err();
    assert_eq!(err.code(), "PROVIDER_HTTP");
    assert_eq!(t.calls(), 0, "vision 失败后不应继续调 text");
    assert_eq!(i.calls(), 0, "vision 失败后不应继续生图");

    let trace = store.rows.lock().unwrap().keys().next().cloned().unwrap();
    let saved = store.peek(&trace).unwrap();
    assert_eq!(saved.vision_status, STATUS_ERROR);
    assert!(!saved.vision_error.is_empty());
    assert_eq!(saved.reason_status, STATUS_PENDING);
    assert_eq!(saved.image_status, STATUS_PENDING);
}

/// 模型返回的不是 JSON 时必须报 `PARSE_JSON`，而不是把脏文本往下一段传。
#[tokio::test]
async fn test_non_json_vision_output_is_parse_error() {
    let svc = SellingPointImageService::new(
        StubVision::ok("抱歉，我无法分析这张图片。"),
        StubText::ok(reason_reply()),
        StubImage::ok(&["https://cdn/x.png"]),
        Arc::new(MemoryDraftStore::new()),
        enabled_flags(),
    );
    let err = svc.run(request()).await.unwrap_err();
    assert_eq!(err.code(), "PARSE_JSON");
    assert!(err.message().contains("vision"), "{}", err.message());
}

/// 第 ② 段没给 image_prompt 时必须在**生图之前**失败（不能白花钱）。
#[tokio::test]
async fn test_missing_image_prompt_fails_before_generating() {
    let i = StubImage::ok(&["https://cdn/x.png"]);
    let svc = SellingPointImageService::new(
        StubVision::ok(vision_reply()),
        StubText::ok(r#"{"title_ru":"x"}"#),
        i.clone(),
        Arc::new(MemoryDraftStore::new()),
        enabled_flags(),
    );
    let err = svc.run(request()).await.unwrap_err();
    assert_eq!(err.code(), "PARSE_JSON");
    assert!(err.message().contains("image_prompt"), "{}", err.message());
    assert_eq!(i.calls(), 0, "缺 prompt 不得触发计费的生图调用");
}

/// 生图返回空数组要报错，而不是给前端一个「成功但没图」的响应。
#[tokio::test]
async fn test_empty_image_urls_is_an_error() {
    let svc = SellingPointImageService::new(
        StubVision::ok(vision_reply()),
        StubText::ok(reason_reply()),
        StubImage::ok(&[]),
        Arc::new(MemoryDraftStore::new()),
        enabled_flags(),
    );
    let err = svc.run(request()).await.unwrap_err();
    assert_eq!(err.code(), "PARSE_JSON");
    assert!(
        err.message().contains("未包含任何图片 URL"),
        "{}",
        err.message()
    );
}

// ── 入参解析与校验 ──

#[tokio::test]
async fn test_missing_reference_image_is_rejected() {
    let (svc, v, _t, _i, _s) = service_ok();
    let mut req = request();
    req.reference_image_urls.clear();
    let err = svc.run(req).await.unwrap_err();
    assert_eq!(err.code(), "CONFIG");
    assert!(
        err.message().contains("至少一张参考图"),
        "{}",
        err.message()
    );
    assert_eq!(v.calls(), 0);
}

#[test]
fn test_request_from_value_parses_and_clamps() {
    let req = SellingPointRequest::from_value(&json!({
        "product_id": 7,
        "product_name": "  保温杯  ",
        "category": "水杯",
        "reference_image_urls": ["https://a/1.png", "  ", "https://a/2.png"],
        "count": 99
    }));
    assert_eq!(req.product_id, 7);
    assert_eq!(req.product_name, "保温杯", "应 trim");
    assert_eq!(req.reference_image_urls.len(), 2, "空白 URL 应被剔除");
    assert_eq!(req.count, 4, "count 应被钳到 4");
    assert_eq!(req.size, DEFAULT_SIZE, "缺省尺寸");
    assert_eq!(req.notes, "", "缺失字段应为空串而非 panic");
}

#[test]
fn test_request_from_value_accepts_legacy_keys() {
    let req = SellingPointRequest::from_value(&json!({
        "name": "杯子",
        "image_urls": ["https://a/1.png"]
    }));
    assert_eq!(req.product_name, "杯子");
    assert_eq!(req.reference_image_urls.len(), 1);
}

#[test]
fn test_request_from_value_truncates_reference_images() {
    let urls: Vec<String> = (0..10).map(|i| format!("https://a/{}.png", i)).collect();
    let req = SellingPointRequest::from_value(&json!({ "reference_image_urls": urls }));
    assert_eq!(req.reference_image_urls.len(), MAX_REFERENCE_IMAGES);
}

// ── JSON 提取 ──

#[test]
fn test_parse_json_object_handles_markdown_fence() {
    let v = parse_json_object("```json\n{\"a\":1}\n```", "reason").unwrap();
    assert_eq!(v["a"].as_i64(), Some(1));
}

#[test]
fn test_parse_json_object_handles_prose_wrapper() {
    let v = parse_json_object("好的，结果如下：{\"a\":2} 希望有帮助", "reason").unwrap();
    assert_eq!(v["a"].as_i64(), Some(2));
}

#[test]
fn test_parse_json_object_rejects_array() {
    let err = parse_json_object("[1,2,3]", "vision").unwrap_err();
    assert_eq!(err.code(), "PARSE_JSON");
    assert!(err.message().contains("array"), "{}", err.message());
}

// ── DB 行映射（不触库，只验字段映射）──

#[test]
fn test_row_to_draft_maps_all_columns() {
    let row = json!({
        "trace_id": "T1",
        "product_id": 9,
        "product_name": "杯子",
        "category": "水杯",
        "notes": "n",
        "source_image_urls": "[\"https://a/1.png\"]",
        "vision_status": STATUS_SUCCESS,
        "vision_json": "{\"selling_points\":[\"轻\"]}",
        "vision_error": "",
        "reason_status": STATUS_SUCCESS,
        "reason_json": "{\"image_prompt\":\"p\"}",
        "reason_error": "",
        "image_status": STATUS_ERROR,
        "image_urls": "[]",
        "image_error": "boom"
    });
    let d = row_to_draft(&row);
    assert_eq!(d.trace_id, "T1");
    assert_eq!(d.product_id, 9);
    assert_eq!(d.source_image_urls, vec!["https://a/1.png".to_string()]);
    assert_eq!(d.vision_json["selling_points"][0].as_str(), Some("轻"));
    assert_eq!(d.reason_json["image_prompt"].as_str(), Some("p"));
    assert_eq!(d.image_status, STATUS_ERROR);
    assert_eq!(d.image_error, "boom");
    assert!(!d.is_complete());
}

/// `db::to_json` 把 TEXT 列直接解析成 JSON 时也要能读回。
#[test]
fn test_row_to_draft_tolerates_pre_parsed_columns() {
    let row = json!({
        "trace_id": "T2",
        "vision_json": { "selling_points": ["轻"] },
        "source_image_urls": ["https://a/1.png"]
    });
    let d = row_to_draft(&row);
    assert_eq!(d.vision_json["selling_points"][0].as_str(), Some("轻"));
    assert_eq!(d.source_image_urls.len(), 1);
}

#[tokio::test]
async fn test_analyze_image_blocked_when_llm_disabled() {
    let v = StubVision::ok(vision_reply());
    let mut flags = enabled_flags();
    flags.llm_enabled = false;
    let svc = SellingPointImageService::new(
        v.clone(),
        StubText::ok(reason_reply()),
        StubImage::ok(&[]),
        Arc::new(MemoryDraftStore::new()),
        flags,
    );
    let err = svc.analyze_image(&request()).await.unwrap_err();
    assert_eq!(err.code(), "DISABLED");
    assert!(err.message().contains("LLM 请求已在系统设置中关闭"));
    assert_eq!(v.calls(), 0, "LLM 关闭时不得触发视觉请求");
}
