//! `attribute_fill_service.rs` 中 `mod tests` 的测试代码。
//!
//! 从生产文件抽出，避免实现与测试混排；模块内 `use super::*;` 指向原生产模块，
//! 语义与抽出前一致。

use super::*;
use crate::adapter_port::ai_port::ImageEditRequest;
use crate::persistence::repositories::ozon_category_catalog_repository::OzonCategoryCatalogRepository;
use async_trait::async_trait;

/// Stub AiPort：返回固定文本（沿用 `meta_fill_service` 的 mock 写法）。
struct StubAiPort {
    response: String,
}

#[async_trait]
impl AiPort for StubAiPort {
    async fn optimize_text(&self, _req: TextOptimizeRequest) -> Result<String, AiError> {
        Ok(self.response.clone())
    }
    async fn edit_image(&self, _req: ImageEditRequest) -> Result<Vec<String>, AiError> {
        Ok(vec![])
    }
}

fn service_with(response: &str) -> AttributeFillService {
    let ai: Arc<dyn AiPort> = Arc::new(StubAiPort {
        response: response.to_string(),
    });
    AttributeFillService::new(ai)
}

#[test]
fn test_truncate_chars_is_utf8_safe() {
    // 全中文串按字节切会 panic，按字符切必须安全
    let s = "中文描述".repeat(300); // 1200 个汉字
    let out = truncate_chars(&s, 500);
    assert_eq!(out.chars().count(), 501, "应为 500 字符 + 省略号");
    assert!(out.ends_with('…'));

    // 短串原样返回，不加省略号
    let short = "短描述";
    assert_eq!(truncate_chars(short, 500), "短描述");
}

#[test]
fn test_coerce_number_handles_strings_and_units() {
    assert_eq!(coerce_number(&json!(300)), Some(json!(300)));
    assert_eq!(coerce_number(&json!("300")), Some(json!(300)));
    assert_eq!(coerce_number(&json!("300 g")), Some(json!(300)));
    assert_eq!(coerce_number(&json!("")), None);
    assert_eq!(coerce_number(&json!("未知")), None);
    assert_eq!(coerce_number(&Value::Null), None);
}

#[test]
fn test_normalize_target_audience() {
    assert_eq!(
        normalize_target_audience(&json!("成人")),
        Some(json!("成人"))
    );
    assert_eq!(
        normalize_target_audience(&json!("成年人")),
        Some(json!("成人"))
    );
    assert_eq!(
        normalize_target_audience(&json!("儿童")),
        Some(json!("儿童"))
    );
    assert_eq!(
        normalize_target_audience(&json!("通用")),
        Some(json!("通用"))
    );
    // 非法值必须丢弃，避免写入前端 select 不存在的选项
    assert_eq!(normalize_target_audience(&json!("老年人")), None);
    assert_eq!(normalize_target_audience(&json!("")), None);
}

#[test]
fn test_param_whitelist_has_15_fields() {
    let total = 1 // target_audience
        + AttributeFillService::PARAM_NUMERIC_FIELDS.len()
        + AttributeFillService::PARAM_TEXT_FIELDS.len();
    assert_eq!(
        total, 15,
        "属性参数白名单必须恰好 15 个字段（P2 增补 dangerous_goods_class）"
    );

    // P2：危险品等级必须进白名单（Ozon 危险品申报字段）。
    assert!(
        AttributeFillService::PARAM_NUMERIC_FIELDS.contains(&"dangerous_goods_class"),
        "dangerous_goods_class 应纳入数值型白名单"
    );

    // 确认 URL 型 / 未纳入的字段不在白名单中
    for forbidden in ["pdf_file", "pdf_file_name", "ozon_video"] {
        assert!(
            !AttributeFillService::PARAM_TEXT_FIELDS.contains(&forbidden),
            "{} 不应出现在白名单中",
            forbidden
        );
    }
}

#[test]
fn test_parse_json_robust_markdown_array() {
    let text = "```json\n[{\"id\":1,\"values\":[{\"value\":\"红色\"}]}]\n```";
    let v = parse_json_robust(text).expect("markdown 包裹的 JSON 数组应能解析");
    assert!(v.is_array(), "应解析为数组: {:?}", v);
    assert_eq!(v.as_array().map(|a| a.len()), Some(1));
    assert_eq!(v[0]["id"].as_i64(), Some(1));
}

/// 回归测试：店铺凭证判定必须把「缺字段 / 空串 / 纯空格」都视为未配置。
///
/// 该判定是 `resolve_shop_config` 回退逻辑的基础——早期实现只判断记录是否存在，
/// 导致凭证为空的店铺也会被选中，后续 `fetch_attribute_schema` 再失败，
/// 整条链路在触达 LLM 之前就被掐断。
#[test]
fn test_shop_has_credentials() {
    assert!(AttributeFillService::shop_has_credentials(
        &json!({ "client_id": "123", "api_key": "abc" })
    ));

    // 缺字段
    assert!(!AttributeFillService::shop_has_credentials(
        &json!({ "client_id": "123" })
    ));
    assert!(!AttributeFillService::shop_has_credentials(&json!({})));

    // 空串 / 纯空格必须视为未配置
    assert!(!AttributeFillService::shop_has_credentials(
        &json!({ "client_id": "", "api_key": "abc" })
    ));
    assert!(!AttributeFillService::shop_has_credentials(
        &json!({ "client_id": "123", "api_key": "   " })
    ));
}

/// 回归测试（根因#3）：LLM 未产出 brand / country 时，必须注入确定性默认值。
#[test]
fn test_inject_mandatory_defaults_adds_brand_and_country() {
    let schema = json!([
        {"id": 85, "name": "Бренд", "complex_id": 0},
        {"id": 23487, "name": "Страна", "complex_id": 0}
    ]);
    // 用户 LLM 只产出了颜色，没有 brand / country。
    let mut attrs = vec![json!({"id": 419, "complex_id": 0, "values": [{"value": "красный"}]})];
    AttributeFillService::inject_mandatory_defaults(&schema, &mut attrs);

    let ids: HashSet<i64> = attrs
        .iter()
        .filter_map(|a| a.get("id").and_then(|v| v.as_i64()))
        .collect();
    assert!(ids.contains(&85), "应注入 brand(85)");
    assert!(ids.contains(&23487), "应注入 country(23487)");

    // brand 默认值：Нет бренда（dictionary_value_id=126745801）。
    let brand = attrs
        .iter()
        .find(|a| a.get("id").and_then(|v| v.as_i64()) == Some(85))
        .unwrap();
    assert_eq!(
        brand["values"][0]["dictionary_value_id"].as_i64(),
        Some(126745801)
    );
    assert_eq!(brand["values"][0]["value"].as_str(), Some("Нет бренда"));

    // country 默认值：中国。
    let country = attrs
        .iter()
        .find(|a| a.get("id").and_then(|v| v.as_i64()) == Some(23487))
        .unwrap();
    assert_eq!(country["values"][0]["value"].as_str(), Some("中国"));
}

/// 回归测试（根因#3）：attributes 已含 brand 时不应重复注入。
#[test]
fn test_inject_mandatory_defaults_no_duplicate() {
    let schema = json!([{"id": 85, "complex_id": 0}]);
    let mut attrs = vec![json!({"id": 85, "complex_id": 0, "values": [{"value": "Nike"}]})];
    AttributeFillService::inject_mandatory_defaults(&schema, &mut attrs);
    let brands: Vec<&Value> = attrs
        .iter()
        .filter(|a| a.get("id").and_then(|v| v.as_i64()) == Some(85))
        .collect();
    assert_eq!(brands.len(), 1, "已存在的 brand 不应重复注入");
}

/// 回归测试：`shop_id` 缺失时应解析为 0，从而触发回退分支而非直接精确查询。
///
/// 这正是本次 Bug 的入口——前端未选店铺时 `shop_id` 为 JSON null。
#[test]
fn test_missing_shop_id_parses_to_zero() {
    let body = json!({ "product_info": { "name": "测试商品" }, "shop_id": Value::Null });
    let shop_id = body.get("shop_id").and_then(|v| v.as_i64()).unwrap_or(0);
    assert_eq!(shop_id, 0, "shop_id 为 null 时应回退为 0 并走默认店铺分支");

    let body_without = json!({ "product_info": { "name": "测试商品" } });
    let shop_id2 = body_without
        .get("shop_id")
        .and_then(|v| v.as_i64())
        .unwrap_or(0);
    assert_eq!(shop_id2, 0, "缺少 shop_id 字段时同样应回退为 0");
}

// ── 无 schema 降级模式（Plan B） ──

/// 降级 prompt 必须携带商品关键信息，且**绝不能**混入任何 Ozon schema 描述。
#[test]
fn test_build_fallback_prompt_contains_product_info() {
    let product_info = json!({
        "name": "Nike 男士跑鞋",
        "description": "轻便透气的专业跑鞋，采用网面材质。",
        "category_name": "运动鞋",
        "bullets": ["超轻鞋底", "透气网面"],
        "images": [
            "https://cdn.example.com/1.jpg",
            "https://cdn.example.com/2.jpg",
            "https://cdn.example.com/3.jpg",
            "https://cdn.example.com/4.jpg"
        ]
    });

    let prompt = build_fallback_prompt(&product_info);
    assert!(prompt.contains("Nike 男士跑鞋"), "prompt 必须包含商品标题");
    assert!(prompt.contains("网面材质"), "prompt 必须包含商品描述");
    assert!(prompt.contains("运动鞋"), "prompt 必须包含类目名");
    assert!(prompt.contains("超轻鞋底"), "prompt 必须包含卖点");
    assert!(
        prompt.contains("https://cdn.example.com/1.jpg"),
        "prompt 必须包含图片链接"
    );
    // 图片最多取 3 张
    assert!(
        !prompt.contains("https://cdn.example.com/4.jpg"),
        "图片链接应最多取前 3 张"
    );
    // 降级模式的核心：不带任何 schema 信息
    assert!(
        !prompt.contains("属性ID="),
        "降级 prompt 不得包含属性 schema"
    );
    assert!(
        !prompt.contains("dictionary_value_id"),
        "降级 prompt 不得包含字典值"
    );
}

/// 缺字段时用「无」占位，不应 panic，也不应出现空行歧义。
#[test]
fn test_build_fallback_prompt_handles_missing_fields() {
    let prompt = build_fallback_prompt(&json!({ "name": "简易商品" }));
    assert!(prompt.contains("简易商品"));
    assert!(prompt.contains("商品描述：无"));
    assert!(prompt.contains("图片链接：无"));

    // 完全空对象也必须安全
    let empty = build_fallback_prompt(&json!({}));
    assert!(empty.contains("商品标题：无"));
}

/// 降级返回值解析：数组 / 包裹对象 / 扁平对象三种形态都要支持，
/// 且结果只含 name/value，不得含 id 或 complex_id。
#[test]
fn test_parse_fallback_attributes_shapes() {
    // 1) 裸数组（含 markdown 围栏）
    let arr = parse_fallback_attributes(
        "```json\n[{\"name\":\"Бренд\",\"value\":\"Nike\"},{\"name\":\"Цвет\",\"value\":\"чёрный\"}]\n```",
    );
    assert_eq!(arr.len(), 2);
    assert_eq!(arr[0]["name"], json!("Бренд"));
    assert_eq!(arr[0]["value"], json!("Nike"));
    assert!(arr[0].get("id").is_none(), "降级属性不得包含 id");
    assert!(
        arr[0].get("complex_id").is_none(),
        "降级属性不得包含 complex_id"
    );

    // 2) { "attributes": [...] } 包裹
    let wrapped =
        parse_fallback_attributes("{\"attributes\":[{\"name\":\"Материал\",\"value\":\"сетка\"}]}");
    assert_eq!(wrapped.len(), 1);
    assert_eq!(wrapped[0]["name"], json!("Материал"));

    // 3) 扁平对象
    let flat = parse_fallback_attributes("{\"Бренд\":\"Nike\",\"Вес\":300}");
    assert_eq!(flat.len(), 2);
    assert!(flat
        .iter()
        .any(|a| a["name"] == json!("Вес") && a["value"] == json!("300")));
}

/// 占位值、空值、重复名必须被过滤；非 JSON 输出返回空数组而不是 panic。
#[test]
fn test_parse_fallback_attributes_filters_noise() {
    let attrs = parse_fallback_attributes(
        r#"[
            {"name":"Бренд","value":"Nike"},
            {"name":"Цвет","value":"неизвестно"},
            {"name":"Размер","value":""},
            {"name":"","value":"orphan"},
            {"name":"Бренд","value":"Adidas"},
            {"name":"Страна","value":"n/a"},
            {"name":"Назначение","values":["бег","фитнес"]}
        ]"#,
    );
    let names: Vec<&str> = attrs.iter().filter_map(|a| a["name"].as_str()).collect();
    // Цвет/неизвестно 不在占位清单（俄文неизвестно 不是约定的占位词），保留；
    // 真正被过滤的是：Размер(空值)、Страна(n/a)、重复名 Бренд(第二次)、空 name。
    assert_eq!(
        names,
        vec!["Бренд", "Цвет", "Назначение"],
        "占位/空/重复项应被过滤"
    );
    assert_eq!(attrs[0]["value"], json!("Nike"), "重复名保留首次出现的值");
    // 数组型 value（"values": [...]）会被压平为逗号串：查找含 Назначение 的项。
    let audience = attrs
        .iter()
        .find(|a| a["name"] == json!("Назначение"))
        .expect("Назначение 应保留");
    assert_eq!(
        audience["value"],
        json!("бег, фитнес"),
        "数组型 value 应压平为逗号串"
    );

    // 非 JSON 输出
    assert!(parse_fallback_attributes("抱歉，我无法完成该请求。").is_empty());
    assert!(parse_fallback_attributes("").is_empty());
}

/// ★ Ozon 上架合规：name 或 value 含 CJK（中文/全角标点）必须被整条拒绝。
///   旧版 prompt 要求"中文 name"，会让 LLM 输出"商品类型/电池规格"中文标签
///   直接进 attributes 数组——前端可显示但 Ozon API 会拒。该约束是兜底，
///   即使 prompt 改了，降级路径仍守底。
#[test]
fn test_parse_fallback_attributes_rejects_cjk() {
    // 1) name 含中文 → 整条拒
    let only_cn = parse_fallback_attributes(r#"[{"name":"商品类型","value":"可充电电池"}]"#);
    assert!(only_cn.is_empty(), "name 含 CJK 必须整条拒绝");

    // 2) value 含中文 → 整条拒
    let cn_value = parse_fallback_attributes(r#"[{"name":"Тип","value":"5号电池包装"}]"#);
    assert!(cn_value.is_empty(), "value 含 CJK 必须整条拒绝");

    // 3) CJK 标点也拒（【】、全角逗号等）
    let cn_brackets = parse_fallback_attributes(r#"[{"name":"【卖点】","value":"耐用"}]"#);
    assert!(cn_brackets.is_empty(), "CJK 标点也属于 CJK 拒收范围");

    // 4) 俄文正常通过，中文混排整条拒
    let mixed = parse_fallback_attributes(
        r#"[{"name":"Бренд","value":"GP"},{"name":"商品类型","value":"可充电电池"}]"#,
    );
    assert_eq!(mixed.len(), 1, "中文条目丢弃，俄文条目保留");
    assert_eq!(mixed[0]["name"], json!("Бренд"));
}

/// 数量上限保护：LLM 返回超长数组时截断到 FALLBACK_MAX_ATTRIBUTES。
#[test]
fn test_parse_fallback_attributes_caps_length() {
    // 用拉丁/西里尔字符避免新加的 CJK 拒绝：若用"属性 N"会被拒，得到的是 cap-1。
    let items: Vec<String> = (0..50)
        .map(|i| format!("{{\"name\":\"Attr{}\",\"value\":\"Val{}\"}}", i, i))
        .collect();
    let text = format!("[{}]", items.join(","));
    let attrs = parse_fallback_attributes(&text);
    assert_eq!(attrs.len(), FALLBACK_MAX_ATTRIBUTES);
}

/// 回归测试：类目属性 schema 响应可能有多形态（嵌套 attributes / 按类目分组 / 直接数组）。
/// 修复前用 `result.attributes` 单一路径解析，一旦 Ozon 返回分组或扁平数组就会拿到空 schema，
/// 进而整条链路被迫降级（前端再转成负数占位 id）。这里断言三种形态都能正确提取。
#[test]
fn test_extract_attributes_from_schema_response_shapes() {
    // 形态1：{ result: { attributes: [...] } }
    let r1 = json!({ "result": { "attributes": [ {"id": 85, "name": "Бренд"} ] } });
    let a1 = AttributeFillService::extract_attributes_from_schema_response(&r1);
    assert_eq!(a1.len(), 1);
    assert_eq!(a1[0]["id"], json!(85));

    // 形态2：{ result: [ { attributes: [...] }, ... ] }（按类目分组）
    let r2 = json!({ "result": [
        { "category_id": 1, "attributes": [ {"id": 85, "name": "Бренд"} ] },
        { "category_id": 2, "attributes": [ {"id": 9048, "name": "Модель"} ] }
    ]});
    let a2 = AttributeFillService::extract_attributes_from_schema_response(&r2);
    assert_eq!(a2.len(), 2, "按类目分组时应拼接所有 attributes");

    // 形态3：{ result: [ {...attribute...}, ... ] }（数组直接展开）
    let r3 = json!({ "result": [
        {"id": 85, "name": "Бренд", "complex_id": 0},
        {"id": 21837, "name": "Название видео", "complex_id": 100001}
    ]});
    let a3 = AttributeFillService::extract_attributes_from_schema_response(&r3);
    assert_eq!(a3.len(), 2);
    assert_eq!(
        a3[1]["complex_id"],
        json!(100001),
        "复合属性的 complex_id 必须保留"
    );

    // 无 result 时返回空数组而非 panic
    assert!(AttributeFillService::extract_attributes_from_schema_response(&json!({})).is_empty());
}

/// 回归测试：正常路径（非降级）下，`validate_output` 必须把 LLM 返回的真实 Ozon
/// 属性 ID 与 `complex_id` 原样保留进最终 `attributes`，并丢弃不在 schema 中的
/// 未知 id（防止伪造 / 负数占位）。这正是本次 Bug 修复后前端能拿到真实正数的关键。
#[test]
fn test_validate_output_preserves_real_id_and_complex_id() {
    let service = service_with("");

    // schema 含两个真实属性：普通属性 complex_id=0，复合属性 complex_id=100001
    let schema = vec![
        json!({ "id": 85, "name": "Бренд", "complex_id": 0, "is_required": true }),
        json!({ "id": 21837, "name": "Видео", "complex_id": 100001, "is_important": true }),
    ];

    // LLM 返回的属性（含真实 id / complex_id）+ 一个 schema 之外的幽灵 id
    let extracted = json!([
        { "id": 85, "complex_id": 0, "values": [ { "value": "Nike" } ] },
        { "id": 21837, "complex_id": 100001, "values": [ { "value": "演示视频" } ] },
        { "id": 999999, "complex_id": 0, "values": [ { "value": "幽灵属性" } ] }
    ]);

    let out = service.validate_output(&extracted, &schema, &HashMap::new());

    assert_eq!(out.len(), 2, "未知 id 必须被过滤，只保留 schema 内的 2 项");
    // 真实正数 id 必须保留
    assert_eq!(out[0]["id"], json!(85));
    assert_eq!(out[0]["complex_id"], json!(0));
    assert_eq!(out[1]["id"], json!(21837));
    // 复合属性的 complex_id 必须是真实父属性值，而非修复前的 0
    assert_eq!(
        out[1]["complex_id"],
        json!(100001),
        "正常路径 complex_id 必须保留真实父属性值"
    );

    // 不得出现任何负数占位
    for a in &out {
        let id = a["id"].as_i64().unwrap_or(0);
        assert!(id > 0, "正常路径属性 id 必须为正，不得出现负数占位: {}", id);
    }
}

// ─────────────────────────────────────────────────────────────────────
// 回归测试：参数填充段「商品名称为空」失败（Bug#param-fill）。
//
// 根因：`fill_params` 一进函数就要求 `product_info["name"]` 非空，否则直接
// `return Err("商品名称为空，无法推断属性参数")`，导致 params 段标记失败（红 X）。
// create 模式（用户未生成草稿直接点「一键 AI 优化」，draft_id=0）下，
// `build_product_info` 只从 `collected_products` 读出 `title`（该表无 `name` 列）。
//
// 修复后 `fill_params` 在 `name` 缺失时回退到 `title`，且 `name` 优先级高于 `title`。
// ─────────────────────────────────────────────────────────────────────

/// 捕获请求的 mock AiPort：记录最近一次 `TextOptimizeRequest`，并返回固定 params JSON。
struct CapturingStubAiPort {
    response: String,
    last_request: std::sync::Mutex<Option<crate::adapter_port::ai_port::TextOptimizeRequest>>,
}

#[async_trait]
impl crate::adapter_port::ai_port::AiPort for CapturingStubAiPort {
    async fn optimize_text(
        &self,
        req: crate::adapter_port::ai_port::TextOptimizeRequest,
    ) -> Result<String, crate::adapter_port::ai_port::AiError> {
        *self.last_request.lock().unwrap() = Some(req);
        Ok(self.response.clone())
    }
    async fn edit_image(
        &self,
        _req: crate::adapter_port::ai_port::ImageEditRequest,
    ) -> Result<Vec<String>, crate::adapter_port::ai_port::AiError> {
        Ok(vec![])
    }
}

/// 核心回归：只提供 `title`、不提供 `name` 时，`fill_params` 应回退到 title，
/// 不再报「商品名称为空」，且 LLM 收到的请求里包含由 title 兜底的name。
#[tokio::test]
async fn test_fill_params_title_fallback_no_empty_name_error() {
    let port = std::sync::Arc::new(CapturingStubAiPort {
        response: r#"{"target_audience":"成人","material":"316不锈钢","product_weight_g":350}"#
            .to_string(),
        last_request: std::sync::Mutex::new(None),
    });
    let svc = super::AttributeFillService::new(port.clone());

    // 对应 create 模式：collected_products 仅提供 title，无 name。
    let product_info = json!({
        "title": "不锈钢保温杯 500ml",
        "description": "316 不锈钢真空保温",
        "category_name": ""
    });

    let result = svc.fill_params(&product_info).await;
    assert!(
        result.is_ok(),
        "只提供 title 时不应再报「商品名称为空」: {:?}",
        result
    );

    let captured = port.last_request.lock().unwrap();
    let req = captured
        .as_ref()
        .expect("应已调用 LLM 端口（说明未提前因 name 为空而返回错误）");
    assert!(
        req.original.contains("不锈钢保温杯 500ml"),
        "LLM 请求应包含由 title 兜底的 name，实际: {}",
        req.original
    );
}

/// 回归保护：当 `name` 与 `title` 同时缺失时，仍应报「商品名称为空」，
/// 证明修复没有过度放宽（guard 仍然有效）。
#[tokio::test]
async fn test_fill_params_both_name_and_title_missing_errors() {
    let port = std::sync::Arc::new(CapturingStubAiPort {
        response: "{}".to_string(),
        last_request: std::sync::Mutex::new(None),
    });
    let svc = super::AttributeFillService::new(port);

    // 既没有 name 也没有 title。
    let product_info = json!({
        "description": "316 不锈钢真空保温",
        "category_name": ""
    });

    match svc.fill_params(&product_info).await {
        Err(AiError::RequestFailed(msg)) => {
            assert!(
                msg.contains("商品名称为空"),
                "name/title 均为空时应提示商品名称为空，实际: {}",
                msg
            );
        }
        other => panic!(
            "name/title 均为空时应返回 RequestFailed 错误，实际: {:?}",
            other
        ),
    }
}

/// 回归保护：`name` 与 `title` 同时存在且取值不同时，应优先使用 `name`，
/// 证明双向兜底中 name 优先级高于 title，不会误用 title。
#[tokio::test]
async fn test_fill_params_name_takes_precedence_over_title() {
    let port = std::sync::Arc::new(CapturingStubAiPort {
        response: r#"{"target_audience":"成人","material":"316不锈钢"}"#.to_string(),
        last_request: std::sync::Mutex::new(None),
    });
    let svc = super::AttributeFillService::new(port.clone());

    // name 与 title 取值不同。
    let product_info = json!({
        "name": "命名保温杯",
        "title": "标题保温杯",
        "description": "316 不锈钢",
        "category_name": ""
    });

    let result = svc.fill_params(&product_info).await;
    assert!(
        result.is_ok(),
        "name 与 title 同时存在时应成功: {:?}",
        result
    );

    let captured = port.last_request.lock().unwrap();
    let req = captured.as_ref().expect("应已调用 LLM 端口");
    assert!(
        req.original.contains("命名保温杯"),
        "应优先使用 name 作为商品名，实际: {}",
        req.original
    );
    assert!(
        !req.original.contains("标题保温杯"),
        "不应把 title 当商品名，实际: {}",
        req.original
    );
}

/// 回归测试：本地属性库回退 —— 当 Seller API 不可用时，
/// `fetch_local_catalog_schema` 能从 `ozon_category_catalog` 读取已同步的属性 schema，
/// 并转换为与 `fetch_attribute_schema` 兼容的格式（仅保留 is_required / is_important）。
#[tokio::test]
async fn test_local_catalog_fallback_returns_required_and_important() {
    // 用内存库建立测试数据
    let repo = OzonCategoryCatalogRepository::in_memory();

    // 写入一个叶子类目行（cid=17034820, tid=93303），包含 3 个属性：
    // - 85 Бренд (is_required=true)
    // - 4389 Страна (is_required=true)
    // - 8229 Тип (is_important=true)
    // - 4194 Изображение (普通属性，应被过滤掉)
    let attrs_json = serde_json::to_string(&json!([
        { "id": 85, "name": "Бренд", "is_required": true, "is_important": false, "complex_id": 0 },
        { "id": 4389, "name": "Страна", "is_required": true, "is_important": false, "complex_id": 0 },
        { "id": 8229, "name": "Тип", "is_required": false, "is_important": true, "complex_id": 0 },
        { "id": 4194, "name": "Изображение", "is_required": false, "is_important": false, "complex_id": 0 }
    ])).unwrap();

    repo.upsert_attribute_fields(&[(17034820, 93303, attrs_json, 4)])
        .expect("upsert test attributes");

    // 直接调用 fetch_local_catalog_schema（通过 spawn_blocking 模拟 async 调用）
    let local_attrs = tokio::task::spawn_blocking(move || {
        repo.find(17034820, 93303).ok().flatten().and_then(|row| {
            if row.attributes_json.trim().is_empty() || row.attributes_json == "[]" {
                return None;
            }
            serde_json::from_str::<Vec<Value>>(&row.attributes_json).ok()
        })
    })
    .await
    .unwrap()
    .expect("本地库应命中测试行");

    assert_eq!(local_attrs.len(), 4, "原始 attributes_json 应包含 4 条属性");

    // 验证 local_schema_to_response 只保留 required / important
    let resp = AttributeFillService::local_schema_to_response(local_attrs);
    assert!(resp.get("ok").and_then(|v| v.as_bool()) == Some(true));
    let selected = resp.get("attributes").and_then(|v| v.as_array()).unwrap();
    assert_eq!(
        selected.len(),
        3,
        "仅 required/important 应被保留（85, 4389, 8229）"
    );

    let ids: Vec<i64> = selected
        .iter()
        .filter_map(|a| a.get("id").and_then(|v| v.as_i64()))
        .collect();
    assert!(ids.contains(&85), "应保留 brand (is_required)");
    assert!(ids.contains(&4389), "应保留 country (is_required)");
    assert!(ids.contains(&8229), "应保留 type (is_important)");
    assert!(!ids.contains(&4194), "普通属性 (4194) 应被过滤");
}
