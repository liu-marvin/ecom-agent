//! `mod.rs` 中 `mod tests` 的测试代码。
//!
//! 从生产文件抽出，避免实现与测试混排；模块内 `use super::*;` 指向原生产模块，
//! 语义与抽出前一致。

use super::*;
use serde_json::json;

/// 前端以数组形式提交 target_urls 时应正确写入 JSON 字符串。
#[test]
fn test_normalize_target_urls_from_array() {
    let v = json!([
        "https://ozon.ru/product/1",
        "  https://ozon.ru/product/2  ",
        ""
    ]);
    let res = normalize_target_urls(&v);
    assert_eq!(
        res,
        "[\"https://ozon.ru/product/1\",\"https://ozon.ru/product/2\"]"
    );
}

/// 前端以 JSON 字符串形式提交时应解析为数组。
#[test]
fn test_normalize_target_urls_from_json_string() {
    let v = json!("[\"https://a.com\",\"https://b.com\"]");
    let res = normalize_target_urls(&v);
    assert_eq!(res, "[\"https://a.com\",\"https://b.com\"]");
}

/// 前端以换行/逗号分隔的纯文本提交时应拆分为数组。
#[test]
fn test_normalize_target_urls_from_plain_text() {
    let v = json!("https://a.com\nhttps://b.com, https://c.com  \n");
    let res = normalize_target_urls(&v);
    assert_eq!(
        res,
        "[\"https://a.com\",\"https://b.com\",\"https://c.com\"]"
    );
}

/// 空值或空字符串应返回空数组 JSON。
#[test]
fn test_normalize_target_urls_empty() {
    assert_eq!(normalize_target_urls(&Value::Null), "[]");
    assert_eq!(normalize_target_urls(&json!("")), "[]");
    assert_eq!(normalize_target_urls(&json!([])), "[]");
}

// ==================== 描述噪音过滤（真实事故样例） ====================
//
// 三个商品的 Ozon 描述区都只有图片、没有正文，探针于是抓到了三类垃圾并写进
// `collected_products.description`。下列用例直接固化这些真实字符串。

/// 分享按钮的 `text` 就是商品自身的绝对 URL（sku 5792081929，181 字符）。
#[test]
fn test_is_url_like_ozon_product_url() {
    let url = "https://www.ozon.ru/product/sbornaya-model-tanka-korolevskiy-tigr-porshe-rye-field-model-rm-5165-1-35-polnyy-interer-s-5792081929/?_bctx=CAYQ3Yk5&at=1m6q1-4ZKps0lPk5rTn3-7ndlDUOT7hI";
    assert!(is_url_like(url));
    assert!(is_noise_description(url, ""));
}

/// 站内相对路径与裸域名也算链接。
#[test]
fn test_is_url_like_relative_and_bare_domain() {
    assert!(is_url_like("/product/foo-123/"));
    assert!(is_url_like("ozon.ru/product/foo-123"));
    assert!(is_url_like("www.ozon.ru"));
    assert!(is_url_like(""));
}

/// widget 配置对象被当成描述（sku 3108687901，145 字符）。
#[test]
fn test_is_noise_description_widget_config_json() {
    let cfg = r#"{"name":"cms.header", "vertical":"cms", "component":"header", "version":2, "id":7278143, "revisionId":7865751, "index":1, "provider":"shell-api"}"#;
    assert!(is_noise_description(cfg, ""));
}

/// JSON-LD 整块也常被探针当描述（`@context`/`@type` 产品节点）。
#[test]
fn test_is_noise_description_jsonld_product() {
    let ld = r#"{"@context":"http://schema.org","@type":"Product","aggregateRating":{"ratingValue":4.8,"reviewCount":2}}"#;
    assert!(is_noise_description(ld, ""));
}

/// Ozon 自己的 SEO 购买文案（sku 2109087348，168 字符）。
#[test]
fn test_is_noise_description_ozon_seo_suffix() {
    let seo = "Tamiya 78025 1/350 Японский линкор Yamato (новый инструмент) Премиум-класса от компании Ed. inc. Детали с гравировкой на фото купить на OZON по низкой цене (2109087348)";
    let title = "Tamiya 78025 1/350 Японский линкор Yamato (новый инструмент)";
    assert!(is_noise_description(seo, title));
    assert!(is_noise_description(seo, ""));
}

/// 商品标题（或其前缀截断）不能当描述（sku 2109087348，168 字符）。
#[test]
fn test_is_noise_description_title_prefix() {
    let title = "Tamiya 78025 1/350 Японский линкор Yamato (новый инструмент) Премиум-класса от компании Ed. inc. Детали с гравировкой на корпусе";
    let desc = "Tamiya 78025 1/350 Японский линкор Yamato (новый инструмент) Премиум-класса от компании Ed. inc. Детали с гравировкой на";
    assert!(is_noise_description(desc, title));
    assert!(is_noise_description(title, title));
}

/// 真正的俄文描述必须原样保留。
#[test]
fn test_is_noise_description_keeps_real_text() {
    let real = "Сборная модель танка Королевский Тигр с башней Porsche. В комплекте рабочие гусеницы, двухтонный полевой кран и полный интерьер. Масштаб 1/35, 1500 деталей.";
    assert!(!is_noise_description(
        real,
        "Сборная модель танка Королевский Тигр"
    ));
    assert!(!is_url_like(real));
}

/// 标题为空时只做 URL / JSON 判定，不误杀正常描述。
#[test]
fn test_is_noise_description_without_title_hint() {
    assert!(!is_noise_description(
        "Простая описательная строка текста",
        ""
    ));
    assert!(is_noise_description("[1,2,3]", ""));
}

/// 「扫码下载 App」横幅文案不是描述（sku 4176908568，53 字符）。
///
/// 该商品描述区是图文混排富块，DOM 里第一个带文字的元素是 App 引导横幅，
/// 探针把它当成了正文写进 `collected_products.description`。
#[test]
fn test_is_noise_description_app_banner() {
    let banner = "Наведите камеру и скачайте бесплатное приложение Ozon";
    assert!(is_noise_description(banner, ""));
    // 同一商品的真实正文（富块里的段落）不能被误杀。
    let real = "1. Умелое производство и высокоточный процесс.\n2. Стоматологическое оборудование intermational высочайшего уровня.";
    assert!(!is_noise_description(
        real,
        "высокоскоростной наконечник турбинный"
    ));
}

/// Ozon 类目 SEO 横幅不是描述（sku 4314568789，129 字符）。
///
/// 形态：`Товары для <类目> из Китая/<面包屑路径>/<叶子类目>`，是类目导航文案。
#[test]
fn test_is_noise_description_category_banner() {
    let banner = "Товары для строительства и ремонта из Китая/Строительство и ремонт/Инструменты/Монтажные и крепежные инструменты/Клещи и бокорезы";
    assert!(is_noise_description(banner, ""));
    // 正常描述里出现「类目/路径」字样不能被误杀（不以 Товары для 开头）。
    let real = "Многофункциональный стриппер 2 в 1 для снятия изоляции с проводов. Инструменты/оснастка в комплекте.";
    assert!(!is_noise_description(real, "Многофункциональный стриппер"));
}

// ==================== 富描述 → rich_content 注入（sku 5668052528） ====================
//
// 事故：Ozon 原生富块已完整落进 collected_products.rich_description，但该表没有
// rich_content 列，编辑器「JSON 富内容」/ AI / 导出读 product.rich_content 恒为空，
// 被误判为「富文本没采集到」。下列用例固化读取口径的注入行为。

/// 原生富块原样直传，且不带内部字段进上架载荷。
#[test]
fn test_inject_rich_content_native_blocks() {
    let native = json!({
        "content": [{
            "blocks": [{
                "img": {"src": "https://ir-20.ozonstatic.cn/s3/multimedia-1-7/7187748631.jpg"},
                "imgLink": ""
            }],
            "type": "roll",
            "widgetName": "raShowcase"
        }],
        "version": 0.3,
        "trackingInfo": {"internal": true}
    });
    let mut product = json!({ "id": 763, "rich_description": native.to_string() });
    super::pricing_service::inject_rich_content(&mut product);
    let rc = &product["rich_content"];
    assert_eq!(
        rc["content"][0]["blocks"][0]["img"]["src"],
        "https://ir-20.ozonstatic.cn/s3/multimedia-1-7/7187748631.jpg"
    );
    assert_eq!(rc["version"], json!(0.3));
    assert!(rc.get("trackingInfo").is_none(), "内部字段不应透传");
}

/// 纯图型描述汇总要拼成 raShowcase/roll 图片块。
#[test]
fn test_inject_rich_content_images_fallback() {
    let mut product = json!({
        "rich_description": {
            "kind": "images",
            "images": ["https://ir-20.ozonstatic.cn/s3/a.jpg", "https://ir-20.ozonstatic.cn/s3/a.jpg"],
            "html": "<img src=\"https://ir-20.ozonstatic.cn/s3/a.jpg\" />"
        }
    });
    super::pricing_service::inject_rich_content(&mut product);
    let blocks = product["rich_content"]["content"][0]["blocks"]
        .as_array()
        .unwrap();
    assert_eq!(blocks.len(), 1, "重复图应去重");
    assert_eq!(
        blocks[0]["img"]["src"],
        "https://ir-20.ozonstatic.cn/s3/a.jpg"
    );
    assert_eq!(
        product["rich_content"]["content"][0]["widgetName"],
        "raShowcase"
    );
}

/// 空值 / 非法 JSON 不注入，避免给接口塞空壳。
#[test]
fn test_inject_rich_content_skips_empty() {
    for raw in [
        json!(""),
        json!("not-json"),
        json!({"content": []}),
        json!({"images": []}),
    ] {
        let mut product = json!({ "rich_description": raw });
        super::pricing_service::inject_rich_content(&mut product);
        assert!(
            product.get("rich_content").is_none(),
            "无可用富内容不应注入"
        );
    }
}

/// 已有非空 rich_content（草稿回填 / 用户手填）不能被采集值覆盖。
#[test]
fn test_inject_rich_content_keeps_existing() {
    let mut product = json!({
        "rich_description": { "content": [{ "widgetName": "raShowcase" }] },
        "rich_content": { "content": [{ "widgetName": "userEdited" }] }
    });
    super::pricing_service::inject_rich_content(&mut product);
    assert_eq!(
        product["rich_content"]["content"][0]["widgetName"],
        "userEdited"
    );
}

/// ERP 面板注入的地址模板变量不得作为商品描述（实测 45 个商品 description 被污染）。
#[test]
fn test_is_noise_description_erp_template_variable() {
    let tpl = "{{{Россия, Ростовская Область, Зимовниковский Район, Савоськин, Центральная улица, 94|ls_dvs_team@delivery_variants@address}}}";
    assert!(super::is_noise_description(tpl, ""));
    // 普通 Mustache 变量也拦
    assert!(super::is_noise_description("{{product.name}}", ""));
    // 正常多行描述不被误杀
    assert!(!super::is_noise_description(
        "Секатор – 1 шт\nПила цепная – 1 шт",
        ""
    ));
}
