use super::*;
use serde_json::json;

fn category(attrs: Vec<Value>) -> Value {
    json!({
        "cid": "111",
        "attributes_json": serde_json::to_string(&attrs).unwrap(),
    })
}

fn product(kv: Vec<(String, String)>) -> Value {
    let all: Vec<Value> = kv
        .into_iter()
        .map(|(name, value)| json!({"name": name, "value": value}))
        .collect();
    json!({
        "brand": "OEM",
        "country_of_origin": "Китай",
        "characteristics_all": all,
    })
}

#[test]
fn rule_based_brand_country_and_vat() {
    let cat = category(vec![
        json!({"id":"85","name":"Бренд","key":"Brand","is_required":true}),
        json!({"id":"4389","name":"Страна-изготовитель","key":"Country","is_required":true}),
        json!({"id":"999","name":"Ставка НДС","key":"Vat","is_required":false}),
    ]);
    let p = product(vec![]);
    let (out, stat) = build_local(&p, &cat);
    assert_eq!(stat.rule, 3, "brand/country/vat 三条规则");
    assert!(out
        .iter()
        .any(|m| m.id == 85 && m.values[0]["value"] == "OEM"));
    assert!(out
        .iter()
        .any(|m| m.id == 4389 && m.values[0]["value"] == "Китай"));
    assert!(out
        .iter()
        .any(|m| m.id == 999 && m.values[0]["value"] == "0"));
}

#[test]
fn brand_falls_back_to_net_brand() {
    let cat = category(vec![json!({"id":"85","name":"Бренд","is_required":true})]);
    let p = json!({"brand": "", "characteristics_all": []});
    let (out, _) = build_local(&p, &cat);
    assert_eq!(out[0].values[0]["value"], "Нет бренда");
}

#[test]
fn exact_and_fuzzy_ru_kv_align() {
    let cat = category(vec![
        json!({"id":"100","name":"Цвет","key":"Color","is_collection":false}),
        json!({"id":"101","name":"Материал","key":"Material","is_collection":false}),
    ]);
    let p = product(vec![
        ("Артикул".into(), "SKU-1".into()),           // 黑名单，应跳过
        ("Бренд".into(), "OldBrand".into()),          // 黑名单，应跳过
        ("Цвет".into(), "Черный".into()),             // 精确命中 Цвет
        ("Материал изделия".into(), "Хлопок".into()), // 模糊命中 Материал
    ]);
    let (out, stat) = build_local(&p, &cat);
    assert_eq!(stat.exact, 1, "Цвет 精确匹配");
    assert!(stat.fuzzy >= 1, "Материал 模糊匹配");
    let color = out.iter().find(|m| m.id == 100).unwrap();
    assert_eq!(color.source, "exact");
    assert_eq!(color.values[0]["value"], "Черный");
    // 黑名单特征不应出现在映射值里
    assert!(!out
        .iter()
        .any(|m| m.values.iter().any(|v| v["value"] == "SKU-1")));
}

#[test]
fn collection_splits_multi_values_and_dictionary_id() {
    let cat = category(vec![json!({
        "id":"4389","name":"Страна","key":"Country","is_collection":true,
        "dictionary_values":[{"id":"10","value":"Китай"},{"id":"11","value":"Россия"}]
    })]);
    // 注意：4389 走规则直写；这里用一个非固定 id 验证 collection 拆分
    let cat2 = category(vec![json!({
        "id":"200","name":"Размер","key":"Size","is_collection":true,
        "dictionary_values":[{"id":"20","value":"S"},{"id":"21","value":"M"}]
    })]);
    let p = product(vec![("Размер".into(), "S; M".into())]);
    let (out, _) = build_local(&p, &cat2);
    let size = out.iter().find(|m| m.id == 200).unwrap();
    assert_eq!(size.values.len(), 2, "多选拆成两个值");
    assert_eq!(size.values[0]["dictionary_value_id"], 20);
    let _ = cat; // 仅用于说明 4389 规则优先级
}

#[test]
fn unit_conversion_mm_and_gram() {
    assert_eq!(to_mm("10 см"), Some(100.0));
    assert_eq!(to_mm("250 мм"), Some(250.0));
    assert_eq!(to_gram("1.5 кг"), Some(1500.0));
    assert_eq!(to_gram("500 г"), Some(500.0));
}

#[test]
fn remaining_required_excludes_mapped() {
    let cat = category(vec![
        json!({"id":"1","name":"A","is_required":true}),
        json!({"id":"2","name":"B","is_required":true}),
        json!({"id":"3","name":"C","is_required":false}),
    ]);
    let mapped = vec![MappedAttribute {
        id: 1,
        complex_id: 0,
        values: vec![json!({"value":"x"})],
        source: "rule".into(),
        confidence: 1.0,
        name_ru: "A".into(),
        required: true,
    }];
    let remaining = remaining_required(&cat, &mapped);
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0]["id"], 2);
}

/// 回归：AI 补缺 401 时必须保留本地已匹配的属性，不能整体失败——
/// 否则采集特征一个都填不进 draft.attributes。
#[tokio::test]
async fn ai_fill_401_keeps_local_mapping() {
    use crate::adapter_port::ai_port::{AiError as PortAiError, ImageEditRequest};
    use async_trait::async_trait;

    struct FailAi;
    #[async_trait]
    impl AiPort for FailAi {
        async fn optimize_text(&self, _req: TextOptimizeRequest) -> Result<String, PortAiError> {
            Err(PortAiError::RequestFailed(
                "HTTP 401: 鉴权失败：API Key 无效".to_string(),
            ))
        }
        async fn edit_image(&self, _req: ImageEditRequest) -> Result<Vec<String>, PortAiError> {
            Ok(vec![])
        }
    }

    let cat = category(vec![
        json!({"id":"85","name":"Бренд","key":"Brand","is_required":true}),
        json!({"id":"100","name":"Цвет","key":"Color","is_required":true}),
        json!({"id":"300","name":"Гарантийный срок","key":"Warranty","is_required":true}),
    ]);
    // 采集数据里没有「Гарантийный срок」→ 该项进入 AI 补缺，从而触发降级路径。
    let p = product(vec![("Цвет".into(), "Черный".into())]);
    let ai = FailAi;
    let (out, stat) = build_mapped_attributes(&p, &cat, Some(&ai))
        .await
        .expect("AI 401 不应导致属性映射整体失败");

    assert!(out.iter().any(|m| m.id == 85), "品牌规则应保留");
    assert!(
        out.iter()
            .any(|m| m.id == 100 && m.values[0]["value"] == "Черный"),
        "精确匹配应保留"
    );
    assert_eq!(stat.unfilled_required, 1, "AI 未补上的必填项仍应统计");
}

#[test]
fn skip_top_level_and_image_url_attributes() {
    let cat = category(vec![
        json!({"id":"4194","name":"Изображение","key":"Picture","type":"ImageURL","is_required":true}),
        json!({"id":"4195","name":"Изображения","key":"Images","type":"URL","is_required":false}),
        json!({"id":"4180","name":"Название","key":"Name","type":"String","is_required":false}),
        json!({"id":"11254","name":"Rich-контент JSON","key":"RichContentJson","type":"String","is_required":false}),
        json!({"id":"8790","name":"Документ PDF","key":"PdfFile","type":"URL","is_required":false}),
        json!({"id":"23536","name":"Нужен код маркировки","key":"isMarking","type":"Boolean","is_required":false}),
        json!({"id":"8229","name":"Тип","key":"Type","type":"String","is_required":true}),
    ]);
    let p = product(vec![
        ("Изображение".into(), "https://example.com/1.jpg".into()),
        ("Название".into(), "Нож".into()),
        ("Документ PDF".into(), "https://example.com/1.pdf".into()),
    ]);

    let (out, _) = build_local(&p, &cat);
    assert!(
        out.is_empty(),
        "顶层字段与 ImageURL / PascalCase 非 import 项应跳过: {:?}",
        out
    );

    let rem = remaining_required(&cat, &out);
    assert_eq!(
        rem.len(),
        1,
        "只应保留 8229 (Тип)，4194 (ImageURL) 不进 AI 补缺"
    );
    assert_eq!(rem[0]["id"], 8229);
}

#[test]
fn country_rule_normalizes_chinese_and_uses_schema_required() {
    let cat = category(vec![
        json!({"id":"4389","name":"Страна-изготовитель","key":"Country","is_required":false}),
    ]);
    let p = json!({
        "brand": "OEM",
        "country_of_origin": "中国",
        "characteristics_all": [],
    });
    let (out, _) = build_local(&p, &cat);
    let country = out.iter().find(|m| m.id == 4389).expect("应输出 4389");
    assert_eq!(country.values[0]["value"], "Китай");
    assert!(!country.required, "应遵循 schema 的 is_required=false");
}

#[tokio::test]
async fn ai_fill_attaches_dictionary_id_and_updates_unfilled_required() {
    use crate::adapter_port::ai_port::{AiError as PortAiError, ImageEditRequest};
    use async_trait::async_trait;

    struct MockTypeAi;
    #[async_trait]
    impl AiPort for MockTypeAi {
        async fn optimize_text(&self, _req: TextOptimizeRequest) -> Result<String, PortAiError> {
            Ok(r#"[{"id": 8229, "values": [{"value": "Нож канцелярский"}]}]"#.to_string())
        }
        async fn edit_image(&self, _req: ImageEditRequest) -> Result<Vec<String>, PortAiError> {
            Ok(vec![])
        }
    }

    let cat = category(vec![
        json!({"id":"85","name":"Бренд","key":"Brand","is_required":true}),
        json!({"id":"4194","name":"Изображение","key":"Picture","type":"ImageURL","is_required":true}),
        json!({
            "id":"8229","name":"Тип","key":"Type","is_required":true,
            "dictionary_values":[
                {"id": 93303, "value": "Нож канцелярский"},
                {"id": 970859600, "value": "Скальпель канцелярский"}
            ]
        }),
    ]);
    let p = json!({"brand": "", "country_of_origin": "中国", "characteristics_all": []});
    let ai = MockTypeAi;
    let (out, stat) = build_mapped_attributes(&p, &cat, Some(&ai))
        .await
        .expect("AI 补缺应成功");

    assert_eq!(stat.ai, 1);
    assert_eq!(
        stat.unfilled_required, 0,
        "AI 补齐 8229 且 4194 已跳过，必填未填应归零"
    );
    let attr_type = out.iter().find(|m| m.id == 8229).expect("应包含 8229");
    assert_eq!(attr_type.values[0]["value"], "Нож канцелярский");
    assert_eq!(attr_type.values[0]["dictionary_value_id"], 93303);
}
