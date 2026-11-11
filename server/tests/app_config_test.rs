use serde_json::json;
use std::time::{SystemTime, UNIX_EPOCH};

fn setup_test_data_dir() -> String {
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("ai-product-tool-test-{}", ts));
    std::fs::create_dir_all(&dir).unwrap();
    std::env::set_var("DATA_DIR", &dir);
    dir.to_string_lossy().to_string()
}

#[tokio::test]
async fn test_app_config_round_trip() {
    let _dir = setup_test_data_dir();
    let r = ai_tool_core::app_config_set("llm", &json!({"provider":"deepseek"}), false).await;
    assert!(r["ok"].as_bool().unwrap());
    let v = ai_tool_core::app_config_get("llm").await;
    assert_eq!(v["provider"].as_str().unwrap(), "deepseek");
}
