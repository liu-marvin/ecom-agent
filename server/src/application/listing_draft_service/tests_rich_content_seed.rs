//! `rich_content` 种子与型号名称派生的一致性测试。
//!
//! 结构断言对齐 Ozon 页面**真实下发**的富内容样例（见
//! `server/tmp/watch_1147962750.json` 的 `richJson`）：
//! `{"content":[{"blocks":[{"img":{...},"imgLink":""}],"type":"roll",
//! "widgetName":"raShowcase"}],"version":0.3}`。

use serde_json::json;

use super::draft_payload::derive_model_name;
use super::rich_content::seed_from_collected;

/// 原生富块（页面直接下发的 `{content:[...]}`）必须原样直传。
#[test]
fn native_rich_passes_through() {
    let native = json!({
        "content": [{
            "blocks": [{"img": {"src": "https://x/1.jpg"}, "imgLink": ""}],
            "type": "roll",
            "widgetName": "raShowcase"
        }],
        "version": 0.3
    });
    let product = json!({ "rich_description": native.to_string() });

    let seeded = seed_from_collected(&product).expect("原生富块应能直传");
    assert_eq!(
        seeded
            .get("content")
            .and_then(|v| v.as_array())
            .map(|a| a.len()),
        Some(1),
        "content 数组应原样保留"
    );
    assert_eq!(
        seeded.get("version").and_then(|v| v.as_f64()),
        Some(0.3),
        "version 应原样保留"
    );
}

/// 纯图型描述（`kind:images`）应拼成 `raShowcase/roll` 图片块。
#[test]
fn images_only_builds_ra_showcase_roll() {
    let product = json!({
        "rich_description": json!({
            "kind": "images",
            "images": ["https://ir-20.ozonstatic.cn/s3/a.jpg", "https://ir-20.ozonstatic.cn/s3/b.jpg"],
            "html": "<img src=\"https://ir-20.ozonstatic.cn/s3/a.jpg\" />"
        })
        .to_string()
    });

    let seeded = seed_from_collected(&product).expect("纯图型描述应能生成富内容");
    let widget = &seeded["content"][0];
    assert_eq!(widget["widgetName"], json!("raShowcase"));
    assert_eq!(widget["type"], json!("roll"));
    assert_eq!(
        widget["blocks"].as_array().map(|a| a.len()),
        Some(2),
        "两张描述图应生成两个图片块"
    );
    // 逐字段对齐真实样例，避免多写/漏写键导致 Ozon 侧拒收。
    assert_eq!(
        widget["blocks"][0],
        json!({
            "img": {
                "alt": "",
                "position": "width_full",
                "positionMobile": "width_full",
                "src": "https://ir-20.ozonstatic.cn/s3/a.jpg",
                "srcMobile": "https://ir-20.ozonstatic.cn/s3/a.jpg"
            },
            "imgLink": ""
        })
    );
    assert_eq!(seeded["version"], json!(0.3));
}

/// 重复图 / 空串要去掉，否则富内容里会出现重复图块。
#[test]
fn duplicate_and_blank_images_are_dropped() {
    let product = json!({
        "rich_description": json!({
            "kind": "images",
            "images": ["https://x/1.jpg", "https://x/1.jpg", "", "https://x/2.jpg"]
        })
        .to_string()
    });

    let seeded = seed_from_collected(&product).expect("去重后仍有图");
    assert_eq!(
        seeded["content"][0]["blocks"].as_array().map(|a| a.len()),
        Some(2)
    );
}

/// 没有富描述 / 空 content / 非法 JSON 一律返回 None，不能凭空造内容。
#[test]
fn no_usable_description_returns_none() {
    let cases = [
        json!({}),
        json!({ "rich_description": "" }),
        json!({ "rich_description": "not-json" }),
        json!({ "rich_description": json!({ "content": [] }).to_string() }),
        json!({ "rich_description": json!({ "kind": "images", "images": [] }).to_string() }),
    ];
    for product in cases {
        assert!(
            seed_from_collected(&product).is_none(),
            "无可用数据时不应生成富内容：{}",
            product
        );
    }
}

/// 型号名称：sku 是数字时也要取到（旧实现 `as_str()` 对数字返回 None）。
#[test]
fn model_name_falls_back_to_numeric_sku() {
    assert_eq!(
        derive_model_name(&json!({ "sku": 1432504525 })),
        "1432504525"
    );
    assert_eq!(
        derive_model_name(&json!({ "sku": 1432504525, "model_name": "BL-280" })),
        "BL-280",
        "采集到的 model_name 优先于 sku"
    );
    assert_eq!(
        derive_model_name(&json!({ "sku": 1432504525, "model_name": "   " })),
        "1432504525",
        "空白 model_name 视为缺失"
    );
    assert_eq!(derive_model_name(&json!({})), "");
}
