//! `collectors` 门面的集成级单元测试：单位解析、面板回写、列表页扫描。
//!
//! 从 `mod.rs` 抽出，避免生产代码被上千行 fixture 淹没。

use super::*;
use serde_json::{json, Value};

#[test]
fn test_parse_grams() {
    assert_eq!(parse_grams("0.5 кг"), None); // кг 不算克
    assert_eq!(parse_grams("500 г"), Some(500.0));
    assert_eq!(parse_grams("1.5 kg"), None); // kg 排除
    assert_eq!(parse_grams("12.5 g"), Some(12.5));
}

#[test]
fn test_parse_volume() {
    assert_eq!(parse_volume("20x15x10"), vec![20.0, 15.0, 10.0]);
    assert_eq!(parse_volume("100 × 70 × 70"), vec![100.0, 70.0, 70.0]);
}

#[test]
fn test_kg_capture() {
    assert_eq!(kg_capture("1.2 кг"), Some(1.2));
    assert_eq!(kg_capture("0.5 кг"), Some(0.5));
    assert_eq!(kg_capture("Вес: 2 кг"), Some(2.0));
    assert_eq!(kg_capture("no unit here"), None);
}

/// B-13：Ozon Cookie 失效返回的登录/验证码拦截页应被识别。
#[test]
fn test_is_ozon_intercept_page() {
    assert!(
        is_ozon_intercept_page("<html>войдите в аккаунт Ozon</html>"),
        "登录提示页应识别为拦截页"
    );
    assert!(
        is_ozon_intercept_page("Please enter captcha to verify you are a robot"),
        "验证码页应识别为拦截页"
    );
    assert!(
        is_ozon_intercept_page("https://login.ozon.ru/..."),
        "login.ozon 链接应识别为拦截页"
    );
    assert!(
        is_ozon_intercept_page("<html><body>Похоже, нет соединения<br>Включите VPN, перезагрузите роутер или подключитесь к другой сети<br>Инцидент: fab_xxx</body></html>"),
        "Ozon VPN/连接风控页应识别为拦截页"
    );
    assert!(
        !is_ozon_intercept_page("<html><body>товары для дома</body></html>"),
        "正常商品页不应误判为拦截页"
    );
}

// ===== 详情页属性抽取辅助函数（仅用于本模块测试） =====
// 这些函数原本在 CDP 采集时代用于运行时解析 Ozon 详情页 JSON；
// Electron 重构后运行时不再使用，但测试仍依赖它们验证重量/尺寸/类目解析逻辑，
// 因此移到 #[cfg(test)] 下保留。

/// 测试用递归扫描最大深度，防止异常深层 JSON 导致栈溢出。
const TEST_MAX_SCAN_DEPTH: usize = 8;

/// 判断字符串是否为有效的 Ozon 商品图片 URL（运行时版本在 Electron 重构后已移除，
/// 测试保留以锁定「过滤 chrome-extension 图标」的回归用例）。
fn is_valid_ozon_image_url(s: &str) -> bool {
    let lower = s.to_lowercase();
    // 仅允许 http/https 协议（排除 chrome-extension://、data:、blob: 等）
    if !(lower.starts_with("http://") || lower.starts_with("https://")) {
        return false;
    }
    // 必须命中 Ozon CDN 特征之一
    let has_cdn = lower.contains("ozonstatic")
        || lower.contains("ozon.ru")
        || lower.contains("ozonusercontent")
        || lower.contains("cdn");
    if !has_cdn {
        return false;
    }
    // 排除 .svg 与明显 UI 图标 / 占位图路径
    if lower.ends_with(".svg") {
        return false;
    }
    let bad_tokens = [
        "chrome-extension",
        "icon",
        "logo",
        "favicon",
        "sprite",
        "placeholder",
    ];
    if bad_tokens.iter().any(|t| lower.contains(t)) {
        return false;
    }
    true
}

fn blank() -> RawOzonItem {
    RawOzonItem::default()
}

fn scan(d: &Value) -> RawOzonItem {
    let mut it = blank();
    apply_detail_attributes(&mut it, d);
    it
}

/// 从商品详情页 entrypoint/composer JSON 递归提取 重量/尺寸/类目/图片。
fn apply_detail_attributes(item: &mut RawOzonItem, d: &Value) {
    let mut acc = DetailAcc::default();
    scan_detail(d, &mut acc, 0);
    if let Some(g) = acc.weight_g {
        item.weight_kg = g / 1000.0;
    }
    if acc.dims.len() >= 3 {
        item.length_cm = acc.dims[0];
        item.width_cm = acc.dims[1];
        item.height_cm = acc.dims[2];
    }
    if let Some(cat) = acc.category {
        let leaf = cat
            .split('/')
            .filter(|s| !s.trim().is_empty())
            .last()
            .unwrap_or(&cat)
            .to_string();
        item.category_name = clean_category(&leaf);
    }
    if item.images.is_empty() && !acc.images.is_empty() {
        item.image = acc.images[0].clone();
        item.images = acc.images.clone();
    }
}

#[derive(Default)]
struct DetailAcc {
    weight_g: Option<f64>,
    dims: Vec<f64>,
    category: Option<String>,
    images: Vec<String>,
}

/// 递归扫描详情页 JSON，抽取重量/尺寸/类目/图片。
///
/// 关键修正：Ozon 详情页（含 entrypoint/composer API 返回）把绝大部分结构化数据
/// 以「字符串化的 JSON」塞进 `widgetStates` 的值里（如
/// `webShortCharacteristics-*` = `{"characteristics":[{"title":{"textRs":[{"content":"Вес"}]}, "values":[{"text":"1.2 кг"}] }]}`）。
/// 因此字符串分支必须先尝试把值当 JSON 解析并继续递归，否则结构化字段（重量/尺寸/类目/图片）全部不可见。
fn scan_detail(v: &Value, acc: &mut DetailAcc, depth: usize) {
    if depth > TEST_MAX_SCAN_DEPTH {
        return;
    }
    match v {
        Value::String(s) => {
            // 1) 优先：值本身是字符串化 JSON（典型 Ozon widgetStates），解析后继续递归。
            let t = s.trim_start();
            if t.starts_with('{') || t.starts_with('[') {
                // 测试数据量小，直接解析即可（无需运行时的大栈线程保护）。
                if let Ok(j) = serde_json::from_str::<Value>(s) {
                    scan_detail(&j, acc, depth + 1);
                    return;
                }
            }
            // 2) 兜底：对「像人话」的文本做正则抽取（含空格或西里尔字母）。
            //    避免随机 widget token（如 `...V8S9kgEb6...`）被误判成重量。
            if s.contains(' ') || s.chars().any(|c| (0x0400..=0x04FF).contains(&(c as u32))) {
                scan_text_for_attrs(s, acc);
            }
        }
        Value::Array(a) => {
            for x in a {
                scan_detail(x, acc, depth + 1);
            }
        }
        Value::Object(m) => {
            // ---- Ozon 特性卡：{ title:{textRs:[{content:"Вес"}]}, values:[{text:"1.2 кг"}] } ----
            if let (Some(tv), Some(vv)) = (m.get("title"), m.get("values")) {
                let name = title_text(tv);
                if !name.is_empty() {
                    let nl = name.to_lowercase();
                    if let Value::Array(vals) = vv {
                        // 中英文类目特性标题都识别（俄文/英文/中文混用，取决于 UI 语言）。
                        let is_weight = nl.contains("вес")
                            || nl.contains("weight")
                            || nl.contains("重量")
                            || nl.contains("重");
                        // 包装尺寸/长宽高 优先级最高（物流计费用包裹尺寸）；其余尺寸词仅在尚未取得时填充。
                        let is_pkg_dims = nl.contains("包装")
                            || nl.contains("长")
                            || nl.contains("体积")
                            || nl.contains("габарит");
                        let is_dims = is_pkg_dims
                            || nl.contains("размер")
                            || nl.contains("dimension")
                            || nl.contains("尺寸")
                            || nl.contains("长宽高")
                            || nl.contains("规格");
                        for val in vals {
                            if let Some(txt) = val.get("text").and_then(|x| x.as_str()) {
                                if is_weight && acc.weight_g.is_none() {
                                    if let Some(g) = parse_grams(txt) {
                                        acc.weight_g = Some(g);
                                    } else if let Some(kg) = kg_capture(txt) {
                                        acc.weight_g = Some(kg * 1000.0);
                                    }
                                }
                                if is_dims && (acc.dims.len() < 3 || is_pkg_dims) {
                                    let d = parse_volume(txt);
                                    if d.len() >= 3 {
                                        acc.dims = d;
                                    }
                                }
                            }
                        }
                    }
                }
            }

            for (k, val) in m {
                let kl = k.to_lowercase();
                // 显式类目字段
                if acc.category.is_none() {
                    if kl == "category"
                        || kl == "categoryname"
                        || kl == "category_name"
                        || kl.ends_with("category")
                    {
                        if let Some(s) = val.as_str() {
                            if !s.is_empty() {
                                acc.category = Some(s.to_string());
                            }
                        } else if let Value::Array(arr) = val {
                            let titles: Vec<String> = arr
                                .iter()
                                .filter_map(|e| {
                                    e.get("title")
                                        .and_then(|t| t.as_str())
                                        .map(|s| s.to_string())
                                })
                                .collect();
                            if !titles.is_empty() {
                                acc.category = Some(titles.join("/"));
                            }
                        }
                    }
                    if kl == "breadcrumbs" {
                        if let Value::Array(arr) = val {
                            let titles: Vec<String> = arr
                                .iter()
                                .filter_map(|e| {
                                    e.get("title")
                                        .and_then(|t| t.as_str())
                                        .map(|s| s.to_string())
                                })
                                .collect();
                            if !titles.is_empty() && acc.category.is_none() {
                                acc.category = Some(titles.join("/"));
                            }
                        }
                    }
                }
                // 显式重量字段
                if acc.weight_g.is_none() && (kl.contains("weight") || kl == "custom_weight") {
                    if let Some(s) = val.as_str() {
                        if let Some(g) = parse_grams(s) {
                            acc.weight_g = Some(g);
                        } else if let Some(kg) = kg_capture(s) {
                            acc.weight_g = Some(kg * 1000.0);
                        }
                    } else if let Some(n) = val.as_f64() {
                        acc.weight_g = Some(if n > 1000.0 { n } else { n });
                    }
                }
                // 显式体积/尺寸字段
                if acc.dims.len() < 3
                    && (kl.contains("volume") || kl.contains("dimension") || kl == "custom_volume")
                {
                    if let Some(s) = val.as_str() {
                        let d = parse_volume(s);
                        if d.len() >= 3 {
                            acc.dims = d;
                        }
                    }
                }
                // 图片
                if acc.images.is_empty() && kl == "images" {
                    if let Value::Array(arr) = val {
                        for im in arr {
                            if let Some(s) = im.as_str() {
                                if is_ozon_img(s) {
                                    acc.images.push(s.to_string());
                                }
                            } else if let Some(obj) = im.as_object() {
                                for key in ["url", "src", "image", "fileUrl"] {
                                    if let Some(s) = obj.get(key).and_then(|x| x.as_str()) {
                                        if is_ozon_img(s) {
                                            acc.images.push(s.to_string());
                                            break;
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                scan_detail(val, acc, depth + 1);
            }
        }
        _ => {}
    }
}

/// 从特性卡 title 中抽取可读名称：支持字符串 或 {textRs:[{content}]} 结构。
fn title_text(v: &Value) -> String {
    if let Some(s) = v.as_str() {
        return s.to_string();
    }
    if let Some(arr) = v.get("textRs").and_then(|x| x.as_array()) {
        let mut out = String::new();
        for t in arr {
            if let Some(c) = t.get("content").and_then(|x| x.as_str()) {
                out.push_str(c);
            }
        }
        return out;
    }
    String::new()
}

/// 清理 Ozon 类目 token：{{{Перевязочные материалы|tree_navi...@categories}}} → Перевязочные материалы
fn clean_category(raw: &str) -> String {
    let s = raw.trim().trim_matches('{').trim_matches('}').trim();
    if let Some(idx) = s.find('|') {
        s[..idx].trim().to_string()
    } else {
        s.to_string()
    }
}

fn is_ozon_img(s: &str) -> bool {
    (s.contains("ozonstatic")
        || s.contains("ozon.ru")
        || s.contains("usercontent")
        || s.contains("img."))
        && (s.ends_with(".jpg")
            || s.ends_with(".jpeg")
            || s.ends_with(".png")
            || s.ends_with(".webp")
            || s.contains("/images/"))
}

/// 扫描自由文本字符串，抽取内嵌的重量/尺寸。
fn scan_text_for_attrs(s: &str, acc: &mut DetailAcc) {
    if s.is_empty() {
        return;
    }
    if acc.weight_g.is_none() {
        if let Some(g) = parse_grams(s) {
            acc.weight_g = Some(g);
        } else if let Some(kg) = kg_capture(s) {
            acc.weight_g = Some(kg * 1000.0);
        }
    }
    if acc.dims.len() < 3 {
        let d = parse_volume(s);
        if d.len() >= 3 {
            acc.dims = d;
        }
    }
}

/// 复刻真实 Ozon 特性卡：值以「字符串化 JSON」塞进 widgetStates，
/// 名称在 title.textRs[].content，数值在 values[].text。
#[test]
fn test_scan_detail_characteristics() {
    let widget = json!({
        "characteristics": [
            {"title":{"textRs":[{"type":"text","content":"Вес брутто"}]}, "values":[{"text":"1.2 кг"}]},
            {"title":{"textRs":[{"type":"text","content":"Габариты"}]}, "values":[{"text":"20 x 15 x 10 см"}]}
        ]
    });
    let outer = json!({ "widgetStates": { "webShortCharacteristics-x": widget.to_string() } });
    let it = scan(&outer);
    assert!(
        (it.weight_kg - 1.2).abs() < 1e-6,
        "weight should be 1.2kg, got {}",
        it.weight_kg
    );
    assert_eq!(it.length_cm, 20.0);
    assert_eq!(it.width_cm, 15.0);
    assert_eq!(it.height_cm, 10.0);
}

#[test]
fn test_resolve_source_status() {
    // 重量缺失 + 尺寸/类目也缺 → pending
    let it = blank();
    assert_eq!(it.resolve_source_status(), SourceStatus::Pending);

    // 重量缺失 但 尺寸+类目齐全 → 至少 partial（重量恒缺，Ozon 侧无法 complete）
    let mut it = blank();
    it.length_cm = 10.0;
    it.width_cm = 5.0;
    it.height_cm = 2.0;
    it.category_name = "测试类目".to_string();
    assert_eq!(it.resolve_source_status(), SourceStatus::Partial);

    // as_str / from_str 往返一致
    assert_eq!(SourceStatus::from_str("complete"), SourceStatus::Complete);
    assert_eq!(SourceStatus::from_str("partial"), SourceStatus::Partial);
    assert_eq!(SourceStatus::from_str("unknown"), SourceStatus::Pending);
    assert_eq!(SourceStatus::Complete.as_str(), "complete");
}

#[test]
fn test_resolve_source_status_weight_present() {
    // 重量已具备（通常来自货源补全）：至少 partial；
    // 注意 RawOzonItem 层面不会返回 Complete（Complete 由 run_source_collection 回写时按全字段判定）。
    let mut it = blank();
    it.weight_kg = 1.2; // 重量具备，但无尺寸/类目
    assert_eq!(it.resolve_source_status(), SourceStatus::Partial);

    let mut it = blank();
    it.weight_kg = 1.2;
    it.length_cm = 10.0;
    it.width_cm = 5.0;
    it.height_cm = 2.0;
    it.category_name = "测试类目".to_string();
    assert_eq!(it.resolve_source_status(), SourceStatus::Partial);
}

#[test]
fn test_scan_detail_breadcrumbs_category() {
    let d = json!({ "breadcrumbs": [
        {"title":"Электроника"}, {"title":"Телефоны"}, {"title":"Смартфоны"}
    ]});
    let it = scan(&d);
    // apply_detail_attributes 仅保留末级类目（文档口径 category_name=末级）
    assert_eq!(it.category_name, "Смартфоны");
}

/// 真实 zh-CN 列表下的特性卡：标题为中文、尺寸用 `*` 分隔、且同时出现「尺寸」(2 段，忽略)
/// 与「包装尺寸（长X宽x高）」(3 段，应优先采用)。复刻本次抓取的创可贴商品结构。
#[test]
fn test_scan_detail_chinese_characteristics() {
    let widget = json!({
        "characteristics": [
            {"title":{"textRs":[{"content":"类型"}]}, "values":[{"text":"创可贴"}]},
            {"title":{"textRs":[{"content":"尺寸，毫米"}]}, "values":[{"text":"72X19"}]},
            {"title":{"textRs":[{"content":"包装尺寸（长X宽x高），厘米"}]}, "values":[{"text":"15*13*0.3"}]}
        ]
    });
    let outer = json!({ "widgetStates": { "webShortCharacteristics-x": widget.to_string() } });
    let it = scan(&outer);
    // 包装尺寸（长X宽x高）= 15×13×0.3 cm，应覆盖无意义的「尺寸，毫米」(仅 2 段)
    assert_eq!(it.length_cm, 15.0);
    assert_eq!(it.width_cm, 13.0);
    assert_eq!(it.height_cm, 0.3);
}

#[test]
fn test_scan_detail_chinese_weight() {
    let widget = json!({
        "characteristics": [
            {"title":{"textRs":[{"content":"重量"}]}, "values":[{"text":"1.8 кг"}]}
        ]
    });
    let outer = json!({ "widgetStates": { "webShortCharacteristics-x": widget.to_string() } });
    let it = scan(&outer);
    assert!(
        (it.weight_kg - 1.8).abs() < 1e-6,
        "weight should be 1.8kg, got {}",
        it.weight_kg
    );
}

/// 形如 widget token 的随机串不能误判为重量（修复前会误把 `...9kg...` 当成 9kg）。
#[test]
fn test_scan_detail_avoids_token_false_positive() {
    let d = json!({ "widgetToken": "0z2g1PAUsTJufxm9h_V8S9kgEb6UD1tG" });
    let it = scan(&d);
    assert_eq!(it.weight_kg, 0.0, "token must not be parsed as weight");
}

/// 关键验证：把一条「真实结构」的特性卡（含重量）注入到「真实的 136KB 嵌套 widgetStates」中，
/// 确认递归能穿透深层内嵌 JSON 并抽出重量。尺寸不在本例断言：真实样例（轮胎）自带其它尺寸类
/// 字段会在非确定顺序下干扰，且尺寸以 sku3 权威来源为准；尺寸解析单测见 test_scan_detail_characteristics。
#[test]
fn test_scan_detail_real_sample_injected() {
    let path = format!(
        "{}/data/ozon_detail_sample.json",
        env!("CARGO_MANIFEST_DIR")
    );
    let txt = std::fs::read_to_string(&path).expect("read sample");
    let mut d: Value = serde_json::from_str(&txt).expect("parse sample");
    if let Some(ws) = d.get_mut("widgetStates").and_then(|x| x.as_object_mut()) {
        let w = json!({
            "characteristics": [
                {"title":{"textRs":[{"type":"text","content":"Вес брутто"}]}, "values":[{"text":"2.5 кг"}]}
            ]
        })
        .to_string();
        ws.insert("webShortCharacteristics-test".to_string(), Value::String(w));
    }
    let it = scan(&d);
    assert!(
        (it.weight_kg - 2.5).abs() < 1e-6,
        "weight should be 2.5kg extracted from injected widget inside real 136KB nested JSON, got {}",
        it.weight_kg
    );
}

/// 插件属性解析：锁定键映射 9456→长 / 9455→宽 / 9454→高 / 4497→重，
/// 单位 mm→cm（×MM_TO_CM）、g→kg（×G_TO_KG）。
/// 该映射来自毛子插件代码实际实现（设计文档 §8 待明确 1），与 PRD 文字「9454=长」矛盾，
/// 已按「代码实际」锁定；若联调实测不符，需用户确认真实映射并修正常量。
#[test]
fn test_parse_plugin_attributes() {
    // 插件返回结构：{ code:1, data: { data: { attributes: [{key,value}] } } }
    // 尺寸值单位为 mm（200/150/100），重量单位为 g（500）。
    let resp = json!({
        "code": 1,
        "data": {
            "data": {
                "attributes": [
                    {"key": "9456", "value": "200"},
                    {"key": "9455", "value": "150"},
                    {"key": "9454", "value": "100"},
                    {"key": "4497", "value": "500"}
                ]
            }
        }
    });
    let sw = parse_plugin_attributes(&resp);
    // 200mm -> 20cm, 150mm -> 15cm, 100mm -> 10cm
    assert!(
        (sw.length_cm - 20.0).abs() < 1e-9,
        "9456→长: 200mm -> 20cm, got {}",
        sw.length_cm
    );
    assert!(
        (sw.width_cm - 15.0).abs() < 1e-9,
        "9455→宽: 150mm -> 15cm, got {}",
        sw.width_cm
    );
    assert!(
        (sw.height_cm - 10.0).abs() < 1e-9,
        "9454→高: 100mm -> 10cm, got {}",
        sw.height_cm
    );
    // 500g -> 0.5kg
    assert!(
        (sw.weight_kg - 0.5).abs() < 1e-9,
        "4497→重: 500g -> 0.5kg, got {}",
        sw.weight_kg
    );

    // value 也可能为数值类型（非字符串）
    let resp_num = json!({
        "code": 1,
        "data": { "data": { "attributes": [
            {"key": "9456", "value": 300},
            {"key": "4497", "value": 800}
        ] } }
    });
    let sw2 = parse_plugin_attributes(&resp_num);
    assert!(
        (sw2.length_cm - 30.0).abs() < 1e-9,
        "数值型 300mm -> 30cm, got {}",
        sw2.length_cm
    );
    assert!(
        (sw2.weight_kg - 0.8).abs() < 1e-9,
        "数值型 800g -> 0.8kg, got {}",
        sw2.weight_kg
    );
}

/// 缺 attributes / code!=1 时返回全 0（调用方据此写入 NULL，不写 0 生效值）。
#[test]
fn test_parse_plugin_attributes_missing() {
    // code 缺失 attributes
    let no_attrs = json!({ "code": 1, "data": { "data": {} } });
    let sw = parse_plugin_attributes(&no_attrs);
    assert_eq!(sw.length_cm, 0.0);
    assert_eq!(sw.width_cm, 0.0);
    assert_eq!(sw.height_cm, 0.0);
    assert_eq!(sw.weight_kg, 0.0);

    // code != 1（未登录）
    let not_ok =
        json!({ "code": -1, "data": { "data": { "attributes": [{"key":"4497","value":"500"}] } } });
    let sw2 = parse_plugin_attributes(&not_ok);
    assert_eq!(sw2.weight_kg, 0.0, "code!=1 应返回全 0");

    // 完全空响应
    let empty = json!({});
    let sw3 = parse_plugin_attributes(&empty);
    assert_eq!(sw3.length_cm, 0.0);
    assert_eq!(sw3.weight_kg, 0.0);
}

/// 边界：单位换算精确值（mm=100→10cm、g=1000→1kg）+ key 映射 + 混合部分缺失。
/// 设计文档 §7.2：9456→长、9455→宽、9454→高、4497→重；mm→cm(×0.1)、g→kg(×0.001)。
#[test]
fn test_parse_plugin_attributes_boundaries() {
    // mm=100 -> 10cm，g=1000 -> 1kg 精确边界
    let resp = json!({
        "code": 1,
        "data": { "data": { "attributes": [
            {"key": "9456", "value": "100"},
            {"key": "9455", "value": "100"},
            {"key": "9454", "value": "100"},
            {"key": "4497", "value": "1000"}
        ] } }
    });
    let sw = parse_plugin_attributes(&resp);
    assert!(
        (sw.length_cm - 10.0).abs() < 1e-9,
        "100mm -> 10cm, got {}",
        sw.length_cm
    );
    assert!(
        (sw.width_cm - 10.0).abs() < 1e-9,
        "100mm -> 10cm, got {}",
        sw.width_cm
    );
    assert!(
        (sw.height_cm - 10.0).abs() < 1e-9,
        "100mm -> 10cm, got {}",
        sw.height_cm
    );
    assert!(
        (sw.weight_kg - 1.0).abs() < 1e-9,
        "1000g -> 1kg, got {}",
        sw.weight_kg
    );

    // 混合部分缺失：只给长(9456)与重(4497)，宽/高缺 → 仅长/重有值，宽/高保持 0
    let partial = json!({
        "code": 1,
        "data": { "data": { "attributes": [
            {"key": "9456", "value": "250"},
            {"key": "4497", "value": "750"}
        ] } }
    });
    let sw2 = parse_plugin_attributes(&partial);
    assert!(
        (sw2.length_cm - 25.0).abs() < 1e-9,
        "部分缺失：长应解析 250mm->25cm"
    );
    assert!(
        (sw2.weight_kg - 0.75).abs() < 1e-9,
        "部分缺失：重应解析 750g->0.75kg"
    );
    assert_eq!(sw2.width_cm, 0.0, "部分缺失：宽应保持 0");
    assert_eq!(sw2.height_cm, 0.0, "部分缺失：高应保持 0");
}

/// 复刻用户提供的毛子 ERP 插件面板 DOM 快照（沥水篮 SKU 1801426198）。
/// 输入为插件面板探针执行后会得到的 `{sku: {label:value}}` 结构，
/// 验证 `parse_maozi_panel_page` 能正确解析类目、佣金、销量、周转、广告占比等关键运营指标。
#[test]
fn test_parse_maozi_panel_real_snapshot() {
    let raw = json!({
        "1801426198": {
            "类目": "住宅和花园/沥水篮",
            "rFBS佣金": "12%14%20%",
            "FBP佣金": "11%13%19%",
            "SKU": "1801426198",
            "品牌": "无品牌",
            "月销量": "920",
            "月销售额": "₽9.01万 ≈ ¥7815.74",
            "月周转动态": "+157.2%",
            "日销量": "0.00",
            "日销售额": "0.00₽",
            "广告费占比": "25.69%",
            "参与促销天数": "0",
            "参与促销的折扣": "0.00%",
            "促销活动的转化率": "0.00%",
            "付费推广天数": "0",
            "商品卡浏览量": "13465",
            "搜索目录浏览量": "8921",
            "商品卡加购率": "3.21%",
            "搜索目录加购率": "2.15%",
            "展示转化率": "1.08%",
            "商品点击率": "4.56%",
            "发货模式": "rFBS",
            "退货取货费": "150₽",
            "长宽高": "300 x 250 x 120 mm",
            "重量": "380g",
            "上架时间": "2024-11",
            "跟卖数量": "7",
            "跟卖最低价": "₽850 ≈ ¥73.80"
        }
    });
    let map = parse_maozi_panel_page(&raw);
    let data = map
        .get(&1801426198)
        .expect("应解析到 SKU 1801426198 的面板数据");

    assert_eq!(data.category, "住宅和花园/沥水篮");
    assert_eq!(data.rfbs_commission_rates, vec![0.12, 0.14, 0.20]);
    assert_eq!(data.fbp_commission_rates, vec![0.11, 0.13, 0.19]);
    assert_eq!(data.brand, "无品牌");
    assert_eq!(data.monthly_sales, 920);
    // ₽9.01万 → 90100
    assert!(
        (data.monthly_sales_rub - 90100.0).abs() < 1e-6,
        "月销售额卢布应为 90100, got {}",
        data.monthly_sales_rub
    );
    assert!(
        (data.monthly_sales_rmb - 7815.74).abs() < 1e-6,
        "月销售额人民币应为 7815.74, got {}",
        data.monthly_sales_rmb
    );
    assert!(
        (data.monthly_turnover_pct - 1.572).abs() < 1e-6,
        "月周转动态应为 1.572, got {}",
        data.monthly_turnover_pct
    );
    assert!(
        (data.ad_spend_ratio - 0.2569).abs() < 1e-6,
        "广告费占比应为 0.2569, got {}",
        data.ad_spend_ratio
    );
    assert_eq!(data.card_views, 13465);
    assert_eq!(data.search_views, 8921);
    assert!((data.card_add_to_cart_rate - 0.0321).abs() < 1e-6);
    assert!((data.search_add_to_cart_rate - 0.0215).abs() < 1e-6);
    assert!((data.display_conversion_rate - 0.0108).abs() < 1e-6);
    assert!((data.product_click_rate - 0.0456).abs() < 1e-6);
    assert_eq!(data.shipping_mode, "rFBS");
    assert!((data.return_pickup_fee - 150.0).abs() < 1e-6);
    // 300mm x 250mm x 120mm
    assert!((data.length_mm - 300.0).abs() < 1e-6);
    assert!((data.width_mm - 250.0).abs() < 1e-6);
    assert!((data.height_mm - 120.0).abs() < 1e-6);
    assert!((data.weight_g - 380.0).abs() < 1e-6);
    assert_eq!(data.shelf_time, "2024-11");
    assert_eq!(data.seller_count, 7);
    assert!((data.follow_lowest_rub - 850.0).abs() < 1e-6);
    assert!((data.follow_lowest_rmb - 73.80).abs() < 1e-6);
}

/// 面板「跟卖最低价」只给人民币时，不能当卢布入库。
///
/// 真实样例（SKU 4985838107）：Ozon 页最低跟卖价 64 844 ₽，面板给 "¥5323.11"；
/// 旧实现把 5323.11 直接写进 `follow_lowest_rub`，导致跟卖价偏小约 12 倍。
/// 测试环境汇率缓存为 0，此时应判定为「未采到」（0），而不是写入人民币数值。
#[test]
fn test_follow_lowest_cny_only_is_not_stored_as_rub() {
    let raw = json!({
        "4985838107": {
            "类目": "电子产品/笔记本电脑",
            "SKU": "4985838107",
            "跟卖最低价": "¥5323.11",
            "跟卖最高价": "¥5323.11"
        }
    });
    let map = parse_maozi_panel_page(&raw);
    let data = map.get(&4985838107).expect("应解析到面板数据");
    assert_eq!(
        data.follow_lowest_rub, 0.0,
        "汇率未知时不得把人民币数值当卢布"
    );
    assert!(
        (data.follow_lowest_rmb - 5323.11).abs() < 1e-6,
        "人民币列应保留面板原值, got {}",
        data.follow_lowest_rmb
    );
}

/// 上架时间解析：年月格式 "2024-11" 应能计算出已上架天数。
#[test]
fn test_parse_shelf_days_year_month() {
    let days = parse_shelf_days("2024-11");
    assert!(days.is_some(), "2024-11 应能解析");
    assert!(days.unwrap() > 0, "已上架天数应为正数");
}

/// 上架时间解析：完整日期格式应能计算出已上架天数。
#[test]
fn test_parse_shelf_days_full_date() {
    assert!(parse_shelf_days("2024-11-15").is_some());
    assert!(parse_shelf_days("2024/11/15").is_some());
}

/// 上架时间解析：空字符串或非法格式应返回 None。
#[test]
fn test_parse_shelf_days_invalid() {
    assert_eq!(parse_shelf_days(""), None);
    assert_eq!(parse_shelf_days("invalid"), None);
    assert_eq!(parse_shelf_days("2024-13-01"), None);
}

/// MaoziPanelData::shelf_days() 方法应基于 shelf_time 字段返回天数。
#[test]
fn test_maozi_panel_data_shelf_days() {
    let mut data = MaoziPanelData::default();
    data.shelf_time = "2024-11".to_string();
    assert!(data.shelf_days().is_some());

    data.shelf_time = String::new();
    assert_eq!(data.shelf_days(), None);
}

/// Bug 1 第二道防线：is_valid_ozon_image_url 过滤规则单测。
#[test]
fn test_is_valid_ozon_image_url() {
    // 真实 Ozon CDN 商品图（.jpg + ozonstatic）→ 合法
    assert!(is_valid_ozon_image_url(
        "https://ir-20.ozonstatic.cn/s3/multimedia-1-2/wc500/8530063850.jpg"
    ));
    // ozon.ru 图片路径含 /images/ → 合法
    assert!(is_valid_ozon_image_url(
        "https://www.ozon.ru/images/products/abc.png"
    ));
    // ozonusercontent CDN → 合法
    assert!(is_valid_ozon_image_url(
        "https://ozonusercontent.com/s3/marketplace/def.webp"
    ));
    // 带查询参数仍以 .jpg 结尾 → 合法
    assert!(is_valid_ozon_image_url(
        "https://cdn.ozon.ru/s3/x.jpg?ts=123"
    ));

    // 毛子 ERP 插件图标：chrome-extension:// → 非法（核心回归）
    assert!(!is_valid_ozon_image_url(
        "chrome-extension://kifocjelffhjimimdnjohjldolickjaa/assets/logo-mz.png"
    ));
    // data: / blob: 协议 → 非法
    assert!(!is_valid_ozon_image_url(
        "data:image/png;base64,iVBORw0KGgo="
    ));
    assert!(!is_valid_ozon_image_url("blob:https://ozon.ru/abc"));
    // 不含 Ozon CDN 特征 → 非法
    assert!(!is_valid_ozon_image_url(
        "https://example.com/path/to/pic.jpg"
    ));
    // .svg → 非法
    assert!(!is_valid_ozon_image_url(
        "https://www.ozon.ru/assets/logo.svg"
    ));
    // logo / icon / favicon / sprite / placeholder 路径 → 非法
    assert!(!is_valid_ozon_image_url(
        "https://ozon-st.cdn.ozon.ru/s3/icon-cart.png"
    ));
    assert!(!is_valid_ozon_image_url(
        "https://ir.ozon.ru/s3/favicon.ico.png"
    ));
    assert!(!is_valid_ozon_image_url("https://cdn.ozon.ru/sprite.png"));
    assert!(!is_valid_ozon_image_url(
        "https://cdn.ozon.ru/placeholder.jpg"
    ));
    // 空串 → 非法
    assert!(!is_valid_ozon_image_url(""));
}

// ===== 新增：Electron 路径纯单测（decision E / Phase 1）=====
// 覆盖 enrich_maozi_panel 的纯逻辑核心：parse_maozi_panel_page / apply_maozi_panel。
// 这些函数不启动浏览器、不联网、不落盘，可在 `cargo test --lib` 离线运行，
// 锁定"删除 CDP 时不丢行为"的关键契约。

/// 最小合法 panel JSON 解析：单 SKU 应进入 map，类目/重量/尺寸正确解析。
#[test]
fn test_parse_maozi_panel_page_minimal() {
    let raw = json!({
        "1801426198": {
            "类目": "家居日用",
            "重量": "1.2kg",
            "长宽高": "200 x 150 x 100"
        }
    });
    let map = parse_maozi_panel_page(&raw);
    assert_eq!(map.len(), 1, "应解析出 1 个 SKU");
    let d = map.get(&1801426198i64).expect("SKU 1801426198 应存在");
    assert_eq!(d.category, "家居日用");
    // 1.2kg -> 1200g
    assert!(
        (d.weight_g - 1200.0).abs() < 1e-6,
        "weight_g 应为 1200，实际 {}",
        d.weight_g
    );
    // 200 x 150 x 100 mm
    assert!((d.length_mm - 200.0).abs() < 1e-6);
    assert!((d.width_mm - 150.0).abs() < 1e-6);
    assert!((d.height_mm - 100.0).abs() < 1e-6);
}

/// sku==0 的条目应被跳过（parse_maozi_panel_page 中 sku 解析为 0 时 continue）。
#[test]
fn test_parse_maozi_panel_page_skips_zero_sku() {
    let raw = json!({
        "0": { "类目": "家居日用", "重量": "1.2kg" }
    });
    let map = parse_maozi_panel_page(&raw);
    assert!(map.is_empty(), "sku==0 的条目不应进入 map");
}

/// 字段全空的单 SKU 条目：parse_maozi_fields 判定 has_any=false → 返回 None → 不进 map。
#[test]
fn test_parse_maozi_panel_page_skips_empty_fields() {
    let raw = json!({
        "123456": {}
    });
    let map = parse_maozi_panel_page(&raw);
    assert!(map.is_empty(), "无任何有效字段的面板条目不应污染 map");
}

/// 毛子懒加载占位符：widget 渲染了但数据还是 "--"，应视为无值，不进 map。
/// 否则会被当成「有效面板 + 月销量=0」误杀（本轮直接丢弃，错过下轮填充）。
#[test]
fn test_parse_maozi_panel_page_skips_placeholder_dashes() {
    let raw = json!({
        "2862304283": {
            "类目": "--",
            "品牌": "--",
            "月销量": "--",
            "SKU": "2862304283"
        }
    });
    let map = parse_maozi_panel_page(&raw);
    assert!(
        map.is_empty(),
        "字段全是占位符 '--' 的面板不应被当成有效数据"
    );
}

/// apply_maozi_panel：Ozon 缺省字段用面板值回写（重量 g→kg，尺寸 mm→cm，类目/跟卖）。
#[test]
fn test_apply_maozi_panel_fills_missing() {
    let mut item = RawOzonItem::default();
    item.sku = 1801426198;
    // 构造面板数据（重量/尺寸/类目/跟卖齐全）
    let mut data = MaoziPanelData::default();
    data.category = "家居日用".to_string();
    data.weight_g = 1200.0; // 1.2kg
    data.length_mm = 200.0;
    data.width_mm = 150.0;
    data.height_mm = 100.0;
    data.seller_count = 11;

    apply_maozi_panel(&mut item, &data);

    assert_eq!(item.category_name, "家居日用");
    assert!(
        (item.weight_kg - 1.2).abs() < 1e-9,
        "weight_kg 应为 1.2，实际 {}",
        item.weight_kg
    );
    assert!((item.length_cm - 20.0).abs() < 1e-9);
    assert!((item.width_cm - 15.0).abs() < 1e-9);
    assert!((item.height_cm - 10.0).abs() < 1e-9);
    assert_eq!(item.follow_sellers, 11);
    // 毛子面板数据应被挂载
    assert!(item.maozi.is_some());
}

/// apply_maozi_panel：Ozon 已有字段不被面板值覆盖（如已设类目/重量则保留）。
#[test]
fn test_apply_maozi_panel_keeps_existing() {
    let mut item = RawOzonItem::default();
    item.sku = 1801426198;
    item.category_name = "已存在类目".to_string();
    item.weight_kg = 2.5; // 已有重量，面板不应覆盖

    let mut data = MaoziPanelData::default();
    data.category = "面板类目".to_string();
    data.weight_g = 900.0;

    apply_maozi_panel(&mut item, &data);

    assert_eq!(item.category_name, "已存在类目", "已有类目不应被面板覆盖");
    assert!(
        (item.weight_kg - 2.5).abs() < 1e-9,
        "已有重量不应被面板覆盖"
    );
}

/// 列表页跟卖报价探针若往懒加载未就绪的卡片里塞空壳对象（仅含 follow_offers），
/// 解析层绝不能判定为有效毛子面板，否则上游会把 Absent 错判成 Present + 月销量=0 永久误杀。
#[test]
fn test_parse_maozi_panel_page_ignores_follow_offers_only_shell() {
    let raw = json!({
        "2862304283": {
            "follow_offers": [
                { "price": 1494.0, "scope": "cross_border", "seller": "A" }
            ]
        },
        "2862304284": {
            "类目": "汽车用品/工具",
            "月销量": "42",
            "重量": "350g",
            "follow_offers": [
                { "price": 1990.0, "scope": "cross_border", "seller": "B" }
            ]
        }
    });
    let map = parse_maozi_panel_page(&raw);
    assert!(
        !map.contains_key(&2862304283),
        "仅含 follow_offers 而无任何毛子面板字段的条目必须忽略，防止误杀为 0 销量"
    );
    let valid = map
        .get(&2862304284)
        .expect("含真实面板字段的条目应正常解析");
    assert_eq!(valid.monthly_sales, 42);
    assert_eq!(valid.follow_offers.len(), 1);
}

#[test]
fn missing_sales_is_not_zero_sales_with_real_offers() {
    let panel = serde_json::json!({"250831398":{"类目":"暂无数据","月销量":"暂无数据","跟卖数量":"2","跟卖最低价":"₽442","重量":"20g"}});
    let map = super::parse_maozi_panel_page(&panel);
    let row = &map[&250831398];
    assert!(row.sales_missing && row.category.is_empty());
    assert_eq!(row.seller_count, 2);
    assert_eq!(row.follow_lowest_rub, 442.0);
    assert_eq!(row.weight_g, 20.0);
}
