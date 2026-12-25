//! PDP 结构化补全的解析与合并单测。
//!
//! 守的是三条容易回归的语义：
//! 1. 探针字段路径（品牌/图集/规格）不能漂；
//! 2. 空值不落库（`is_empty` 决定是否发 UPDATE）；
//! 3. 合并优先级：图集 PDP 优先、描述 DOM 优先、特性 PDP 补缺。

use serde_json::json;

use super::parse::JobDetail;
use super::pdp_struct::{merge_images, parse_pdp_struct};

/// 模拟探针真实返回（字段名与 `ozon_pdp_struct.js` 契约一致）。
fn probe_sample() -> serde_json::Value {
    json!({
        "ok": true,
        "source": "fetch:composer-api.bx",
        "sku": "2454320458",
        "article": "2454320458",
        "brand": { "name": "MICHELIN", "link": "/brand/michelin-30315461/", "id": 30315461 },
        "barcode": "4601234567890",
        "images": ["https://cdn/a.jpg", "https://cdn/b.jpg"],
        "coverImage": "https://cdn/a.jpg",
        "description": "Проектор для дома",
        "richJson": "{\"content\":[]}",
        "characteristics": [
            { "name": "Бренд", "value": "MICHELIN" },
            { "name": "Вес товара, г", "value": "120" }
        ],
        "specs": { "weightG": 120, "lengthMm": 120, "widthMm": 150, "heightMm": 110 },
        "hashtags": ["мото", "шины"],
        "variants": [{ "sku": "2454320459", "name": "R17", "image": "" }],
        "category": { "id": 0, "typeId": 0, "crumbs": [] }
    })
}

#[test]
fn parse_maps_every_structural_field() {
    let p = parse_pdp_struct(&probe_sample());
    assert_eq!(p.brand_name, "MICHELIN");
    assert_eq!(p.brand_id, 30315461);
    assert_eq!(p.barcode, "4601234567890");
    assert_eq!(p.article, "2454320458");
    assert_eq!(p.images.len(), 2);
    assert_eq!(p.characteristics.len(), 2);
    assert_eq!(p.weight_g, Some(120.0));
    assert_eq!(p.length_mm, Some(120.0));
    assert_eq!(p.width_mm, Some(150.0));
    assert_eq!(p.height_mm, Some(110.0));
    assert_eq!(p.hashtags, vec!["мото".to_string(), "шины".to_string()]);
    assert_eq!(p.variants.len(), 1);
    assert_eq!(p.source, "fetch:composer-api.bx");
    assert!(!p.is_empty());
}

#[test]
fn characteristics_map_drops_empty_pairs() {
    let mut p = parse_pdp_struct(&probe_sample());
    p.characteristics
        .push(json!({ "name": "Пустой", "value": "" }));
    let map = p.characteristics_map();
    let obj = map.as_object().expect("应为对象");
    assert_eq!(obj.len(), 2, "空值不得进入特性映射");
    assert_eq!(obj.get("Бренд").and_then(|v| v.as_str()), Some("MICHELIN"));
}

#[test]
fn empty_probe_is_empty_so_no_write() {
    let p = parse_pdp_struct(&json!({ "ok": true }));
    assert!(p.is_empty(), "全空探针必须判空，避免发一条空 UPDATE");
}

#[test]
fn merge_pdp_prefers_pdp_gallery_and_dom_description() {
    let mut d = JobDetail::new();
    d.images = vec!["https://cdn/dom1.jpg".into(), "https://cdn/a.jpg".into()];
    d.description = "DOM 正文".into();
    d.characteristics = json!({ "Материал": "пластик" });

    d.merge_pdp(parse_pdp_struct(&probe_sample()));

    assert_eq!(
        d.images,
        vec![
            "https://cdn/a.jpg".to_string(),
            "https://cdn/b.jpg".to_string(),
            "https://cdn/dom1.jpg".to_string()
        ],
        "PDP 图集在前且与 DOM 去重"
    );
    assert_eq!(
        d.description, "DOM 正文",
        "DOM 描述更贴近正文，不被 PDP 覆盖"
    );
    // PDP 有完整特性表时整表覆盖：DOM 扫描混入的页脚噪音（如 "Ozon fresh"）必须被清掉。
    let chars = d.characteristics.as_object().expect("应为对象");
    assert_eq!(
        chars.get("Материал"),
        None,
        "PDP 有特性表时，DOM 独有键（多为噪音）不应保留"
    );
    assert_eq!(
        chars.get("Вес товара, г").and_then(|v| v.as_str()),
        Some("120")
    );
}

#[test]
fn merge_pdp_fills_blank_description() {
    let mut d = JobDetail::new();
    d.merge_pdp(parse_pdp_struct(&probe_sample()));
    assert_eq!(d.description, "Проектор для дома");
}

#[test]
fn merge_images_keeps_order_and_dedups() {
    let merged = merge_images(
        &["a".to_string(), "b".to_string()],
        &["b".to_string(), "c".to_string(), "".to_string()],
    );
    assert_eq!(
        merged,
        vec!["a".to_string(), "b".to_string(), "c".to_string()]
    );
}

/// 类目字段：站点类目（面包屑最深一级）要落到 category_name / site_id / path，
/// 且 crumbs 转成 breadcrumbs 列时用 `title` 键（category_resolver 只读 title）。
#[test]
fn parse_keeps_site_category_and_crumbs() {
    let mut v = probe_sample();
    v["category"] = json!({
        "id": 0,
        "typeId": 0,
        "name": "家具垫",
        "siteCategoryId": 31903,
        "pathNames": ["住宅和花园", "纺织", "枕头", "家具垫"],
        "crumbs": [
            { "name": "住宅和花园", "categoryId": 14500, "refine": false },
            { "name": "家具垫", "categoryId": 31903, "refine": false },
            { "name": "molti", "categoryId": 31903, "refine": true }
        ]
    });
    let p = parse_pdp_struct(&v);
    assert_eq!(p.category_name, "家具垫");
    assert_eq!(p.category_site_id, 31903);
    assert_eq!(p.category_path.len(), 4);
    assert_eq!(p.category_crumbs.len(), 3);
    assert_eq!(
        p.category_crumbs[2].get("refine").and_then(|x| x.as_bool()),
        Some(true),
        "品牌筛选段应保留 refine 标记"
    );
    assert!(!p.is_empty());
}

/// 只有标签的探针也要被判为「有料」，否则纯标签页会被当成空探针跳过。
#[test]
fn hashtags_alone_are_not_empty() {
    let p = parse_pdp_struct(&json!({ "ok": true, "hashtags": ["новогоднийчехол"] }));
    assert!(!p.is_empty(), "有标签就不算空探针");
}

/// 纯图型描述（Apple Watch）：文字为空、图片非空时也算有料，
/// 否则整条探针会被判定为空、图片型描述永远进不了库。
#[test]
fn image_only_description_is_not_empty() {
    let p = parse_pdp_struct(&json!({
        "ok": true,
        "description": "",
        "descriptionImages": ["https://cdn/d1.jpg", "https://cdn/d2.jpg"],
        "descriptionHtml": "<img src=\"https://cdn/d1.jpg\" />"
    }));
    assert_eq!(p.description_images.len(), 2);
    assert!(!p.is_empty(), "纯图型描述不能被判空");
}

/// 富内容落库优先级：原生富块必须压过纯图兜底。
///
/// 真实事故（sku 4176908568）：探针拿到 3726 字节 `richJson`
/// （`raShowcase/chess` 图文混排 ×2 + `raShowcase/roll` 图片轮播 ×6），
/// 但落库只写 `{kind:"images"}`，15 条正文段落全丢 —— 描述越丰富、库里越空。
#[test]
fn rich_payload_prefers_native_blocks_over_images_fallback() {
    let p = parse_pdp_struct(&json!({
        "ok": true,
        "descriptionImages": ["https://cdn/d1.jpg"],
        "descriptionHtml": "<img src=\"https://cdn/d1.jpg\" />",
        "richJson": "{\"content\":[{\"widgetName\":\"raShowcase\",\"type\":\"chess\",\"blocks\":[{\"img\":{\"src\":\"https://cdn/d1.jpg\"},\"text\":{\"items\":[{\"type\":\"text\",\"content\":\"1. Умелое производство\"}]}}]}],\"version\":0.3}"
    }));

    let payload = super::pdp_struct::build_rich_payload(&p).expect("应产出富内容");
    let v: serde_json::Value = serde_json::from_str(&payload).expect("必须是合法 JSON");
    assert!(
        v.get("content").is_some(),
        "原生富块必须原样落库，不能被纯图兜底替换"
    );
    assert!(
        payload.contains("Умелое производство"),
        "块级正文是最关键的内容，绝不能丢"
    );
    assert!(
        !payload.contains("\"kind\":\"images\""),
        "有原生富块时不得退化成纯图形态"
    );
}

/// 没有原生富块时才用纯图兜底；两者都空则不写（不臆造空壳）。
#[test]
fn rich_payload_falls_back_to_images_then_none() {
    let p = parse_pdp_struct(&json!({
        "ok": true,
        "descriptionImages": ["https://cdn/d1.jpg"],
        "descriptionHtml": "<img src=\"https://cdn/d1.jpg\" />"
    }));
    let payload = super::pdp_struct::build_rich_payload(&p).expect("纯图兜底应产出");
    assert!(payload.contains("\"kind\":\"images\""));

    let empty = parse_pdp_struct(&json!({ "ok": true, "description": "纯文字描述" }));
    assert!(
        super::pdp_struct::build_rich_payload(&empty).is_none(),
        "既无富块也无描述图时不得写富内容"
    );
}

/// 守卫：`rich_description` 的升级判据不能用前缀 LIKE。
///
/// `serde_json::json!` 按 key 排序序列化，纯图兜底实际落库形态是
/// `{"html":…,"images":…,"kind":"images"}`，`LIKE '{"kind":"images"%'` 永远不匹配，
/// 原生富块就无法升级纯图形态（真实事故：sku 4176908568 富内容一直停在纯图）。
#[test]
fn rich_description_set_allows_upgrade_from_images_fallback() {
    let sql = super::pdp_struct::RICH_DESCRIPTION_SET;
    assert!(
        sql.contains("instr(rich_description"),
        "必须用 instr 判断「纯图兜底」标记，不能用前缀 LIKE"
    );
    assert!(
        sql.contains("\"kind\":\"images\""),
        "判据必须锁定纯图兜底的 kind 标记"
    );
    assert!(
        !sql.contains("LIKE '{\"kind\""),
        "前缀 LIKE 对排序后的 JSON key 无效，禁止回归到这种写法"
    );
    assert!(sql.contains("rich_description IS NULL"), "空值必须可写");
}
