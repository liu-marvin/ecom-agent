//! PDP 结构化补全：把探针 `ozon_pdp_struct.js` 的产出收敛成强类型，并合并进 `JobDetail`。
//!
//! 解决的是采集链路上「基础信息有、商业规格全空」的断层：
//! 品牌、图集、完整特性表、描述、条码、重量/尺寸、变体、主题标签此前只能靠
//! `extract_ozon_detail.js` 的 DOM 选择器碰运气，实际填充率极低（品牌 0/133）。
//!
//! 数据源是 Ozon 自己的 widget 状态（`webBrand` / `webGallery` / `webCharacteristics` /
//! `webDescription` / `webDetailSKU` / `webVariant` / `webHashtags`），比 CSS 选择器抗改版。
//!
//! 取值单位约定（与 `collected_products` 一致，避免下游再次换算）：
//! - 尺寸：探针给 mm，落库转 cm；
//! - 重量：探针给 g，落库转 kg。

use serde_json::{json, Map, Value};

/// 探针归一化后的结构化字段。空字符串 / `None` = 未采到（不写库，避免冲掉已有值）。
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct PdpStruct {
    pub brand_name: String,
    pub brand_link: String,
    pub brand_id: i64,
    /// 货号（`webDetailSKU.copyText`），用于草稿「型号名称」。
    pub article: String,
    pub barcode: String,
    pub images: Vec<String>,
    pub description: String,
    /// 描述里的图片（纯图型描述：Ozon 正文只有图片，没有文字）。
    /// 落库到 `rich_description`，编辑器「采集描述」据此渲染富文本。
    pub description_images: Vec<String>,
    pub description_html: String,
    /// 富文本块原始 JSON（对应 Ozon attr 11254），用于「JSON 富内容」面板。
    pub rich_json: String,
    /// 完整特性表 `[{name, value}]`，按 Ozon 页面顺序保留。
    pub characteristics: Vec<Value>,
    pub weight_g: Option<f64>,
    pub length_mm: Option<f64>,
    pub width_mm: Option<f64>,
    pub height_mm: Option<f64>,
    pub hashtags: Vec<String>,
    pub variants: Vec<Value>,
    /// Seller API 的 `description_category_id`（PDP 一般不下发，仅 tracking 有值时才有）。
    pub category_id: i64,
    pub type_id: i64,
    /// 站点类目 id（`/category/<slug>-<id>/` 最深一级），与 Seller 的
    /// description_category_id 不同命名空间，只作类目匹配线索。
    pub category_site_id: i64,
    /// 站点类目名（最深一级面包屑，形如「家具垫」/「Подушки для мебели」）。
    pub category_name: String,
    /// 完整面包屑名列表（从根到叶），用于消歧同名类目。
    pub category_path: Vec<String>,
    /// 面包屑原始项 `[{name, categoryId, refine}]`，转成 `breadcrumbs` 列供 category_resolver 使用。
    pub category_crumbs: Vec<Value>,
    /// `data-state` / `fetch:composer-api.bx` 等，写日志用于分诊。
    pub source: String,
}

impl PdpStruct {
    /// 是否拿到了任何可落库的字段（全空则调用方直接跳过，省一次 UPDATE）。
    pub(crate) fn is_empty(&self) -> bool {
        self.brand_name.is_empty()
            && self.images.is_empty()
            && self.characteristics.is_empty()
            && self.description.is_empty()
            && self.description_images.is_empty()
            && self.barcode.is_empty()
            && self.article.is_empty()
            && self.weight_g.is_none()
            && self.length_mm.is_none()
            && self.category_name.is_empty()
            && self.hashtags.is_empty()
    }

    /// 特性转成 `{名称: 值}` 映射，供 `map_characteristics` 复用既有规则表。
    pub(crate) fn characteristics_map(&self) -> Value {
        let mut map = Map::new();
        for item in &self.characteristics {
            let name = item.get("name").and_then(|v| v.as_str()).unwrap_or("");
            let value = item.get("value").and_then(|v| v.as_str()).unwrap_or("");
            if name.is_empty() || value.is_empty() {
                continue;
            }
            map.insert(name.to_string(), json!(value));
        }
        Value::Object(map)
    }
}

fn text(v: &Value, key: &str) -> String {
    v.get(key)
        .and_then(|x| x.as_str())
        .unwrap_or("")
        .trim()
        .to_string()
}

fn num(v: &Value, key: &str) -> Option<f64> {
    v.get(key)
        .and_then(|x| x.as_f64())
        .filter(|n| n.is_finite() && *n > 0.0)
}

fn int(v: &Value, key: &str) -> i64 {
    v.get(key).and_then(|x| x.as_i64()).unwrap_or(0)
}

fn str_array(v: &Value, key: &str) -> Vec<String> {
    v.get(key)
        .and_then(|x| x.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str())
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect()
        })
        .unwrap_or_default()
}

fn value_array(v: &Value, key: &str) -> Vec<Value> {
    v.get(key)
        .and_then(|x| x.as_array())
        .cloned()
        .unwrap_or_default()
}

/// 解析探针返回值。探针侧已完成单位换算与文本归一，这里只做类型收敛。
pub(crate) fn parse_pdp_struct(v: &Value) -> PdpStruct {
    let mut out = PdpStruct {
        source: text(v, "source"),
        article: text(v, "article"),
        barcode: text(v, "barcode"),
        description: text(v, "description"),
        description_html: text(v, "descriptionHtml"),
        description_images: str_array(v, "descriptionImages"),
        rich_json: text(v, "richJson"),
        images: str_array(v, "images"),
        hashtags: str_array(v, "hashtags"),
        characteristics: value_array(v, "characteristics"),
        variants: value_array(v, "variants"),
        ..Default::default()
    };

    if let Some(b) = v.get("brand").and_then(|x| x.as_object()) {
        out.brand_name = text(&Value::Object(b.clone()), "name");
        out.brand_link = text(&Value::Object(b.clone()), "link");
        out.brand_id = b.get("id").and_then(|x| x.as_i64()).unwrap_or(0);
    }

    if let Some(s) = v.get("specs").and_then(|x| x.as_object()) {
        let sv = Value::Object(s.clone());
        out.weight_g = num(&sv, "weightG");
        out.length_mm = num(&sv, "lengthMm");
        out.width_mm = num(&sv, "widthMm");
        out.height_mm = num(&sv, "heightMm");
    }

    if let Some(c) = v.get("category") {
        out.category_id = int(c, "id");
        out.type_id = int(c, "typeId");
        out.category_site_id = int(c, "siteCategoryId");
        out.category_name = text(c, "name");
        out.category_path = str_array(c, "pathNames");
        out.category_crumbs = value_array(c, "crumbs");
    }

    out
}

/// 图片合并：PDP 图集是完整列表，DOM 只是当前渲染到的几张，因此 PDP 在前。
pub(crate) fn merge_images(pdp: &[String], dom: &[String]) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    pdp.iter()
        .chain(dom.iter())
        .filter(|u| !u.trim().is_empty() && seen.insert(u.as_str()))
        .cloned()
        .collect()
}

/// 探针结果的「富内容丰富度」评分，用于多轮探测时挑最好的一轮。
///
/// - `≥ 1000`：拿到了原生富块（含图文混排，能还原标题/正文/排版），可提前收工；
/// - `1..1000`：只有描述图（纯图型描述，或富块还没水合）；
/// - `0`：既无富块也无描述图。
pub(crate) fn rich_score(p: &PdpStruct) -> usize {
    if !p.rich_json.trim().is_empty() {
        1000 + p.rich_json.len().min(900)
    } else {
        p.description_images.len()
    }
}

/// `rich_description` 的 SET 片段（单独抽出，便于守卫测试）。
///
/// 语义：空值写入；「纯图兜底」允许被原生富块升级；已有原生富块不被降级覆盖。
///
/// ⚠️ 判「纯图兜底」不能用 `LIKE '{"kind":"images"%'` —— `serde_json::json!`
/// 默认按 key 排序序列化，落库实际是 `{"html":…,"images":…,"kind":"images"}`，
/// 前缀匹配永远失败（踩过一次：升级被自己挡住，富内容一直是纯图）。
pub(crate) const RICH_DESCRIPTION_SET: &str =
    "rich_description=CASE WHEN rich_description IS NULL OR rich_description='' OR rich_description='[]' \
     OR instr(rich_description, '\"kind\":\"images\"') > 0 THEN ? ELSE rich_description END";

/// 组装要落进 `collected_products.rich_description` 的富描述 JSON 字符串。
///
/// 优先级：**原生富块 `richJson` > 纯图兜底 `{kind:"images"}`**。
///
/// 纯图兜底会丢掉块级正文（只留 `<img>` + `<p>` 的 HTML），所以只要有原生富块就必须用它：
/// 原生结构里 `raShowcase/chess` 的每个 block 同时带 `img` 与 `title`/`text`，
/// 是「图文混排」唯一能还原排版与顺序的形态。
///
/// 返回 `None` 表示没有任何可写的富内容（既不臆造空壳，也不清空已有值）。
pub(crate) fn build_rich_payload(p: &PdpStruct) -> Option<String> {
    if !p.rich_json.trim().is_empty() {
        return Some(p.rich_json.clone());
    }
    if !p.description_images.is_empty() {
        return Some(
            json!({
                "kind": "images",
                "images": p.description_images,
                "html": p.description_html,
            })
            .to_string(),
        );
    }
    None
}

/// 把结构化字段回写 `collected_products`（按需拼 SET，空值一律不写，避免冲掉已有数据）。
///
/// 单位换算集中在这里：尺寸 mm → cm、重量 g → kg，与 `build_draft_payload`
/// 的读取口径一致，下游不再二次换算。
pub(crate) async fn persist_product_pdp(product_id: i64, p: &PdpStruct) {
    if product_id <= 0 {
        return;
    }
    let mut sets: Vec<&'static str> = Vec::new();
    let mut params: Vec<Value> = Vec::new();

    fn push(sets: &mut Vec<&'static str>, params: &mut Vec<Value>, col: &'static str, val: Value) {
        sets.push(col);
        params.push(val);
    }

    if !p.brand_name.is_empty() {
        push(&mut sets, &mut params, "brand=?", json!(p.brand_name));
        push(&mut sets, &mut params, "brand_link=?", json!(p.brand_link));
        if p.brand_id > 0 {
            push(&mut sets, &mut params, "brand_id=?", json!(p.brand_id));
        }
    }
    if !p.barcode.is_empty() {
        push(&mut sets, &mut params, "barcode=?", json!(p.barcode));
    }
    // ★ 完整特征表 [{name,value}] 落库：编辑器「采集特性」tab 读
    // collected_products.characteristics_all（见 ProductEditor.jsx:2715）。
    // 探针采到 40+ 项（如耳机 sku 3406448137 实测 45 项），但只有约 20 项能映射到
    // 「属性参数」表单字段，其余此前全部丢失——现在完整保留供人工参考。
    if !p.characteristics.is_empty() {
        let chars_all =
            serde_json::to_string(&p.characteristics).unwrap_or_else(|_| "[]".to_string());
        push(
            &mut sets,
            &mut params,
            "characteristics_all=?",
            json!(chars_all),
        );
    }
    // 描述：探针可能命中 UI 引导语/类目横幅/链接（见 `is_noise_description`），
    // 这里再挡一道 —— 这一列是全链路唯一的真描述来源，写进垃圾后要人工清。
    if !p.description.is_empty() && !crate::application::is_noise_description(&p.description, "") {
        push(
            &mut sets,
            &mut params,
            "description=?",
            json!(p.description),
        );
    }
    // 富描述优先级：**Ozon 原生富块 > 纯图兜底**。
    //
    // 原生 `richAnnotationJson`（`{content:[{widgetName:"raShowcase",type:"chess"|"roll",blocks:[…]}]}`）
    // 是唯一带得动「图文混排」的结构：blocks 里 `img` 是图、`title`/`text` 是标题与正文段落。
    // 此前 `rich_json` 解析了却从不落库，只有 `{kind:"images"}` 兜底会被写 ——
    // 结果是**描述越丰富（图文混排）的商品，落到库里反而越空**（只剩图、正文全丢）。
    // 现在原生结构优先，纯图形态仅在没有任何富块时兜底。
    if let Some(rich) = build_rich_payload(p) {
        // 空值写；另外允许「纯图兜底」被原生富块升级（重采后能补齐正文），
        // 但已有的原生富块不会被后来的兜底值覆盖。
        //
        // ⚠️ 判「纯图兜底」不能用 `LIKE '{"kind":"images"%'`：`serde_json::json!`
        // 默认按 key 排序序列化，落库实际是 `{"html":…,"images":…,"kind":"images"}`，
        // 前缀匹配永远失败（踩过一次：升级被自己挡住，富内容一直是纯图）。
        push(&mut sets, &mut params, RICH_DESCRIPTION_SET, json!(rich));
    }
    if p.images.len() >= 2 {
        // 单图多半是 DOM 兜底拿到的封面，不值得覆盖主采集已写入的更完整图集。
        let json_images = serde_json::to_string(&p.images).unwrap_or_else(|_| "[]".to_string());
        push(&mut sets, &mut params, "images=?", json!(json_images));
    }
    // 尺寸 mm → cm、重量 g → kg：与 build_draft_payload 的读取口径一致。
    for (col, mm) in [
        ("length_cm=?", p.length_mm),
        ("width_cm=?", p.width_mm),
        ("height_cm=?", p.height_mm),
    ] {
        if let Some(v) = mm {
            push(
                &mut sets,
                &mut params,
                col,
                json!((v / 10.0 * 100.0).round() / 100.0),
            );
        }
    }
    if let Some(g) = p.weight_g {
        push(
            &mut sets,
            &mut params,
            "weight_kg=?",
            json!((g / 1000.0 * 1000.0).round() / 1000.0),
        );
    }
    if !p.hashtags.is_empty() {
        let tags = serde_json::to_string(&p.hashtags).unwrap_or_else(|_| "[]".to_string());
        push(&mut sets, &mut params, "hashtags=?", json!(tags));
    }
    if !p.variants.is_empty() {
        let variants = serde_json::to_string(&p.variants).unwrap_or_else(|_| "[]".to_string());
        push(
            &mut sets,
            &mut params,
            "ozon_variants=?",
            json!(variants.clone()),
        );
        // 编辑器「变体 SKU」面板读 product.variants（见 ProductEditor buildInitialDraft），
        // 这里只在为空时补写，避免覆盖 pdp_field_service 已写入的结构化变体。
        push(
            &mut sets,
            &mut params,
            "variants=CASE WHEN variants IS NULL OR variants='' OR variants='[]' THEN ? ELSE variants END",
            json!(variants),
        );
    }
    if p.category_id > 0 {
        push(
            &mut sets,
            &mut params,
            "ozon_category_id=?",
            json!(p.category_id),
        );
    }
    // 站点类目（面包屑）与 Seller 的 description_category_id 不同命名空间：
    // 单独存 name / site_id / path，供编辑器「类目」面板作为建议类目展示，
    // 并让 category_resolver 用「叶子名 + 父级链」做更准的匹配。
    if !p.category_name.is_empty() {
        push(
            &mut sets,
            &mut params,
            "category_name=?",
            json!(p.category_name),
        );
        if p.category_site_id > 0 {
            push(
                &mut sets,
                &mut params,
                "ozon_category_site_id=?",
                json!(p.category_site_id),
            );
        }
        if !p.category_path.is_empty() {
            let path = serde_json::to_string(&p.category_path).unwrap_or_else(|_| "[]".to_string());
            push(&mut sets, &mut params, "ozon_category_path=?", json!(path));
        }
        // breadcrumbs 列是 category_resolver 的输入（它读最后一项的 title）。
        // 只在为空时补写，避免覆盖采集侧已写入的更权威面包屑。
        if !p.category_crumbs.is_empty() {
            let crumbs: Vec<Value> = p
                .category_crumbs
                .iter()
                .filter_map(|c| {
                    let name = c.get("name").and_then(|v| v.as_str()).unwrap_or("");
                    if name.is_empty() {
                        return None;
                    }
                    Some(json!({
                        "title": name,
                        "categoryId": c.get("categoryId").and_then(|v| v.as_i64()).unwrap_or(0),
                        "refine": c.get("refine").and_then(|v| v.as_bool()).unwrap_or(false),
                    }))
                })
                .collect();
            if !crumbs.is_empty() {
                let json_crumbs =
                    serde_json::to_string(&crumbs).unwrap_or_else(|_| "[]".to_string());
                push(
                    &mut sets,
                    &mut params,
                    "breadcrumbs=CASE WHEN breadcrumbs IS NULL OR breadcrumbs='' OR breadcrumbs='[]' THEN ? ELSE breadcrumbs END",
                    json!(json_crumbs),
                );
            }
        }
    }

    if sets.is_empty() {
        return;
    }
    let sql = format!(
        "UPDATE collected_products SET {}, updated_at=? WHERE id=?",
        sets.join(", ")
    );
    params.push(json!(crate::application::now_str()));
    params.push(json!(product_id));
    if let Err(e) = crate::persistence::blocking::execute_vals(sql, params).await {
        log::warn!(
            "[Enrichment] product {} 结构化字段落库失败（已忽略）: {}",
            product_id,
            e
        );
    }
}
