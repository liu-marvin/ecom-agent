//! `draft_xlsx_export` 单测：字段映射 + 端到端「结果仍是真模板」验证。
use super::*;
use crate::tests_support::{setup_test_db, CONFIG_DB_LOCK};
use serde_json::json;
use std::io::{Cursor, Read};
use tokio;
use zip::read::ZipArchive;

/// 端到端测试用的通用模板字节（与 `TEMPLATE_XLSX` 同一份，不写死任何分类专用模板）。
const TEMPLATE: &[u8] = ozon_template_xlsx::TEMPLATE_XLSX;

fn zip_entry(bytes: &[u8], name: &str) -> Vec<u8> {
    let mut archive = ZipArchive::new(Cursor::new(bytes)).expect("产物应为合法 xlsx(zip)");
    let mut file = archive
        .by_name(name)
        .unwrap_or_else(|_| panic!("缺少条目 {}", name));
    let mut data = Vec::new();
    file.read_to_end(&mut data).expect("条目应可解压");
    data
}

fn sheet_xml(bytes: &[u8]) -> String {
    String::from_utf8(zip_entry(bytes, "xl/worksheets/sheet1.xml")).expect("主表应为 UTF-8")
}

/// 与 `listing_drafts` 新草稿（id 16/17/18）一致：业务字段在 extra_data
/// （仓储层会平铺到顶层），dimensions 用带单位的键名，attributes 为空数组。
fn real_shape_draft() -> Value {
    json!({
        "id": 18,
        "offer_id": "4834340420",
        "name": "Аэрогриль Cosori Dual Blaze 2 тэна, 6,4л керамическая чаша",
        "description": "空气炸锅描述",
        "type_id": 94972,
        "price": 12142.51,
        "old_price": 17988.06,
        "currency_code": "RUB",
        "barcode": "2005320384197",
        "primary_image": "https://ir-20.ozonstatic.cn/s3/multimedia-a.jpg",
        "images": ["https://ir-20.ozonstatic.cn/s3/multimedia-a.jpg",
                   "https://ir-20.ozonstatic.cn/s3/multimedia-b.jpg"],
        "attributes": [],
        "dimensions": { "height_mm": 350, "length_mm": 390, "weight_g": 6220, "width_mm": 300 },
        "ozon_sku": "",
        "extra_data": {
            "brand": "",
            "category_name": "Аэрогрили",
            "country_of_origin": "Китай",
            "model_name": "4834340420",
            "package_dimensions": { "height_mm": 350, "length_mm": 390, "weight_g": 6220, "width_mm": 300 },
            "product_weight_g": 6220,
            "rich_content": { "content": [] },
            "sku": "4834340420",
            "subject_tags": ["аэрогриль_cosori", "аэрогриль_для_дома"]
        },
        // 仓储层平铺后的顶层键（get_by_ids 的 merge_extra_data 结果）
        "brand": "",
        "category_name": "Аэрогрили",
        "country_of_origin": "Китай",
        "model_name": "4834340420",
        "product_weight_g": 6220,
        "sku": "4834340420",
        "subject_tags": ["аэрогриль_cosori", "аэрогриль_для_дома"]
    })
}

/// 老草稿（id 14/15）形态：extra_data 只有 5 个键，缺 barcode / description /
/// subject_tags / product_weight_g / sku；货号是小写带连字符的 `offer-3-761`。
fn old_shape_draft() -> Value {
    let rich = json!({
        "content": [{
            "blocks": [{
                "img": {
                    "src": "https://ir-20.ozonstatic.cn/s3/multimedia-1-q/7479674954.jpg",
                    "srcMobile": "https://ir-20.ozonstatic.cn/s3/multimedia-1-q/7479674954.jpg",
                    "alt": ""
                }
            }]
        }]
    });
    json!({
        "id": 14,
        "offer_id": "offer-3-761",
        "name": "высокоскоростной наконечник турбинный с подсветкой",
        "description": "",
        "price": 1449.21,
        "currency_code": "RUB",
        "barcode": "",
        "ozon_sku": "",
        "attributes": [],
        "dimensions": { "height_mm": 80.0, "length_mm": 200.0, "weight_g": 242.0, "width_mm": 160.0 },
        "primary_image": "https://ir-20.ozonstatic.cn/s3/multimedia-a.jpg",
        "images": ["https://ir-20.ozonstatic.cn/s3/multimedia-a.jpg"],
        "extra_data": {
            "category_name": "Специальные инструменты",
            "country_of_origin": "Китай",
            "model_name": "4176908568",
            "warranty_period": "6 месяцев",
            "rich_content": rich
        },
        "category_name": "Специальные инструменты",
        "country_of_origin": "Китай",
        "model_name": "4176908568",
        "rich_content": rich
    })
}

#[test]
fn build_column_map_maps_all_known_fields() {
    let headers = ozon_template_xlsx::parse_sheet1_headers(TEMPLATE).expect("解析模板表头应成功");
    let map = build_column_map(&headers);
    assert_eq!(map.get(&FieldKey::OfferId), Some(&2));
    assert_eq!(map.get(&FieldKey::Name), Some(&3));
    assert_eq!(map.get(&FieldKey::Price), Some(&4));
    assert_eq!(map.get(&FieldKey::Sku), Some(&7));
    assert_eq!(map.get(&FieldKey::Barcode), Some(&8));
    assert_eq!(map.get(&FieldKey::PrimaryImage), Some(&14));
    assert_eq!(map.get(&FieldKey::Brand), Some(&17));
    assert_eq!(map.get(&FieldKey::ModelName), Some(&18));
    assert_eq!(map.get(&FieldKey::Type), Some(&20));
    assert_eq!(map.get(&FieldKey::Weight), Some(&10));
    assert_eq!(map.get(&FieldKey::ProductWeight), Some(&21));
    assert_eq!(map.get(&FieldKey::SubjectTags), Some(&24));
    assert_eq!(map.get(&FieldKey::Country), Some(&31));
    assert!(!map.values().any(|&c| c == 1));
    assert!(!map.values().any(|&c| c == 36 || c == 37));
}

#[test]
fn numeric_fields_are_limited_to_price_and_dimensions() {
    assert!(is_numeric_field(FieldKey::Price));
    assert!(is_numeric_field(FieldKey::Weight));
    assert!(is_numeric_field(FieldKey::ProductWeight));
    // 条码/SKU 即便纯数字也必须按文本写，否则前导零/长码会被 Excel 改成科学计数法。
    assert!(!is_numeric_field(FieldKey::Barcode));
    assert!(!is_numeric_field(FieldKey::Sku));
    assert!(!is_numeric_field(FieldKey::Brand));
    assert!(!is_numeric_field(FieldKey::Type));
}

#[test]
fn map_draft_fills_core_and_attribute_fields() {
    let draft = json!({
        "offer_id": "OF-001",
        "name": "测试商品",
        "price": 1000.0,
        "old_price": 1200.0,
        "currency_code": "RUB",
        "barcode": "46012345",
        "ozon_sku": "SKU-9",
        "primary_image": "https://img/a.jpg",
        "images": ["https://img/b.jpg", "https://img/c.jpg"],
        "description": "好商品",
        "type_id": 12345,
        "category_name": "空气炸锅",
        "dimensions": { "weight": 500.0, "width": 100.0, "height": 200.0, "length": 300.0 },
        "attributes": [
            { "id": 85, "values": [ { "value": "MyBrand" } ], "name": "Бренд" },
            { "id": 11254, "values": [ { "value": "{\"k\":1}" } ] },
            { "id": 7000, "values": [ { "value": "铝合金" } ], "_name": "材料" }
        ]
    });
    let m = map_draft_to_fields(&draft, 0.08, Some("碗碟架"), TEMPLATE); // 1 RUB = 0.08 CNY
    assert_eq!(m.get(&FieldKey::OfferId).unwrap(), "OF001");
    assert_eq!(m.get(&FieldKey::Name).unwrap(), "测试商品");
    assert_eq!(m.get(&FieldKey::Price).unwrap(), "80");
    assert_eq!(m.get(&FieldKey::OldPrice).unwrap(), "96");
    assert_eq!(m.get(&FieldKey::Barcode).unwrap(), "46012345");
    assert_eq!(m.get(&FieldKey::Sku).unwrap(), "SKU-9");
    assert_eq!(m.get(&FieldKey::Weight).unwrap(), "500");
    assert_eq!(m.get(&FieldKey::Width).unwrap(), "100");
    assert_eq!(m.get(&FieldKey::PrimaryImage).unwrap(), "https://img/a.jpg");
    assert_eq!(
        m.get(&FieldKey::ExtraImages).unwrap(),
        "https://img/b.jpg\nhttps://img/c.jpg"
    );
    assert_eq!(m.get(&FieldKey::Brand).unwrap(), "MyBrand");
    assert_eq!(m.get(&FieldKey::RichContent).unwrap(), "{\"k\":1}");
    // 类型列只接受模板字典内的值；显式指定时用字典值，不是类目名也不是 type_id。
    assert_eq!(m.get(&FieldKey::Type).unwrap(), "碗碟架");
    assert_eq!(m.get(&FieldKey::Description).unwrap(), "好商品");
    assert_eq!(m.get(&FieldKey::Material).unwrap(), "铝合金");
    assert_eq!(m.get(&FieldKey::ModelName).unwrap(), "OF001");
    // 净重缺失时回退毛重。
    assert_eq!(m.get(&FieldKey::ProductWeight).unwrap(), "500");
}

#[test]
fn real_draft_shape_fills_the_three_original_red_boxes() {
    let m = map_draft_to_fields(&real_shape_draft(), 0.08, None, TEMPLATE);
    // ① 尺寸和毛重：四个必填数值列都要有值。
    assert_eq!(m.get(&FieldKey::Weight).unwrap(), "6220");
    assert_eq!(m.get(&FieldKey::Width).unwrap(), "300");
    assert_eq!(m.get(&FieldKey::Height).unwrap(), "350");
    assert_eq!(m.get(&FieldKey::Length).unwrap(), "390");
    assert_eq!(m.get(&FieldKey::ProductWeight).unwrap(), "6220");
    // ② 品牌必填：草稿 brand 为空 → 官方「无品牌」；型号名取 model_name。
    assert_eq!(m.get(&FieldKey::Brand).unwrap(), "无品牌");
    assert_eq!(m.get(&FieldKey::ModelName).unwrap(), "4834340420");
    // ③ 类型：俄语类目名不在家居模板字典里 → 留空，不再报「属性值无效」。
    assert_eq!(m.get(&FieldKey::Type).unwrap(), "");
    assert_ne!(m.get(&FieldKey::Type).unwrap(), "94972");
    // 原产国从 extra_data.country_of_origin 归一化成字典里的「中国」。
    assert_eq!(m.get(&FieldKey::Country).unwrap(), "中国");
    // SKU 与附加图。
    assert_eq!(m.get(&FieldKey::Sku).unwrap(), "4834340420");
    assert_eq!(
        m.get(&FieldKey::ExtraImages).unwrap(),
        "https://ir-20.ozonstatic.cn/s3/multimedia-b.jpg"
    );
}

#[test]
fn old_draft_shape_fills_every_blank_column() {
    // 对应本轮截图：货号格式、条形码、净重、简介、主题标签、原产国、富内容。
    let m = map_draft_to_fields(&old_shape_draft(), 0.08, None, TEMPLATE);
    assert_eq!(m.get(&FieldKey::OfferId).unwrap(), "OFFER3761");
    assert_eq!(
        m.get(&FieldKey::Sku).unwrap(),
        "4176908568",
        "无 sku 时回退 model_name"
    );
    assert_eq!(m.get(&FieldKey::Barcode).unwrap(), "2000000000014");
    assert_eq!(
        m.get(&FieldKey::ProductWeight).unwrap(),
        "242",
        "净重回退毛重"
    );
    assert_eq!(m.get(&FieldKey::Weight).unwrap(), "242");
    assert!(
        m.get(&FieldKey::Description)
            .unwrap()
            .contains("наконечник"),
        "简介回退商品名"
    );
    assert_eq!(
        m.get(&FieldKey::SubjectTags).unwrap(),
        "#Специальныеинструменты"
    );
    assert_eq!(m.get(&FieldKey::Country).unwrap(), "中国");
    assert_eq!(m.get(&FieldKey::Brand).unwrap(), "无品牌");
    assert_eq!(m.get(&FieldKey::ModelName).unwrap(), "4176908568");
    // 富内容：官方 CDN 图片保留，且不含任何站外链接。
    let rich = m.get(&FieldKey::RichContent).unwrap();
    assert!(
        rich.contains("ozonstatic.cn"),
        "富内容应保留 Ozon CDN 图片：{}",
        rich
    );
    assert!(!rich.contains("ozon.ru/product"), "不得残留商品页链接");
}

#[test]
fn rich_content_drops_external_product_links() {
    let draft = json!({
        "id": 15,
        "offer_id": "offer-3-762",
        "extra_data": {
            "rich_content": {
                "content": [{
                    "blocks": [
                        { "img": { "src": "https://ir-20.ozonstatic.cn/s3/multimedia-u/10488233514.jpg" } },
                        { "text": "купить https://www.ozon.ru/product/universalnye-stripper-2-v-1-123456789/" }
                    ]
                }]
            }
        },
        "rich_content": {
            "content": [{
                "blocks": [
                    { "img": { "src": "https://ir-20.ozonstatic.cn/s3/multimedia-u/10488233514.jpg" } },
                    { "text": "купить https://www.ozon.ru/product/universalnye-stripper-2-v-1-123456789/" }
                ]
            }]
        }
    });
    let rich = map_draft_to_fields(&draft, 0.08, None, TEMPLATE)
        .get(&FieldKey::RichContent)
        .cloned()
        .unwrap_or_default();
    assert!(
        !rich.contains("ozon.ru/product"),
        "站外/商品页链接必须被剥离：{}",
        rich
    );
    assert!(!rich.contains("fast-fix"), "幻觉文档链接不得进入上架文件");
    assert!(
        rich.contains("ozonstatic.cn"),
        "剥离链接后仍应保留 Ozon CDN 图片：{}",
        rich
    );
}

#[test]
fn sku_falls_back_to_extra_data_and_model_name() {
    let nested = json!({
        "offer_id": "5668052528",
        "ozon_sku": "",
        "extra_data": { "sku": 5668052528i64 }
    });
    assert_eq!(
        map_draft_to_fields(&nested, 0.08, None, TEMPLATE)
            .get(&FieldKey::Sku)
            .unwrap(),
        "5668052528"
    );
    let flat = json!({ "offer_id": "2923451776", "sku": "2923451776" });
    assert_eq!(
        map_draft_to_fields(&flat, 0.08, None, TEMPLATE)
            .get(&FieldKey::Sku)
            .unwrap(),
        "2923451776"
    );
    let only_model = json!({ "offer_id": "offer-3-761", "model_name": "4176908568" });
    assert_eq!(
        map_draft_to_fields(&only_model, 0.08, None, TEMPLATE)
            .get(&FieldKey::Sku)
            .unwrap(),
        "4176908568"
    );
    let both = json!({ "ozon_sku": "999888777", "sku": "123", "model_name": "456" });
    assert_eq!(
        map_draft_to_fields(&both, 0.08, None, TEMPLATE)
            .get(&FieldKey::Sku)
            .unwrap(),
        "999888777"
    );
    let none = json!({ "offer_id": "X", "type_id": 971042092 });
    assert_eq!(
        map_draft_to_fields(&none, 0.08, None, TEMPLATE)
            .get(&FieldKey::Sku)
            .unwrap(),
        ""
    );
}

#[test]
fn offer_id_and_barcode_follow_ozon_rules() {
    assert_eq!(normalize_offer_id("offer-3-761", 14), "OFFER3761");
    assert_eq!(normalize_offer_id("5668052528", 16), "5668052528");
    assert_eq!(normalize_offer_id("", 99), "APT99");
    assert_eq!(fallback_barcode(14), "2000000000014");
    assert_eq!(fallback_barcode(16), "2000000000016");
    assert_eq!(fallback_barcode(14).len(), 13);
    assert_eq!(fallback_barcode(0), "");
    // 同一草稿重复导出条码不变。
    assert_eq!(fallback_barcode(14), fallback_barcode(14));
}

#[test]
fn type_override_only_accepts_dictionary_values() {
    assert_eq!(
        resolve_type_value(TEMPLATE, "垃圾桶").as_deref(),
        Some("垃圾桶")
    );
    assert_eq!(
        resolve_type_value(TEMPLATE, "  碗碟架  ").as_deref(),
        Some("碗碟架")
    );
    assert_eq!(resolve_type_value(TEMPLATE, "Аэрогрили"), None);
    assert_eq!(resolve_type_value(TEMPLATE, "空气炸锅"), None);
    assert_eq!(resolve_type_value(TEMPLATE, ""), None);
    let draft = real_shape_draft();
    assert_eq!(
        map_draft_to_fields(&draft, 0.08, Some("垃圾桶"), TEMPLATE)
            .get(&FieldKey::Type)
            .unwrap(),
        "垃圾桶"
    );
    // 非法 override 不会把俄语类目名塞回去（handler 会提前拦 400，这里做双保险）。
    assert_eq!(
        map_draft_to_fields(&draft, 0.08, Some("Аэрогрили"), TEMPLATE)
            .get(&FieldKey::Type)
            .unwrap(),
        ""
    );
}

#[test]
fn nested_extra_data_alone_also_works() {
    let draft = json!({
        "id": 20,
        "offer_id": "X-1",
        "attributes": [],
        "extra_data": {
            "brand": "Kenwood",
            "model_name": "KWL90",
            "category_name": "Кухонные машины",
            "country_of_origin": "Китай",
            "package_dimensions": { "weight_g": 12280, "width_mm": 395, "height_mm": 385, "length_mm": 200 }
        }
    });
    let m = map_draft_to_fields(&draft, 0.08, None, TEMPLATE);
    assert_eq!(m.get(&FieldKey::Brand).unwrap(), "Kenwood");
    assert_eq!(m.get(&FieldKey::ModelName).unwrap(), "KWL90");
    assert_eq!(m.get(&FieldKey::Type).unwrap(), "");
    assert_eq!(m.get(&FieldKey::Country).unwrap(), "中国");
    assert_eq!(m.get(&FieldKey::Weight).unwrap(), "12280");
    assert_eq!(m.get(&FieldKey::Length).unwrap(), "200");
    assert_eq!(m.get(&FieldKey::Barcode).unwrap(), "2000000000020");
    assert_eq!(m.get(&FieldKey::OfferId).unwrap(), "X1");
}

#[test]
fn subject_tags_follow_template_rules() {
    let draft = json!({ "subject_tags": ["  аэрогриль ", "#дом", "a".repeat(40)] });
    let m = map_draft_to_fields(&draft, 0.08, None, TEMPLATE);
    assert_eq!(m.get(&FieldKey::SubjectTags).unwrap(), "#аэрогриль #дом");
}

#[test]
fn brand_is_never_blank_and_type_is_never_numeric_id() {
    let m = map_draft_to_fields(
        &json!({ "offer_id": "X", "name": "Y", "type_id": 971042092 }),
        0.08,
        None,
        TEMPLATE,
    );
    assert_eq!(m.get(&FieldKey::Brand).unwrap(), "无品牌");
    assert_eq!(m.get(&FieldKey::ModelName).unwrap(), "X");
    assert_eq!(m.get(&FieldKey::Type).unwrap(), "");
    assert_eq!(m.get(&FieldKey::Barcode).unwrap(), "");
    assert_eq!(m.get(&FieldKey::Weight).unwrap(), "");
    assert_eq!(m.get(&FieldKey::Description).unwrap(), "Y");
}

#[test]
fn country_dictionary_is_localized() {
    assert_eq!(normalize_country("Китай"), "中国");
    assert_eq!(normalize_country("China"), "中国");
    assert_eq!(normalize_country("Россия"), "俄罗斯");
    assert_eq!(normalize_country("日本"), "日本");
    assert_eq!(normalize_country("Германия"), "", "词典外俄文原文不得写入");
    assert_eq!(normalize_country(""), "");
}

#[test]
fn to_cny_handles_currencies() {
    assert_eq!(to_cny(100.0, "RUB", 0.08), 8.0);
    assert_eq!(to_cny(100.0, "CNY", 0.08), 100.0);
    assert_eq!(to_cny(100.0, "RUB", 0.0), 100.0);
    assert_eq!(to_cny(0.0, "RUB", 0.08), 0.0);
}

#[tokio::test]
async fn build_xlsx_bytes_produces_the_real_template_with_rows() {
    let drafts = vec![
        json!({
            "id": 31,
            "offer_id": "OF-001",
            "name": "测试商品",
            "price": 1000.0,
            "currency_code": "RUB",
            "barcode": "46012345",
            "dimensions": { "weight": 500.0 },
            "attributes": [ { "id": 85, "values": [ { "value": "MyBrand" } ] } ]
        }),
        json!({ "id": 32, "offer_id": "OF-002", "name": "第二件" }),
    ];
    let bytes = build_xlsx_bytes(&drafts, 0.08, None, TEMPLATE)
        .await
        .expect("生成 xlsx 应成功");
    assert!(!bytes.is_empty());

    // ① 仍是原模板：10 张表、共享字符串、校验规则齐全。
    let workbook =
        String::from_utf8(zip_entry(&bytes, "xl/workbook.xml")).expect("workbook.xml 应可读");
    for name in [
        "模板",
        "configs",
        "info",
        "validation",
        "Ozon.视频",
        "PDF 文件",
    ] {
        assert!(workbook.contains(name), "应保留工作表 {}", name);
    }
    let xml = sheet_xml(&bytes);
    assert!(xml.contains("货号*"), "应保留模板第 2 行列头");
    assert!(xml.contains("<dataValidations"), "应保留模板下拉校验");
    assert!(xml.contains("<row r=\"2\""), "表头行仍在");

    // ② 数据落在 row 5 / row 6，数值列写 <v>，文本列写 inlineStr。
    assert!(xml.contains(
        "<c r=\"B5\" s=\"4\" t=\"inlineStr\"><is><t xml:space=\"preserve\">OF001</t></is></c>"
    ));
    assert!(
        xml.contains("<c r=\"D5\" s=\"5\"><v>80</v></c>"),
        "1000₽×0.08=80¥ 且为数值单元格"
    );
    assert!(
        xml.contains("<c r=\"J5\" s=\"4\"><v>500</v></c>"),
        "毛重 500 克为数值"
    );
    assert!(xml.contains(
        "<c r=\"Q5\" s=\"4\" t=\"inlineStr\"><is><t xml:space=\"preserve\">MyBrand</t></is></c>"
    ));
    assert!(xml.contains("<c r=\"A5\" s=\"4\"><v>1</v></c>"), "№ 行号");
    assert!(xml.contains(
        "<c r=\"B6\" s=\"4\" t=\"inlineStr\"><is><t xml:space=\"preserve\">OF002</t></is></c>"
    ));
    assert!(xml.contains("<c r=\"A6\" s=\"4\"><v>2</v></c>"));
    assert!(
        xml.contains("<c r=\"D6\" s=\"5\"></c>"),
        "缺价格时留空但保留模板样式"
    );
    assert!(
        xml.contains("<c r=\"F5\" s=\"4\"></c>"),
        "付费的加速评价收集保持留空"
    );
    assert!(
        xml.contains("2000000000032"),
        "缺条码的第二条按主键补 EAN-13"
    );
}

#[tokio::test]
async fn real_draft_export_writes_all_red_box_columns() {
    let _guard = CONFIG_DB_LOCK.lock().unwrap();
    setup_test_db();
    let headers = ozon_template_xlsx::parse_sheet1_headers(TEMPLATE).expect("解析模板表头应成功");
    let _column_map = build_column_map(&headers);
    let bytes = build_xlsx_bytes(
        &[real_shape_draft(), old_shape_draft()],
        0.08,
        Some("碗碟架"),
        TEMPLATE,
    )
    .await
    .expect("生成 xlsx 应成功");
    let xml = sheet_xml(&bytes);
    // 新草稿：J/K/L/M 数值、Q/R/T 文本、SKU(G)、原产国(AE)。
    assert!(xml.contains("<c r=\"J5\" s=\"4\"><v>6220</v></c>"));
    assert!(xml.contains("<c r=\"K5\" s=\"4\"><v>300</v></c>"));
    assert!(xml.contains("<c r=\"L5\" s=\"4\"><v>350</v></c>"));
    assert!(xml.contains("<c r=\"M5\" s=\"4\"><v>390</v></c>"));
    assert!(xml.contains(
        "<c r=\"Q5\" s=\"4\" t=\"inlineStr\"><is><t xml:space=\"preserve\">无品牌</t></is></c>"
    ));
    assert!(xml.contains(
        "<c r=\"R5\" s=\"4\" t=\"inlineStr\"><is><t xml:space=\"preserve\">4834340420</t></is></c>"
    ));
    assert!(xml.contains(
        "<c r=\"T5\" s=\"4\" t=\"inlineStr\"><is><t xml:space=\"preserve\">碗碟架</t></is></c>"
    ));
    assert!(!xml.contains(">94972</t>"), "类型列不得出现 type_id 数字");
    assert!(xml.contains(
        "<c r=\"G5\" s=\"7\" t=\"inlineStr\"><is><t xml:space=\"preserve\">4834340420</t></is></c>"
    ));
    // 老草稿：货号规范化 + 补条码 + 净重回退。
    assert!(xml.contains(
        "<c r=\"B6\" s=\"4\" t=\"inlineStr\"><is><t xml:space=\"preserve\">OFFER3761</t></is></c>"
    ));
    assert!(xml.contains("2000000000014"));
    assert!(xml.contains("<c r=\"U6\" s=\"4\"><v>242</v></c>"));
}

#[test]
fn sku_field_overrides_applies_variant_fields() {
    let sku = json!({
        "offer_id": "VAR-SKU-001",
        "barcode": "4609876543210",
        "price": 2500.0,
        "color_name": "红色",
        "color": "红",
        "size": "M",
        "weight_g": 300.0,
        "width_mm": 80.0,
        "height_mm": 120.0,
        "length_mm": 200.0,
        "image": "https://ir-20.ozonstatic.cn/s3/variant-a.jpg",
        "images": [
            "https://ir-20.ozonstatic.cn/s3/variant-a.jpg",
            "https://ir-20.ozonstatic.cn/s3/variant-b.jpg",
        ],
    });
    let overrides = sku_field_overrides(0.08, &sku);
    assert_eq!(overrides.get(&FieldKey::Sku).unwrap(), "VAR-SKU-001");
    assert_eq!(overrides.get(&FieldKey::Barcode).unwrap(), "4609876543210");
    assert_eq!(overrides.get(&FieldKey::Price).unwrap(), "200");
    assert_eq!(overrides.get(&FieldKey::ColorName).unwrap(), "红色");
    assert_eq!(overrides.get(&FieldKey::Color).unwrap(), "红");
    assert_eq!(overrides.get(&FieldKey::ModelName).unwrap(), "M");
    assert_eq!(overrides.get(&FieldKey::Weight).unwrap(), "300");
    assert_eq!(overrides.get(&FieldKey::Width).unwrap(), "80");
    assert_eq!(overrides.get(&FieldKey::Height).unwrap(), "120");
    assert_eq!(overrides.get(&FieldKey::Length).unwrap(), "200");
    assert_eq!(
        overrides.get(&FieldKey::PrimaryImage).unwrap(),
        "https://ir-20.ozonstatic.cn/s3/variant-a.jpg"
    );
    assert_eq!(
        overrides.get(&FieldKey::ExtraImages).unwrap(),
        "https://ir-20.ozonstatic.cn/s3/variant-b.jpg"
    );
}

#[test]
fn sku_field_overrides_skips_empty_variant_fields() {
    let sku = json!({});
    let overrides = sku_field_overrides(0.08, &sku);
    assert!(
        overrides.is_empty(),
        "空变体不应产生任何覆盖字段，实际：{:?}",
        overrides
    );
}

#[test]
fn fields_to_cells_fills_by_column_map() {
    let headers = ozon_template_xlsx::parse_sheet1_headers(TEMPLATE).expect("解析模板表头应成功");
    let column_map = build_column_map(&headers);
    let max_col = headers.len() as u32;

    let mut fields = HashMap::new();
    fields.insert(FieldKey::OfferId, "OF-999".to_string());
    fields.insert(FieldKey::Price, "123.50".to_string());
    fields.insert(FieldKey::Name, "测试商品".to_string());

    let cells = fields_to_cells(&fields, &column_map, max_col);
    assert_eq!(cells.len(), max_col as usize);
    // 第 0 列（行号）留空
    assert!(matches!(cells[0], CellValue::Empty));
    // OfferId 列（列 2，索引 1）
    assert!(matches!(&cells[1], CellValue::Text(s) if s == "OF-999"));
    // Price 列（列 4，索引 3）为数值
    assert!(matches!(&cells[3], CellValue::Number(s) if s == "123.50"));
    // 未映射的列保持 Empty
    let unmapped: Vec<_> = (0..max_col as usize)
        .filter(|i| !column_map.values().any(|&c| (c as usize) - 1 == *i))
        .collect();
    for &i in &unmapped {
        assert!(matches!(cells[i], CellValue::Empty), "列 {} 应为空", i + 1);
    }
}

/// 单个草稿多 SKU 变体，变体未提供各自货号 → 基于基础货号生成唯一值（BASE-SKU-1 / -2 / -3）。
#[tokio::test]
async fn multi_variant_skus_are_unique_when_variants_lack_own_sku() {
    let _guard = CONFIG_DB_LOCK.lock().unwrap();
    setup_test_db();

    // 先插入草稿记录（满足外键约束）
    crate::db::execute_vals_result(
        "INSERT INTO listing_drafts (id, offer_id, name, price, currency_code, status, extra_data, created_at, updated_at) VALUES (?,?,?,?,?,?,?,?,?)",
        vec![
            json!(100i64),
            json!("BASE-SKU"),
            json!("多变体商品"),
            json!(1000.0),
            json!("RUB"),
            json!("pending"),
            json!("{}"),
            json!("2026-01-01T00:00:00"),
            json!("2026-01-01T00:00:00"),
        ],
    )
    .expect("插入草稿应成功");

    // 插入 3 条 SKU 变体，均不提供 offer_id/sku
    for i in 1..=3i64 {
        crate::db::execute_vals_result(
            "INSERT INTO listing_draft_skus (draft_id, sku_name, offer_id, barcode, image, images, purchase_price, price, old_price, color_name, color, size, weight_g, length_mm, width_mm, height_mm, attributes, sort_order, created_at, updated_at) VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)",
            vec![
                json!(100i64),
                json!(format!("变体{}", i)),
                json!(""),
                json!(""),
                json!(""),
                json!("[]"),
                json!(0.0),
                json!(0.0),
                json!(0.0),
                json!(""),
                json!(""),
                json!(""),
                json!(0.0),
                json!(0.0),
                json!(0.0),
                json!(0.0),
                json!("[]"),
                json!(i),
                json!("2026-01-01T00:00:00"),
                json!("2026-01-01T00:00:00"),
            ],
        )
        .expect("插入 SKU 变体应成功");
    }

    let draft = json!({
        "id": 100,
        "offer_id": "BASE-SKU",
        "name": "多变体商品",
        "price": 1000.0,
        "currency_code": "RUB",
    });

    let bytes = build_xlsx_bytes(&[draft], 0.08, None, TEMPLATE)
        .await
        .expect("生成 xlsx 应成功");
    let xml = sheet_xml(&bytes);

    assert!(
        xml.contains("<c r=\"G5\" s=\"7\" t=\"inlineStr\"><is><t xml:space=\"preserve\">BASE-SKU-1</t></is></c>"),
        "第1行货号应为 BASE-SKU-1"
    );
    assert!(
        xml.contains("<c r=\"G6\" s=\"7\" t=\"inlineStr\"><is><t xml:space=\"preserve\">BASE-SKU-2</t></is></c>"),
        "第2行货号应为 BASE-SKU-2"
    );
    assert!(
        xml.contains("<c r=\"G7\" s=\"7\" t=\"inlineStr\"><is><t xml:space=\"preserve\">BASE-SKU-3</t></is></c>"),
        "第3行货号应为 BASE-SKU-3"
    );
}

#[tokio::test]
async fn multi_variant_skus_use_variant_own_sku_when_provided() {
    let _guard = CONFIG_DB_LOCK.lock().unwrap();
    setup_test_db();

    // 先插入草稿记录（满足外键约束）
    crate::db::execute_vals_result(
        "INSERT INTO listing_drafts (id, offer_id, name, price, currency_code, status, extra_data, created_at, updated_at) VALUES (?,?,?,?,?,?,?,?,?)",
        vec![
            json!(101i64),
            json!("BASE-SKU"),
            json!("多变体商品"),
            json!(1000.0),
            json!("RUB"),
            json!("pending"),
            json!("{}"),
            json!("2026-01-01T00:00:00"),
            json!("2026-01-01T00:00:00"),
        ],
    )
    .expect("插入草稿应成功");

    // 插入 2 条 SKU 变体，各自提供不同的 offer_id
    crate::db::execute_vals_result(
        "INSERT INTO listing_draft_skus (draft_id, sku_name, offer_id, barcode, image, images, purchase_price, price, old_price, color_name, color, size, weight_g, length_mm, width_mm, height_mm, attributes, sort_order, created_at, updated_at) VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)",
        vec![
            json!(101i64),
            json!("变体红色"),
            json!("VAR-RED"),
            json!(""),
            json!(""),
            json!("[]"),
            json!(0.0),
            json!(0.0),
            json!(0.0),
            json!("红色"),
            json!(""),
            json!(""),
            json!(0.0),
            json!(0.0),
            json!(0.0),
            json!(0.0),
            json!("[]"),
            json!(1),
            json!("2026-01-01T00:00:00"),
            json!("2026-01-01T00:00:00"),
        ],
    )
    .expect("插入 SKU 变体应成功");

    crate::db::execute_vals_result(
        "INSERT INTO listing_draft_skus (draft_id, sku_name, offer_id, barcode, image, images, purchase_price, price, old_price, color_name, color, size, weight_g, length_mm, width_mm, height_mm, attributes, sort_order, created_at, updated_at) VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)",
        vec![
            json!(101i64),
            json!("变体蓝色"),
            json!("VAR-BLUE"),
            json!(""),
            json!(""),
            json!("[]"),
            json!(0.0),
            json!(0.0),
            json!(0.0),
            json!("蓝色"),
            json!(""),
            json!(""),
            json!(0.0),
            json!(0.0),
            json!(0.0),
            json!(0.0),
            json!("[]"),
            json!(2),
            json!("2026-01-01T00:00:00"),
            json!("2026-01-01T00:00:00"),
        ],
    )
    .expect("插入 SKU 变体应成功");

    let draft = json!({
        "id": 101,
        "offer_id": "BASE-SKU",
        "name": "多变体商品",
        "price": 1000.0,
        "currency_code": "RUB",
    });

    let bytes = build_xlsx_bytes(&[draft], 0.08, None, TEMPLATE)
        .await
        .expect("生成 xlsx 应成功");
    let xml = sheet_xml(&bytes);

    assert!(
        xml.contains("<c r=\"G5\" s=\"7\" t=\"inlineStr\"><is><t xml:space=\"preserve\">VAR-RED</t></is></c>"),
        "第1行应使用变体各自的货号 VAR-RED"
    );
    assert!(
        xml.contains("<c r=\"G6\" s=\"7\" t=\"inlineStr\"><is><t xml:space=\"preserve\">VAR-BLUE</t></is></c>"),
        "第2行应使用变体各自的货号 VAR-BLUE"
    );
}
