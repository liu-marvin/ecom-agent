//! `meta_fill_service.rs` 中 `mod tests` 的测试代码。
//!
//! 从生产文件抽出，避免实现与测试混排；模块内 `use super::*;` 指向原生产模块，
//! 语义与抽出前一致。

use super::*;
use crate::adapter_port::ai_port::{AiError as PortAiError, ImageEditRequest};
use async_trait::async_trait;

/// Stub AiPort：返回固定文本（沿用 `category_mapping_service` 的 mock 写法）。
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

fn service_with(response: &str) -> MetaFillService {
    let ai: Arc<dyn AiPort> = Arc::new(StubAiPort {
        response: response.to_string(),
    });
    MetaFillService::new(
        ai,
        json!({ "provider": "openai", "text_model": "gpt-4o-mini" }),
    )
}

fn sample_product_info() -> Value {
    json!({
        "name": "Nike 男士跑鞋",
        "description": "轻便透气的专业跑鞋，采用网面材质。",
        "category_name": "运动鞋",
        "attributes": [{ "name": "颜色", "value": "黑色" }],
        "bullets": ["超轻鞋底", "透气网面"],
        "images": ["https://cdn.example.com/1.jpg"]
    })
}

/// 合法 JSON：解析成功、theme_tags 去重 / 去 # / 小写、bullets 白名单过滤生效。
#[tokio::test]
async fn test_fill_parses_valid_json_and_filters_bullets() {
    let svc = service_with(
        r##"{
            "model_name": "Аккумулятор AA 2250",
            "theme_tags": ["бег", "БЕГ", "#кроссовки", "бег", "мужская_обувь"],
            "bullets": [
                {"type": "selling_point", "text": "лёгкая подошва"},
                {"type": "selling_point", "text": "дышащая сетка"},
                {"type": "advantage", "text": "уникальный дизайн"},
                {"type": "target_audience", "text": "для бега"},
                {"type": "foo", "text": "невалидный тип"}
            ]
        }"##,
    );
    let res = svc.fill(1, &sample_product_info()).await;
    assert_eq!(res["ok"].as_bool(), Some(true));
    let result = &res["result"];
    // 含西里尔的合法俄式型号被保留
    assert_eq!(result["model_name"].as_str(), Some("Аккумулятор AA 2250"));

    // theme_tags：去重 + 去 # + 小写 + 上限
    let tags = result["theme_tags"].as_array().unwrap();
    assert_eq!(tags.len(), 3, "应去重并去 # 前缀: {:?}", tags);
    assert!(tags.contains(&json!("бег")));
    assert!(tags.contains(&json!("кроссовки")));
    assert!(tags.contains(&json!("мужская_обувь")));

    // bullets：type=foo 的 bullet 应被过滤
    let bullets = result["bullets"].as_array().unwrap();
    assert_eq!(bullets.len(), 4, "type=foo 的 bullet 应被过滤");
    assert!(bullets.iter().all(|b| b["type"] != json!("foo")));
}

/// 非 JSON 输出：`ok: false` 且错误信息指出「非合法 JSON」。
#[tokio::test]
async fn test_fill_returns_error_on_invalid_json() {
    let svc = service_with("抱歉，我无法完成该请求。");
    let res = svc.fill(1, &sample_product_info()).await;
    assert_eq!(res["ok"].as_bool(), Some(false));
    let err = res["error"].as_str().unwrap_or("");
    assert!(
        err.contains("非合法 JSON"),
        "错误信息应指出 JSON 解析失败: {}",
        err
    );
}

/// 上架文案不得出现中文：bullet text 含中文（含 【卖点】 包装）必须被过滤。
#[tokio::test]
async fn test_fill_rejects_cjk_bullets() {
    let svc = service_with(
        r##"{
            "theme_tags": ["батарейки"],
            "bullets": [
                {"type": "selling_point", "text": "【卖点】 Комплект из 12 батареек"},
                {"type": "advantage", "text": "Экономия бюджета"},
                {"type": "advantage", "text": "适合家用"}
            ]
        }"##,
    );
    let res = svc.fill(1, &sample_product_info()).await;
    assert_eq!(res["ok"].as_bool(), Some(true));
    let bullets = res["result"]["bullets"].as_array().unwrap();
    assert_eq!(
        bullets.len(),
        1,
        "含中文的 bullet 必须被过滤: {:?}",
        bullets
    );
    assert_eq!(bullets[0]["text"].as_str(), Some("Экономия бюджета"));
}

/// contains_cjk：CJK 表意文字与 CJK 标点（【】）都判定为中文。
#[test]
fn test_contains_cjk() {
    assert!(contains_cjk("【卖点】 текст"));
    assert!(contains_cjk("适合家用"));
    assert!(!contains_cjk("Комплект из 12 батареек AA"));
    assert!(!contains_cjk("plain latin 123"));
}

/// bullets 中 type 不在白名单的项必须被过滤，仅保留合法类型。
#[tokio::test]
async fn test_fill_filters_bullets_with_invalid_type() {
    let svc = service_with(
        r#"{
            "model_name": "SKU-12345",
            "theme_tags": ["таг1", "таг2", "таг3"],
            "bullets": [
                {"type": "selling_point", "text": "короткая фраза"},
                {"type": "foo", "text": "невалидный тип"},
                {"type": "advantage", "text": "преимущество"},
                {"type": "bar", "text": "тоже невалидный"},
                {"type": "target_audience", "text": "для всех"}
            ]
        }"#,
    );
    let res = svc.fill(1, &sample_product_info()).await;
    assert_eq!(res["ok"].as_bool(), Some(true));
    let bullets = res["result"]["bullets"].as_array().unwrap();
    assert_eq!(bullets.len(), 3, "仅保留白名单 type 的 bullet");
    for b in bullets {
        let t = b["type"].as_str().unwrap();
        assert!(
            BULLET_TYPE_WHITELIST.contains(&t),
            "bullet.type 必须在白名单内: {}",
            t
        );
    }
}

/// model_name 字符白名单：纯拉丁数字无西里尔 / 含中文 / 超长 → 拒绝；合法俄式型号保留。
#[test]
fn filter_model_name_rejects_garbage() {
    // 合法：含西里尔的俄式型号
    assert_eq!(
        MetaFillService::filter_model_name(Some(&json!("AA-2250-Разрядник"))).as_deref(),
        Some("AA-2250-Разрядник")
    );
    // 合法：方括号包裹的 SKU 风格型号（俄罗斯电商常见命名约定如 [V9]_...）。
    //   修复前 filter_model_name 会因 `[ ]` 不在白名单而整条丢弃。
    //   西里尔占比需 > 50%（"俄式型号"语义守门），故用 [АА]_Батарейки_2700 这类。
    assert_eq!(
        MetaFillService::filter_model_name(Some(&json!("[АА]_Батарейки_2700"))).as_deref(),
        Some("[АА]_Батарейки_2700")
    );
    // 纯拉丁+数字、无西里尔 → 视为不像俄式型号，丢弃
    assert_eq!(
        MetaFillService::filter_model_name(Some(&json!("V9_Battery_145451"))),
        None
    );
    // 中文 / emoji → 拒绝
    assert_eq!(
        MetaFillService::filter_model_name(Some(&json!("电池AA"))),
        None
    );
    assert_eq!(
        MetaFillService::filter_model_name(Some(&json!("AA🔥"))),
        None
    );
    // 超长 → 拒绝
    assert_eq!(
        MetaFillService::filter_model_name(Some(&json!(&"А".repeat(81)))),
        None
    );
}

/// theme_tags 字符白名单：乱码音译（含非俄/拉字母）、纯数字 → 拒绝。
#[test]
fn filter_theme_tags_rejects_garbage() {
    let title = "Аккумуляторы AA";
    let v = json!([
        "усиликад",
        "Усиликaдkypyem",
        "12345",
        "аккумуляторы",
        "battery+plus",
        "battery!plus"
    ]);
    let tags = MetaFillService::filter_theme_tags(Some(&v), &title.to_lowercase());
    // 接受：усиликад / аккумуляторы / battery+plus
    assert!(tags.contains(&"усиликад".to_string()));
    assert!(tags.contains(&"аккумуляторы".to_string()));
    assert!(tags.contains(&"battery+plus".to_string()));
    // 拒绝：含拉丁字母混排的乱码音译 / 纯数字 / 感叹号
    assert!(!tags.contains(&"усиликaдkypyem".to_string()));
    assert!(!tags.contains(&"12345".to_string()));
    assert!(!tags.contains(&"battery!plus".to_string()));
}
