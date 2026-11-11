//! 端到端 AI/LLM 验证：用本地 axum mock 模拟 OpenAI 风格 `POST /v1/chat/completions`，
//! 在不依赖真实网络/密钥的情况下，验证请求构造（model 字段、system role）与响应解析。
//! 覆盖 Bug#1（模型选择）、Bug#4/#5（markdown JSON 鲁棒性 + system role 被使用）。
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use axum::{
    extract::State,
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::post,
    Json, Router,
};
use serde_json::{json, Value};

// 串行化各用例，避免并发修改 DATA_DIR / 静态 DB 连接。
static TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// mock 共享状态：记录最近一次请求体，并按需返回成功/错误响应。
struct MockState {
    capture: Arc<Mutex<Value>>,
    response: Value,
    return_error: bool,
    error_status: u16, // 新增：错误时返回的状态码，默认 401
}

async fn mock_handler(State(state): State<Arc<MockState>>, Json(body): Json<Value>) -> Response {
    // 记录最近一次请求体（捕获 model 与 messages 中的 system role）。
    {
        let mut cap = state.capture.lock().unwrap();
        *cap = json!({
            "model": body.get("model").cloned().unwrap_or(Value::Null),
            "messages": body.get("messages").cloned().unwrap_or(Value::Null),
            "prompt": body.get("prompt").cloned().unwrap_or(Value::Null),
        });
    }
    if state.return_error {
        (
            StatusCode::from_u16(state.error_status).unwrap_or(StatusCode::UNAUTHORIZED),
            Json(json!({"error": {"message": "insufficient balance"}})),
        )
            .into_response()
    } else {
        Json(state.response.clone()).into_response()
    }
}

/// 在 127.0.0.1:0 启动本地 mock chat/completions 服务，返回 (端口, 请求捕获器)。
async fn start_mock(
    response: Value,
    return_error: bool,
    error_status: u16,
) -> (u16, Arc<Mutex<Value>>) {
    let capture = Arc::new(Mutex::new(Value::Null));
    let state = Arc::new(MockState {
        capture: capture.clone(),
        response,
        return_error,
        error_status,
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let app = Router::new()
        .route("/v1/chat/completions", post(mock_handler))
        .route("/v1/images/generations", post(mock_handler))
        .with_state(state);
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    // 短暂让出，确保 mock 进入 accept 循环，避免首个请求连接被拒。
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    (port, capture)
}

fn setup_test_data_dir() -> String {
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("ai-product-tool-test-mock-{}", ts));
    std::fs::create_dir_all(&dir).unwrap();
    std::env::set_var("DATA_DIR", &dir);
    dir.to_string_lossy().to_string()
}

/// 用例 1：文本生成（openai，模型选择 + system role 验证）。
#[tokio::test]
async fn test_ai_optimize_text_openai_model_and_system() {
    let _guard = TEST_LOCK.lock().unwrap();
    let _dir = setup_test_data_dir();

    let (port, capture) = start_mock(
        json!({"choices":[{"message":{"content":"Красная кружка"}}]}),
        false,
        0,
    )
    .await;
    let base_url = format!("http://127.0.0.1:{}/v1", port);

    let r = ai_tool_core::app_config_set(
        "llm",
        &json!({
            "provider": "openai",
            "base_url": base_url,
            "api_key": "test-key",
            "model": "gpt-4o"
        }),
        false,
    )
    .await;
    assert!(r["ok"].as_bool().unwrap(), "llm 配置写入应成功: {:?}", r);

    let res = ai_tool_core::ai_optimize_text(1, "title", &json!({"original": "红色杯子"})).await;
    assert_eq!(res["ok"].as_bool(), Some(true), "文本生成应成功: {:?}", res);
    assert_eq!(res["result"].as_str(), Some("Красная кружка"));

    let cap = capture.lock().unwrap();
    assert_eq!(
        cap["model"].as_str(),
        Some("gpt-4o"),
        "应透传文本模型 gpt-4o (Bug#1)"
    );
    let msgs = cap["messages"].as_array().expect("请求应包含 messages");
    assert!(
        msgs.iter().any(|m| m["role"].as_str() == Some("system")),
        "请求应携带 system role 消息 (Bug#5): {:?}",
        msgs
    );
}

/// 用例 2：类目映射（deepseek，markdown JSON 鲁棒性 + 模型选择验证）。
#[tokio::test]
async fn test_category_mapping_deepseek_markdown_json() {
    let _guard = TEST_LOCK.lock().unwrap();
    let _dir = setup_test_data_dir();

    let (port, capture) = start_mock(
        json!({"choices":[{"message":{"content":"```json\n{\"description_category_id\":12345,\"type_id\":678,\"confidence\":0.92}\n```"}}]}),
        false,
        0,
    )
    .await;
    let base_url = format!("http://127.0.0.1:{}/v1", port);

    let r = ai_tool_core::app_config_set(
        "llm",
        &json!({
            "provider": "deepseek",
            "base_url": base_url,
            "api_key": "test-key",
            "model": "deepseek-chat"
        }),
        false,
    )
    .await;
    assert!(r["ok"].as_bool().unwrap(), "llm 配置写入应成功: {:?}", r);

    let res = ai_tool_core::category_mapping_recommend("手机保护壳").await;
    assert_eq!(res["ok"].as_bool(), Some(true), "类目映射应成功: {:?}", res);
    assert_eq!(
        res["mapping"]["description_category_id"].as_i64(),
        Some(12345),
        "markdown JSON 应被稳健解析 (Bug#4)"
    );
    assert_eq!(res["mapping"]["type_id"].as_i64(), Some(678));

    let cap = capture.lock().unwrap();
    assert_eq!(
        cap["model"].as_str(),
        Some("deepseek-chat"),
        "应透传 deepseek-chat 模型 (Bug#1)"
    );
}

/// 用例 3：错误路径（HTTP 401 应返回可观测的失败）。
#[tokio::test]
async fn test_ai_optimize_text_error_401() {
    let _guard = TEST_LOCK.lock().unwrap();
    let _dir = setup_test_data_dir();

    let (port, _capture) = start_mock(Value::Null, true, 401).await;
    let base_url = format!("http://127.0.0.1:{}/v1", port);

    let r = ai_tool_core::app_config_set(
        "llm",
        &json!({
            "provider": "openai",
            "base_url": base_url,
            "api_key": "test-key",
            "model": "gpt-4o"
        }),
        false,
    )
    .await;
    assert!(r["ok"].as_bool().unwrap(), "llm 配置写入应成功: {:?}", r);

    let res = ai_tool_core::ai_optimize_text(1, "title", &json!({"original": "x"})).await;
    assert_eq!(
        res["ok"].as_bool(),
        Some(false),
        "401 应返回失败: {:?}",
        res
    );
    let err = res["error"].as_str().unwrap_or("");
    assert!(
        err.contains("401") || err.contains("AI 请求失败"),
        "错误应可观测（含 401 或 AI 请求失败）: {}",
        err
    );
}

/// 用例 3b：错误路径（HTTP 402 应被分类为「额度不足/不是代码 bug」）。
#[tokio::test]
async fn test_ai_optimize_text_error_402_classified() {
    let _guard = TEST_LOCK.lock().unwrap();
    let _dir = setup_test_data_dir();

    let (port, _capture) = start_mock(Value::Null, true, 402).await;
    let base_url = format!("http://127.0.0.1:{}/v1", port);

    let r = ai_tool_core::app_config_set(
        "llm",
        &json!({
            "provider": "openai",
            "base_url": base_url,
            "api_key": "test-key",
            "model": "gpt-4o"
        }),
        false,
    )
    .await;
    assert!(r["ok"].as_bool().unwrap(), "llm 配置写入应成功: {:?}", r);

    let res = ai_tool_core::ai_optimize_text(1, "title", &json!({"original": "x"})).await;
    assert_eq!(
        res["ok"].as_bool(),
        Some(false),
        "402 应返回失败: {:?}",
        res
    );
    let err = res["error"].as_str().unwrap_or("");
    assert!(err.contains("402"), "错误应包含状态码 402: {}", err);
    assert!(
        err.contains("额度不足"),
        "402 应被分类为额度不足提示: {}",
        err
    );
    assert!(
        err.contains("不是代码 bug"),
        "402 提示应明确指出这不是代码 bug: {}",
        err
    );
}

/// 用例 4：图片生成（openai，image_model 键透传验证 Bug#3）。
/// 走真实 `factory::build_ai` 路径，确认 `image_provider` 配置里的 `image_model`
/// 被正确读取并作为 `model` 字段发往 images/generations。
#[tokio::test]
async fn test_ai_edit_image_openai_image_model() {
    let _guard = TEST_LOCK.lock().unwrap();
    let _dir = setup_test_data_dir();

    let (port, capture) = start_mock(
        json!({"data":[{"url":"https://example.com/gen.png"}]}),
        false,
        0,
    )
    .await;
    let base_url = format!("http://127.0.0.1:{}/v1", port);

    let cfg = json!({
        "provider": "openai",
        "base_url": base_url,
        "api_key": "test-key",
        "image_model": "dall-e-3"
    });
    let ai = ai_tool_core::adapter_port::factory::build_ai(&cfg);
    let req = ai_tool_core::adapter_port::ai_port::ImageEditRequest {
        mode: "".to_string(),
        image_urls: vec![],
        reference_image_urls: vec![],
        prompt: "a red coffee cup on white background".to_string(),
        count: 1,
    };
    let urls = ai.edit_image(req).await.expect("图片生成应成功");
    assert_eq!(urls, vec!["https://example.com/gen.png".to_string()]);

    let cap = capture.lock().unwrap();
    assert_eq!(
        cap["model"].as_str(),
        Some("dall-e-3"),
        "图片生成应透传 image_model=dall-e-3 (Bug#3)"
    );
    assert_eq!(
        cap["prompt"].as_str(),
        Some("a red coffee cup on white background"),
        "图片生成应携带 prompt"
    );
}

/// 用例 5：Cline 等代理把标准 chat 响应包了一层 `data`（`{"data":{"choices":[...]}}`）。
/// 修复前 extract_content 读顶层 choices 取到 Null 会解析失败，这里验证能正确解析。
#[tokio::test]
async fn test_ai_optimize_text_wrapped_data_field() {
    let _guard = TEST_LOCK.lock().unwrap();
    let _dir = setup_test_data_dir();

    let (port, _capture) = start_mock(
        json!({"data": {"choices": [{"message": {"content": "Красная кружка"}}]}}),
        false,
        0,
    )
    .await;
    let base_url = format!("http://127.0.0.1:{}/v1", port);

    let r = ai_tool_core::app_config_set(
        "llm",
        &json!({
            "provider": "openai",
            "base_url": base_url,
            "api_key": "test-key",
            "model": "gpt-4o"
        }),
        false,
    )
    .await;
    assert!(r["ok"].as_bool().unwrap(), "llm 配置写入应成功: {:?}", r);

    let res = ai_tool_core::ai_optimize_text(1, "title", &json!({"original": "红色杯子"})).await;
    assert_eq!(
        res["ok"].as_bool(),
        Some(true),
        "包装 data 响应应解析成功: {:?}",
        res
    );
    assert_eq!(
        res["result"].as_str(),
        Some("Красная кружка"),
        "包装 data 响应应能提取 content"
    );
}

/// 用例 6：Cline 等代理把标准 image 响应也包了一层 `data`（`{"data":{"data":[{url}]}}`）。
/// 验证 edit_image 能从包装结构里取出 url。
#[tokio::test]
async fn test_ai_edit_image_wrapped_data_field() {
    let _guard = TEST_LOCK.lock().unwrap();
    let _dir = setup_test_data_dir();

    let (port, _capture) = start_mock(
        json!({"data": {"data": [{"url": "https://example.com/gen.png"}]}}),
        false,
        0,
    )
    .await;
    let base_url = format!("http://127.0.0.1:{}/v1", port);

    let cfg = json!({
        "provider": "openai",
        "base_url": base_url,
        "api_key": "test-key",
        "image_model": "dall-e-3"
    });
    let ai = ai_tool_core::adapter_port::factory::build_ai(&cfg);
    let req = ai_tool_core::adapter_port::ai_port::ImageEditRequest {
        mode: "".to_string(),
        image_urls: vec![],
        reference_image_urls: vec![],
        prompt: "a red coffee cup on white background".to_string(),
        count: 1,
    };
    let urls = ai
        .edit_image(req)
        .await
        .expect("包装 data 图片响应应解析成功");
    assert_eq!(urls, vec!["https://example.com/gen.png".to_string()]);
}

/// 用例 7：属性参数 AI 一键填充端点——验证 LLM 返回的字段经过白名单过滤、数值规整、
/// target_audience 归一化后正确返回（mock LLM 返回 14 白名单字段 + 2 个应被丢弃的 URL/枚举字段）。
#[tokio::test]
async fn test_ai_fill_params_whitelist_and_normalize() {
    let _guard = TEST_LOCK.lock().unwrap();
    let _dir = setup_test_data_dir();

    // mock 返回的 LLM 文本：含 14 白名单字段 + 2 个应被丢弃的字段（pdf_file / dangerous_goods_class）
    let llm_text = r#"{
        "target_audience": "成人",
        "shelf_life_days": "365",
        "warranty_period": "12个月",
        "configuration": "黑色, 64GB",
        "product_weight_g": 300,
        "items_per_package": 1,
        "original_factory_quantity": 1,
        "uei_quantity": 1,
        "material": "塑料, ABS",
        "group_name": "电子配件",
        "country_of_origin": "中国",
        "child_min_age": null,
        "child_max_age": null,
        "tnved_code": "8543708000",
        "pdf_file": "https://example.com/x.pdf",
        "dangerous_goods_class": "不危险"
    }"#;

    let (port, _capture) = start_mock(
        json!({"choices": [{"message": {"content": llm_text}}]}),
        false,
        0,
    )
    .await;
    let base_url = format!("http://127.0.0.1:{}/v1", port);

    let r = ai_tool_core::app_config_set(
        "llm",
        &json!({
            "provider": "openai",
            "base_url": base_url,
            "api_key": "test-key",
            "model": "gpt-4o"
        }),
        false,
    )
    .await;
    assert!(r["ok"].as_bool().unwrap(), "llm 配置写入应成功: {:?}", r);

    let body = json!({
        "product_info": {
            "name": "无线蓝牙耳机",
            "description": "高品质无线蓝牙耳机，续航长",
            "category_name": "电子产品"
        }
    });

    let res =
        ai_tool_core::application::attribute_fill_service::AttributeFillService::fill_params_entry(
            &body,
        )
        .await;
    assert_eq!(res["ok"].as_bool(), Some(true), "参数填充应成功: {:?}", res);
    let params = res["params"].as_object().expect("params 应为对象");

    // 断言：白名单字段都在，且类型正确
    assert_eq!(params["target_audience"].as_str(), Some("成人"));
    // 数值字段应被规整为 JSON number（注意 llm_text 里 shelf_life_days 是字符串 "365"）
    assert!(
        params["shelf_life_days"].is_i64() || params["shelf_life_days"].is_f64(),
        "shelf_life_days 应为数字，实际: {:?}",
        params["shelf_life_days"]
    );
    assert_eq!(params["material"].as_str(), Some("塑料, ABS"));
    assert_eq!(params["country_of_origin"].as_str(), Some("中国"));
    assert_eq!(params["tnved_code"].as_str(), Some("8543708000"));

    // 断言：非白名单字段被丢弃
    assert!(
        params.get("pdf_file").is_none(),
        "pdf_file 不在白名单，应被丢弃"
    );
    assert!(
        params.get("dangerous_goods_class").is_none(),
        "dangerous_goods_class 不在白名单，应被丢弃"
    );

    // 断言：child_min_age / child_max_age 为 null 时不应出现在结果中（只保留有值的字段）
    assert!(params.get("child_min_age").is_none() || params["child_min_age"].is_null());
}
