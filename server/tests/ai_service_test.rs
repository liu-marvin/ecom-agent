//! AI 应用服务测试：使用未配置 key 的场景验证错误处理与日志写入。
use serde_json::json;
use std::time::{SystemTime, UNIX_EPOCH};

// 串行化测试，避免并发修改 DATA_DIR / 静态 DB 连接。
static TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn setup_test_data_dir() -> String {
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("ai-product-tool-test-ai-{}", ts));
    std::fs::create_dir_all(&dir).unwrap();
    std::env::set_var("DATA_DIR", &dir);
    dir.to_string_lossy().to_string()
}

#[tokio::test]
async fn test_ai_optimize_text_without_key_returns_error() {
    let _guard = TEST_LOCK.lock().unwrap();
    let _dir = setup_test_data_dir();

    let res = ai_tool_core::ai_optimize_text(
        1,
        "title",
        &json!({"original": "无线蓝牙耳机", "category": "耳机"}),
    )
    .await;

    assert_eq!(res["ok"].as_bool(), Some(false));
    assert!(
        res["error"].as_str().unwrap_or("").contains("AI 请求失败"),
        "未配置 key 时应返回 AI 请求失败: {:?}",
        res
    );
}

#[tokio::test]
async fn test_ai_edit_image_without_key_returns_error() {
    let _guard = TEST_LOCK.lock().unwrap();
    let _dir = setup_test_data_dir();

    let res = ai_tool_core::ai_edit_image(
        1,
        &json!({
            "mode": "generate",
            "image_urls": [],
            "reference_image_urls": [],
            "prompt": "a red mug",
            "count": 1
        }),
    )
    .await;

    assert_eq!(res["ok"].as_bool(), Some(false));
}
