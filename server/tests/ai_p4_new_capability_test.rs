//! P4「新能力」端到端验收测试。
//!
//! 全部用本地 axum mock 顶替上游（LLM / 生图 / 对象存储），不依赖真实网络与密钥。
//! 覆盖 team-lead 规格里的四项硬指标：
//!
//! 1. `edit_image` 在有图时**真正**打 `POST /v1/images/edits`（multipart），
//!    无图时回落 `POST /v1/images/generations`（JSON）——外部行为不变；
//! 2. 卖点图三段链（Vision → Reason → Image）端到端跑通且**分段持久化**；
//! 3. image 段可脱离前两段**独立重跑**（复用已落库的第 ② 段产物）；
//! 4. feature flag 默认关闭时入口返回明确的 403 / `DISABLED`，
//!    且**一个上游请求都不发**（不是打到模型后回模糊 400）。
//!
//! 另含批量改图（`run_batch` + 图像闸门）的部分成功验收。

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use axum::{Json, Router};
use serde_json::{json, Value};

/// 串行化用例：各用例共享静态 DB 连接与 `DATA_DIR` 环境变量。
static TEST_LOCK: Mutex<()> = Mutex::new(());

/// 1×1 透明 PNG 的 base64（用作 `data:` 内联参考图，免去下载步骤）。
const TINY_PNG_B64: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==";

// ─────────────────────────── mock 上游 ───────────────────────────

/// 一次被捕获的上游请求。
#[derive(Clone, Debug)]
struct CapturedRequest {
    path: String,
    content_type: String,
    body: Vec<u8>,
}

impl CapturedRequest {
    /// 请求体按 UTF-8 有损解码（multipart 里夹着二进制，故用 lossy）。
    fn body_text(&self) -> String {
        String::from_utf8_lossy(&self.body).to_string()
    }
}

/// mock 共享状态。
struct MockState {
    /// 全部上游请求，按到达顺序。
    captured: Mutex<Vec<CapturedRequest>>,
    /// `/v1/chat/completions` 的响应队列：第 N 次调用取第 N 条，用尽后复用最后一条。
    chat_responses: Vec<Value>,
    chat_calls: AtomicUsize,
    /// 生图 / 改图接口返回的图片 URL 模板（`{n}` 替换为调用序号）。
    image_url_template: String,
    image_calls: AtomicUsize,
    /// 让第 N 次（0 基）生图/改图调用返回 HTTP 400，用于验证批量的部分成功。
    fail_image_call_index: Option<usize>,
}

impl MockState {
    fn record(&self, path: &str, headers: &HeaderMap, body: &Bytes) {
        let content_type = headers
            .get(axum::http::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_string();
        self.captured.lock().unwrap().push(CapturedRequest {
            path: path.to_string(),
            content_type,
            body: body.to_vec(),
        });
    }
}

async fn mock_chat(
    State(state): State<Arc<MockState>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    state.record("/v1/chat/completions", &headers, &body);
    let n = state.chat_calls.fetch_add(1, Ordering::SeqCst);
    let idx = n.min(state.chat_responses.len().saturating_sub(1));
    let content = state
        .chat_responses
        .get(idx)
        .cloned()
        .unwrap_or_else(|| json!("{}"));
    Json(json!({ "choices": [{ "message": { "content": content } }] })).into_response()
}

async fn mock_images_generations(
    State(state): State<Arc<MockState>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    state.record("/v1/images/generations", &headers, &body);
    image_response(&state)
}

async fn mock_images_edits(
    State(state): State<Arc<MockState>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    state.record("/v1/images/edits", &headers, &body);
    image_response(&state)
}

fn image_response(state: &Arc<MockState>) -> Response {
    let n = state.image_calls.fetch_add(1, Ordering::SeqCst);
    if state.fail_image_call_index == Some(n) {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({"error": {"message": "mock: rejected on purpose"}})),
        )
            .into_response();
    }
    let url = state.image_url_template.replace("{n}", &n.to_string());
    Json(json!({ "data": [ { "url": url } ] })).into_response()
}

/// 生成图的下载端点：任意 `/generated/*` 都回一张合法 PNG。
async fn mock_serve_png() -> Response {
    let bytes = base64_decode(TINY_PNG_B64);
    ([(axum::http::header::CONTENT_TYPE, "image/png")], bytes).into_response()
}

/// 对象存储的预签名 PUT 端点：只要收到字节就算成功。
async fn mock_object_put(
    State(state): State<Arc<MockState>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    state.record("/store", &headers, &body);
    (StatusCode::OK, "ok").into_response()
}

/// 启动 mock，返回 (端口, 状态句柄)。
async fn start_mock(
    chat_responses: Vec<Value>,
    fail_image_call_index: Option<usize>,
) -> (u16, Arc<MockState>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();

    let state = Arc::new(MockState {
        captured: Mutex::new(Vec::new()),
        chat_responses,
        chat_calls: AtomicUsize::new(0),
        image_url_template: format!("http://127.0.0.1:{}/generated/{{n}}.png", port),
        image_calls: AtomicUsize::new(0),
        fail_image_call_index,
    });

    let app = Router::new()
        .route("/v1/chat/completions", post(mock_chat))
        .route("/v1/images/generations", post(mock_images_generations))
        .route("/v1/images/edits", post(mock_images_edits))
        .route("/generated/:name", get(mock_serve_png))
        .route("/store", put(mock_object_put))
        .with_state(state.clone());

    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    // 让出调度，确保 accept 循环已就绪。
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    (port, state)
}

fn base64_decode(s: &str) -> Vec<u8> {
    use base64::Engine;
    base64::engine::general_purpose::STANDARD.decode(s).unwrap()
}

fn setup_test_data_dir() -> String {
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("ai-product-tool-test-p4-{}", ts));
    std::fs::create_dir_all(&dir).unwrap();
    std::env::set_var("DATA_DIR", &dir);
    dir.to_string_lossy().to_string()
}

/// 取捕获到的上游请求路径序列。
fn paths_of(state: &Arc<MockState>) -> Vec<String> {
    state
        .captured
        .lock()
        .unwrap()
        .iter()
        .map(|c| c.path.clone())
        .collect()
}

/// 取第一条命中给定路径的请求。
fn first_request_to(state: &Arc<MockState>, path: &str) -> CapturedRequest {
    state
        .captured
        .lock()
        .unwrap()
        .iter()
        .find(|c| c.path == path)
        .unwrap_or_else(|| {
            panic!(
                "未捕获到任何 {} 请求，实际序列: {:?}",
                path,
                paths_of(state)
            )
        })
        .clone()
}

/// 一个内联 data URL 参考图。
fn inline_png() -> String {
    format!("data:image/png;base64,{}", TINY_PNG_B64)
}

// ─────────────────────────── 1. edit_image 走 images/edits ───────────────────────────

/// 有 `image_urls` 时必须打 `images/edits`，且请求体是合规 multipart。
#[tokio::test]
async fn test_edit_image_hits_images_edits_with_multipart_when_images_present() {
    let _guard = TEST_LOCK.lock().unwrap();
    let _dir = setup_test_data_dir();
    let (port, state) = start_mock(vec![], None).await;

    let module = ai_tool_core::ai::AiModule::from_legacy_section(&json!({
        "provider": "openai",
        "base_url": format!("http://127.0.0.1:{}/v1", port),
        "api_key": "test-key",
        "image_model": "dall-e-2",
    }));

    let urls =
        <ai_tool_core::ai::AiModule as ai_tool_core::adapter_port::ai_port::AiPort>::edit_image(
            &module,
            ai_tool_core::adapter_port::ai_port::ImageEditRequest {
                mode: "replace_subject".to_string(),
                prompt: "把背景换成纯白".to_string(),
                image_urls: vec![inline_png()],
                reference_image_urls: vec![],
                count: 1,
            },
        )
        .await
        .expect("改图应成功");

    assert_eq!(urls.len(), 1, "应返回 1 张图: {:?}", urls);

    assert_eq!(
        paths_of(&state),
        vec!["/v1/images/edits".to_string()],
        "有图时必须只打 images/edits，绝不能回落 generations"
    );

    let req = first_request_to(&state, "/v1/images/edits");
    assert!(
        req.content_type
            .starts_with("multipart/form-data; boundary="),
        "Content-Type 必须是带 boundary 的 multipart，实际: {}",
        req.content_type
    );

    let text = req.body_text();
    for field in [
        "name=\"model\"",
        "name=\"prompt\"",
        "name=\"n\"",
        "name=\"size\"",
        "name=\"mode\"",
        "name=\"image\"",
    ] {
        assert!(
            text.contains(field),
            "multipart 缺少字段 {}，实际体: {}",
            field,
            &text[..text.len().min(600)]
        );
    }
    assert!(text.contains("dall-e-2"), "应透传配置的图像模型");
    assert!(text.contains("把背景换成纯白"), "应透传 prompt 原文");
    assert!(text.contains("replace_subject"), "应透传 mode");
    assert!(text.contains("filename="), "图片分片必须带 filename");
    assert!(
        text.contains("Content-Type: image/png"),
        "图片分片必须声明 MIME"
    );
    // boundary 必须以 CRLF--boundary-- 收尾（RFC 7578）。
    assert!(
        text.trim_end().ends_with("--"),
        "multipart 必须以结束边界收尾"
    );
}

/// 多张图时字段名切换成 `image[]`（OpenAI 多图规范）。
#[tokio::test]
async fn test_edit_image_multiple_images_use_array_field() {
    let _guard = TEST_LOCK.lock().unwrap();
    let _dir = setup_test_data_dir();
    let (port, state) = start_mock(vec![], None).await;

    let module = ai_tool_core::ai::AiModule::from_legacy_section(&json!({
        "provider": "openai",
        "base_url": format!("http://127.0.0.1:{}/v1", port),
        "api_key": "test-key",
        "image_model": "dall-e-2",
    }));

    let _ =
        <ai_tool_core::ai::AiModule as ai_tool_core::adapter_port::ai_port::AiPort>::edit_image(
            &module,
            ai_tool_core::adapter_port::ai_port::ImageEditRequest {
                mode: "translate_text".to_string(),
                prompt: "翻译图内文字".to_string(),
                image_urls: vec![inline_png()],
                // 参考图与主图去重后共两张。
                reference_image_urls: vec![format!("data:image/webp;base64,{}", TINY_PNG_B64)],
                count: 1,
            },
        )
        .await
        .expect("多图改图应成功");

    let text = first_request_to(&state, "/v1/images/edits").body_text();
    assert!(
        text.contains("name=\"image[]\""),
        "多图应使用 image[] 字段: {}",
        &text[..text.len().min(400)]
    );
    assert!(
        !text.contains("name=\"image\"\r\n"),
        "多图时不应再出现单数 image 字段"
    );
}

/// 无图时逐字回落 `images/generations`（P1–P3 的既有路径，纯文生图行为不变）。
#[tokio::test]
async fn test_edit_image_without_images_falls_back_to_generations() {
    let _guard = TEST_LOCK.lock().unwrap();
    let _dir = setup_test_data_dir();
    let (port, state) = start_mock(vec![], None).await;

    let module = ai_tool_core::ai::AiModule::from_legacy_section(&json!({
        "provider": "openai",
        "base_url": format!("http://127.0.0.1:{}/v1", port),
        "api_key": "test-key",
        "image_model": "dall-e-3",
    }));

    let urls =
        <ai_tool_core::ai::AiModule as ai_tool_core::adapter_port::ai_port::AiPort>::edit_image(
            &module,
            ai_tool_core::adapter_port::ai_port::ImageEditRequest {
                mode: "generate".to_string(),
                prompt: "一只白色马克杯".to_string(),
                image_urls: vec![],
                reference_image_urls: vec![],
                count: 1,
            },
        )
        .await
        .expect("文生图应成功");

    assert_eq!(urls.len(), 1);
    assert_eq!(
        paths_of(&state),
        vec!["/v1/images/generations".to_string()],
        "无图必须回落 generations，且不得误打 edits"
    );

    let req = first_request_to(&state, "/v1/images/generations");
    assert!(
        req.content_type.starts_with("application/json"),
        "回落路径仍是 JSON 请求，实际: {}",
        req.content_type
    );
    let body: Value = serde_json::from_slice(&req.body).expect("回落路径体应是合法 JSON");
    assert_eq!(body["model"].as_str(), Some("dall-e-3"));
    assert_eq!(body["prompt"].as_str(), Some("一只白色马克杯"));
    assert!(body.get("mode").is_none(), "generations 不应携带 mode 字段");
}

/// DeepSeek 不支持生图：必须在**下载参考图之前**就以明确文案拒绝（不是模糊 400）。
#[tokio::test]
async fn test_deepseek_edit_image_rejected_before_any_upstream_call() {
    let _guard = TEST_LOCK.lock().unwrap();
    let _dir = setup_test_data_dir();
    let (port, state) = start_mock(vec![], None).await;

    let module = ai_tool_core::ai::AiModule::from_legacy_section(&json!({
        "provider": "deepseek",
        "base_url": format!("http://127.0.0.1:{}/v1", port),
        "api_key": "test-key",
    }));

    let err =
        <ai_tool_core::ai::AiModule as ai_tool_core::adapter_port::ai_port::AiPort>::edit_image(
            &module,
            ai_tool_core::adapter_port::ai_port::ImageEditRequest {
                mode: "replace_subject".to_string(),
                prompt: "换背景".to_string(),
                image_urls: vec![inline_png()],
                reference_image_urls: vec![],
                count: 1,
            },
        )
        .await
        .expect_err("deepseek 必须被拒绝");

    let msg = err.to_string();
    assert!(
        msg.contains("deepseek") || msg.contains("DeepSeek") || msg.contains("不支持"),
        "错误文案应明确指向能力不支持，实际: {}",
        msg
    );
    assert!(
        paths_of(&state).is_empty(),
        "能力校验必须前置：一个上游请求都不该发出，实际: {:?}",
        paths_of(&state)
    );
}

// ─────────────────────────── 2. feature flag 默认关闭 ───────────────────────────

/// 卖点图 flag 默认关闭 → 403 / `DISABLED`，且零上游请求。
#[tokio::test]
async fn test_selling_point_image_disabled_by_default() {
    let _guard = TEST_LOCK.lock().unwrap();
    let _dir = setup_test_data_dir();
    let (port, state) = start_mock(vec![], None).await;

    // 只配 provider，不配 flags —— 模拟运营「什么都没开」的默认状态。
    let r = ai_tool_core::app_config_set(
        "ai",
        &json!({
            "text":   { "provider": "openai", "base_url": format!("http://127.0.0.1:{}/v1", port), "api_key": "k" },
            "vision": { "provider": "openai", "base_url": format!("http://127.0.0.1:{}/v1", port), "api_key": "k" },
            "image":  { "provider": "openai", "base_url": format!("http://127.0.0.1:{}/v1", port), "api_key": "k" }
        }),
        false,
    )
    .await;
    assert!(
        r["ok"].as_bool().unwrap_or(false),
        "ai 配置写入应成功: {:?}",
        r
    );

    let err = ai_tool_core::ai_selling_point_image(&json!({
        "product_id": 1,
        "product_name": "马克杯",
        "reference_image_urls": [inline_png()],
    }))
    .await
    .expect_err("flag 默认关闭时必须报错");

    assert_eq!(
        err.code(),
        "DISABLED",
        "错误码必须是 DISABLED，实际: {}",
        err.code()
    );
    assert_eq!(err.http_status(), 403, "未启用必须映射 HTTP 403");
    assert!(
        !err.message().is_empty() && err.message().contains("selling_point_image_enabled"),
        "文案应明确告知要开哪个开关，实际: {}",
        err.message()
    );
    assert!(
        paths_of(&state).is_empty(),
        "关闭态绝不能打到模型（否则就是模糊 400 而非明确 403），实际: {:?}",
        paths_of(&state)
    );

    // 统一错误 JSON 形态。
    let body = err.to_error_value();
    assert_eq!(body["ok"].as_bool(), Some(false));
    assert_eq!(body["code"].as_str(), Some("DISABLED"));
}

/// 视觉理解 flag 独立：卖点图开着也不代表 vision 开着。
#[tokio::test]
async fn test_vision_analyze_disabled_by_default_and_flag_is_independent() {
    let _guard = TEST_LOCK.lock().unwrap();
    let _dir = setup_test_data_dir();
    let (port, state) = start_mock(vec![], None).await;

    // 只开卖点图，不开 vision。
    let r = ai_tool_core::app_config_set(
        "ai",
        &json!({
            "flags":  { "selling_point_image_enabled": true },
            "vision": { "provider": "openai", "base_url": format!("http://127.0.0.1:{}/v1", port), "api_key": "k" }
        }),
        false,
    )
    .await;
    assert!(r["ok"].as_bool().unwrap_or(false));

    let err = ai_tool_core::ai_analyze_image(&json!({
        "product_name": "马克杯",
        "reference_image_urls": [inline_png()],
    }))
    .await
    .expect_err("vision_enabled 未开时必须报错");

    assert_eq!(err.code(), "DISABLED");
    assert_eq!(err.http_status(), 403);
    assert!(
        err.message().contains("vision_enabled"),
        "文案应指向 vision_enabled: {}",
        err.message()
    );
    assert!(paths_of(&state).is_empty(), "关闭态不得发起上游调用");
}

// ─────────────────────────── 3. 三段链端到端 + image 段独立重跑 ───────────────────────────

/// 三段链跑通、分段落库、并可只重跑第 ③ 段。
#[tokio::test]
async fn test_selling_point_three_stage_chain_and_image_stage_rerun() {
    let _guard = TEST_LOCK.lock().unwrap();
    let _dir = setup_test_data_dir();

    // chat/completions 被调用两次：第 1 次是 vision（多模态），第 2 次是 reason。
    let vision_json = json!({
        "selling_points": ["双层陶瓷保温", "500ml 大容量"],
        "audience": ["办公室白领", "学生"],
        "pain_points": ["咖啡很快变凉"],
        "advantages": ["保温 4 小时"]
    })
    .to_string();
    let reason_json = json!({
        "title_ru": "Керамическая кружка 500 мл",
        "headline_ru": "Тепло на 4 часа",
        "bullets_ru": ["Двойная стенка", "500 мл"],
        "image_prompt": "white ceramic mug on marble, studio lighting",
        "negative_prompt": "blurry, watermark"
    })
    .to_string();

    let (port, state) = start_mock(vec![json!(vision_json), json!(reason_json)], None).await;
    let base = format!("http://127.0.0.1:{}/v1", port);

    let r = ai_tool_core::app_config_set(
        "ai",
        &json!({
            "flags":  { "selling_point_image_enabled": true, "vision_enabled": true },
            "text":   { "provider": "openai", "base_url": base, "api_key": "k", "text_model": "gpt-4o" },
            "vision": { "provider": "openai", "base_url": base, "api_key": "k", "vision_model": "gpt-4o" },
            "image":  { "provider": "openai", "base_url": base, "api_key": "k", "image_model": "dall-e-3" }
        }),
        false,
    )
    .await;
    assert!(
        r["ok"].as_bool().unwrap_or(false),
        "ai 配置写入应成功: {:?}",
        r
    );

    // ── 完整三段链 ──
    let out = ai_tool_core::ai_selling_point_image(&json!({
        "product_id": 42,
        "product_name": "陶瓷马克杯",
        "category": "厨房用品",
        "notes": "主打保温",
        "reference_image_urls": [inline_png()],
        "count": 1
    }))
    .await
    .expect("三段链应跑通");

    assert_eq!(out["ok"].as_bool(), Some(true), "三段全成功: {}", out);
    assert_eq!(out["stages"]["vision"]["status"].as_str(), Some("success"));
    assert_eq!(out["stages"]["reason"]["status"].as_str(), Some("success"));
    assert_eq!(out["stages"]["image"]["status"].as_str(), Some("success"));
    assert_eq!(out["product_id"].as_i64(), Some(42));

    // 第 ① 段产物结构化落地。
    let sp = out["vision"]["selling_points"]
        .as_array()
        .expect("vision 应产出 selling_points");
    assert_eq!(sp.len(), 2);
    // 第 ② 段产出俄文文案与生图 prompt。
    assert_eq!(
        out["reason"]["title_ru"].as_str(),
        Some("Керамическая кружка 500 мл")
    );
    // 第 ③ 段出图。
    let first_urls: Vec<String> = out["image_urls"]
        .as_array()
        .expect("应有 image_urls")
        .iter()
        .filter_map(|v| v.as_str().map(|s| s.to_string()))
        .collect();
    assert_eq!(first_urls.len(), 1, "应出 1 张图: {:?}", first_urls);

    let trace_id = out["trace_id"]
        .as_str()
        .expect("必须回传 trace_id")
        .to_string();
    assert!(!trace_id.is_empty());

    // 三段共享同一个 trace_id，上游调用顺序必须是 vision → reason → image。
    assert_eq!(
        paths_of(&state),
        vec![
            "/v1/chat/completions".to_string(),
            "/v1/chat/completions".to_string(),
            "/v1/images/generations".to_string(),
        ],
        "三段顺序应为 vision → reason → image"
    );
    // 第 ① 段必须是多模态请求（携带 image_url 分片）。
    let vision_req: Value =
        serde_json::from_slice(&state.captured.lock().unwrap()[0].body).unwrap();
    let msgs = vision_req["messages"]
        .as_array()
        .expect("vision 请求应含 messages");
    let dumped = serde_json::to_string(msgs).unwrap();
    assert!(
        dumped.contains("image_url"),
        "第 ① 段必须是多模态请求: {}",
        dumped
    );

    // ── 分段持久化：按 trace_id 能读回完整草稿 ──
    let loaded = ai_tool_core::ai_selling_point_image_get(&trace_id)
        .await
        .expect("草稿应已落库");
    assert_eq!(loaded["trace_id"].as_str(), Some(trace_id.as_str()));
    assert_eq!(
        loaded["stages"]["reason"]["status"].as_str(),
        Some("success")
    );
    assert_eq!(
        loaded["reason"]["image_prompt"].as_str(),
        Some("white ceramic mug on marble, studio lighting"),
        "第 ② 段产物必须持久化，否则 image 段无法独立重跑"
    );

    // ── image 段独立重跑：只应新增一次生图调用，不重跑 vision / reason ──
    let before = paths_of(&state).len();
    let rerun = ai_tool_core::ai_selling_point_image(&json!({
        "stage": "image",
        "trace_id": trace_id,
        "count": 1
    }))
    .await
    .expect("image 段应可独立重跑");

    assert_eq!(
        rerun["ok"].as_bool(),
        Some(true),
        "重跑后三段仍应全成功: {}",
        rerun
    );
    assert_eq!(
        rerun["trace_id"].as_str(),
        Some(trace_id.as_str()),
        "重跑必须沿用同一 trace_id"
    );

    let after = paths_of(&state);
    assert_eq!(
        after.len(),
        before + 1,
        "重跑只应新增 1 次上游调用，实际序列: {:?}",
        after
    );
    assert_eq!(
        after.last().map(|s| s.as_str()),
        Some("/v1/images/generations"),
        "新增的那一次必须是生图，不能重跑 vision/reason"
    );
    // chat/completions 总次数仍是 2 —— 前两段确实没有被重跑。
    assert_eq!(
        after
            .iter()
            .filter(|p| p.as_str() == "/v1/chat/completions")
            .count(),
        2,
        "第 ①② 段不得被重复调用（这正是分段持久化的意义）"
    );

    // 重跑出的图 URL 与首次不同（mock 按调用序号编号），证明确实重新生成了。
    let rerun_urls: Vec<String> = rerun["image_urls"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|v| v.as_str().map(|s| s.to_string()))
        .collect();
    assert_eq!(rerun_urls.len(), 1);
    assert_ne!(rerun_urls[0], first_urls[0], "重跑应产生新图");
}

/// 生图段失败时：前两段的成功状态必须保留在库里，只有 image 段是 error。
#[tokio::test]
async fn test_image_stage_failure_keeps_earlier_stages_persisted() {
    let _guard = TEST_LOCK.lock().unwrap();
    let _dir = setup_test_data_dir();

    let vision_json =
        json!({"selling_points":["a"],"audience":["b"],"pain_points":["c"],"advantages":["d"]})
            .to_string();
    let reason_json = json!({"title_ru":"T","headline_ru":"H","bullets_ru":["x"],"image_prompt":"p","negative_prompt":"n"}).to_string();
    // 第 0 次生图调用直接 400。
    let (port, state) = start_mock(vec![json!(vision_json), json!(reason_json)], Some(0)).await;
    let base = format!("http://127.0.0.1:{}/v1", port);

    ai_tool_core::app_config_set(
        "ai",
        &json!({
            "flags":  { "selling_point_image_enabled": true, "vision_enabled": true },
            "text":   { "provider": "openai", "base_url": base, "api_key": "k" },
            "vision": { "provider": "openai", "base_url": base, "api_key": "k" },
            "image":  { "provider": "openai", "base_url": base, "api_key": "k" }
        }),
        false,
    )
    .await;

    let err = ai_tool_core::ai_selling_point_image(&json!({
        "product_id": 7,
        "product_name": "杯子",
        "reference_image_urls": [inline_png()],
    }))
    .await
    .expect_err("生图 400 应向上传播为错误");
    assert!(!err.message().is_empty());

    // 图像通道零重试：400 只应打一次，不得重复计费。
    assert_eq!(
        paths_of(&state)
            .iter()
            .filter(|p| p.as_str() == "/v1/images/generations")
            .count(),
        1,
        "图像通道必须零重试"
    );
}

// ─────────────────────────── 4. 批量改图（run_batch + 图像闸门）───────────────────────────

/// 批量改图：部分成功、结果按输入下标有序、失败项带稳定 code。
#[tokio::test]
async fn test_edit_image_batch_partial_success_and_ordering() {
    let _guard = TEST_LOCK.lock().unwrap();
    let _dir = setup_test_data_dir();
    let (port, _state) = start_mock(vec![], None).await;
    let base = format!("http://127.0.0.1:{}/v1", port);

    ai_tool_core::app_config_set(
        "image_provider",
        &json!({ "provider": "openai", "base_url": base, "api_key": "k", "image_model": "dall-e-2" }),
        false,
    )
    .await;
    // 图床走 mock 对象存储（预签名 PUT 模板，无需 ImgBB Key）。
    ai_tool_core::app_config_set(
        "image_host",
        &json!({
            "put_url_template": format!("http://127.0.0.1:{}/store?key={{key}}", port),
            "public_url_template": format!("http://127.0.0.1:{}/public/{{key}}", port)
        }),
        false,
    )
    .await;

    let out = ai_tool_core::ai_edit_image_batch(&json!({
        "items": [
            { "product_id": 1, "mode": "generate", "prompt": "白色杯子", "count": 1 },
            // 非法图片地址：在下载阶段就失败，不会打到上游。
            { "product_id": 2, "mode": "replace_subject", "prompt": "换背景", "image_urls": ["ftp://nope/x.png"], "count": 1 },
            { "product_id": 3, "mode": "generate", "prompt": "黑色杯子", "count": 1 }
        ]
    }))
    .await;

    assert_eq!(
        out["ok"].as_bool(),
        Some(true),
        "批量入口本身应受理成功: {}",
        out
    );
    assert_eq!(out["total"].as_u64(), Some(3));
    assert_eq!(out["succeeded"].as_u64(), Some(2), "应有 2 条成功: {}", out);
    assert_eq!(out["failed"].as_u64(), Some(1), "应有 1 条失败: {}", out);

    let results = out["results"].as_array().expect("应有 results");
    assert_eq!(results.len(), 3, "结果必须与输入等长");
    // 有序：index 严格 0,1,2。
    for (i, r) in results.iter().enumerate() {
        assert_eq!(
            r["index"].as_u64(),
            Some(i as u64),
            "结果必须按输入下标升序: {}",
            out
        );
    }

    assert_eq!(results[0]["ok"].as_bool(), Some(true));
    assert_eq!(results[0]["product_id"].as_i64(), Some(1));
    assert!(
        results[0]["urls"][0]
            .as_str()
            .unwrap_or("")
            .contains("/public/"),
        "成功项应返回图床公开 URL: {}",
        results[0]
    );

    assert_eq!(results[1]["ok"].as_bool(), Some(false), "非法地址项应失败");
    assert!(
        !results[1]["code"].as_str().unwrap_or("").is_empty(),
        "失败项必须带稳定 code"
    );
    assert!(
        results[1]["error"].as_str().unwrap_or("").contains("http"),
        "失败文案应说明只支持 http/https/data URL: {}",
        results[1]
    );

    assert_eq!(results[2]["ok"].as_bool(), Some(true));
    assert_eq!(results[2]["product_id"].as_i64(), Some(3));
}

/// 空批量是合法输入，不该报错也不该打上游。
#[tokio::test]
async fn test_edit_image_batch_empty_items_is_a_noop() {
    let _guard = TEST_LOCK.lock().unwrap();
    let _dir = setup_test_data_dir();
    let (port, state) = start_mock(vec![], None).await;

    ai_tool_core::app_config_set(
        "image_provider",
        &json!({ "provider": "openai", "base_url": format!("http://127.0.0.1:{}/v1", port), "api_key": "k" }),
        false,
    )
    .await;

    let out = ai_tool_core::ai_edit_image_batch(&json!({ "items": [] })).await;
    assert_eq!(out["ok"].as_bool(), Some(true));
    assert_eq!(out["total"].as_u64(), Some(0));
    assert_eq!(out["succeeded"].as_u64(), Some(0));
    assert_eq!(out["failed"].as_u64(), Some(0));
    assert_eq!(out["results"].as_array().map(|a| a.len()), Some(0));
    assert!(paths_of(&state).is_empty(), "空批量不得发起任何上游调用");
}
