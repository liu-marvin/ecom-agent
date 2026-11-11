//! 富内容种子：把采集到的 Ozon 富描述转成 Ozon 原生 `rich_content` JSON。
//!
//! 背景：`collected_products.rich_description` 有两种形态 ——
//!
//! 1. 探针抓到的原生富块 `{content:[{widgetName:...}], version:0.3}`
//!    （`pdp_field_service` 写入，源自页面 `webDescription` 的 `richAnnotationJson`）；
//! 2. 纯图型描述汇总 `{kind:"images", images:[...], html:"<img>..."}`
//!    （`enrichment_orchestrator::pdp_struct` 写入，页面描述是 DOM 渲染的图片块时）。
//!
//! 形态 1 原样直传 —— 那就是 Ozon 自己下发的结构，必然合法；
//! 形态 2 按真实样例拼成 `raShowcase/roll` 图片块（样例见测试）。
//!
//! 此前这两种形态都没有写进草稿：`collected_products` 没有 `rich_content` 列，
//! `enrich_draft_from_product` 只从 `product.rich_content` 取，于是「JSON 富内容」
//! 面板恒为空，只能等「AI 一键优化」重新生成。
//!
//! 说明：文字块（`raTextBlock`）目前没有真实样例可对照，本模块**不臆造**结构；
//! 描述正文仍由草稿 `description` 字段承载。

use serde_json::{json, Map, Value};

/// 单个富内容最多携带的描述图数量（防异常页面把上百张图塞进草稿）。
const MAX_IMAGES: usize = 30;

/// 富内容默认版本号，与 Ozon 页面下发的 `version` 一致。
const RICH_VERSION: f64 = 0.3;

/// 从采集商品派生 `rich_content`；无可用数据返回 `None`（调用方保持原值为空）。
pub(crate) fn seed_from_collected(product: &Value) -> Option<Value> {
    let desc = rich_description(product)?;
    if let Some(native) = native_rich(&desc) {
        return Some(native);
    }
    let images = description_images(&desc);
    if images.is_empty() {
        return None;
    }
    Some(image_roll(&images))
}

/// 取 `rich_description` 并归一化为 JSON 对象。
///
/// 该列可能是 JSON 文本（`SELECT *` 里以字符串返回）或已解析对象，两种都要认。
fn rich_description(product: &Value) -> Option<Value> {
    match product.get("rich_description")? {
        Value::String(s) => serde_json::from_str::<Value>(s).ok(),
        v if v.is_object() => Some(v.clone()),
        _ => None,
    }
}

/// 原生富块直传：`{content:[...]}` 非空即视为合法富内容。
///
/// Ozon 只下发 `content` / `version` 两个键，多余键不透传，避免把内部字段带进上架载荷。
fn native_rich(desc: &Value) -> Option<Value> {
    let content = desc.get("content")?.as_array()?;
    if content.is_empty() {
        return None;
    }
    let mut out = Map::new();
    out.insert("content".to_string(), json!(content));
    out.insert(
        "version".to_string(),
        desc.get("version").cloned().unwrap_or(json!(RICH_VERSION)),
    );
    Some(Value::Object(out))
}

/// 纯图型描述里的图片列表：去空、去重、限量，保持页面顺序。
fn description_images(desc: &Value) -> Vec<String> {
    let Some(arr) = desc.get("images").and_then(|v| v.as_array()) else {
        return Vec::new();
    };
    let mut seen = std::collections::HashSet::new();
    arr.iter()
        .filter_map(|x| x.as_str())
        .map(|s| s.trim())
        .filter(|s| !s.is_empty() && seen.insert(*s))
        .take(MAX_IMAGES)
        .map(|s| s.to_string())
        .collect()
}

/// 拼 `raShowcase/roll` 图片块（结构逐字段对齐 Ozon 页面下发的真实富内容）。
fn image_roll(images: &[String]) -> Value {
    let blocks: Vec<Value> = images
        .iter()
        .map(|src| {
            json!({
                "img": {
                    "alt": "",
                    "position": "width_full",
                    "positionMobile": "width_full",
                    "src": src,
                    "srcMobile": src,
                },
                "imgLink": "",
            })
        })
        .collect();
    json!({
        "content": [{
            "blocks": blocks,
            "type": "roll",
            "widgetName": "raShowcase",
        }],
        "version": RICH_VERSION,
    })
}
