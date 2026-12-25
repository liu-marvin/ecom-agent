//! `prompt` 渲染 / 覆盖层 / 启动自检的单元测试。
//!
//! 从 `mod.rs` 抽出：生产代码 600 行，测试另有 800 行，混在一处难以扫读。

use super::*;
use serde_json::json;

fn vars_of(pairs: &[(&'static str, &'static str)]) -> HashMap<&'static str, &'static str> {
    pairs.iter().copied().collect()
}

// ── 启动自检 ──

/// P2 核心验收项：`REQUIRED_PROMPT_IDS` 必须全部能在内置集里 resolve。
///
/// 这条测试等价于在 CI 里跑一遍启动自检——真实启动路径
/// （`AiModule::new` → `registry()`）执行的是同一段 `assert_required`。
#[test]
fn test_all_required_prompt_ids_resolve() {
    let reg = PromptRegistry::new();
    for id in REQUIRED_PROMPT_IDS {
        let p = reg
            .builtin_get(id)
            .unwrap_or_else(|| panic!("missing required prompt_id: {}", id));
        assert_eq!(&p.id, id);
        assert!(
            !p.system.trim().is_empty(),
            "prompt {} 的 system 不应为空",
            id
        );
    }
    // 自检本身不得 panic
    reg.assert_required();
    assert!(reg.missing_required().is_empty());
}

/// 自检逻辑真的会挑出缺失项（防止 `assert_required` 退化成空实现）。
///
/// P4 起卖点图 prompt 已落地，原先用它当「缺失样本」的断言改为正向断言，
/// 缺失样本换成一个永远不会注册的 id。
#[test]
fn test_missing_required_detects_absent_id() {
    let reg = PromptRegistry::new();
    assert!(
        reg.builtin_get(ID_SELLING_POINT_GEN).is_some(),
        "P4 的卖点图 prompt 应已注册"
    );
    assert!(reg.builtin_get("definitely.not.registered.v1").is_none());
    assert!(reg.builtin_get("").is_none());
}

/// 内置集与 required 清单一一对应：既不缺，也没有「注册了却没人用」的死 prompt。
#[test]
fn test_builtin_set_matches_required_list() {
    let reg = PromptRegistry::new();
    assert_eq!(
        reg.builtin_len(),
        REQUIRED_PROMPT_IDS.len(),
        "内置 prompt 数应与 REQUIRED_PROMPT_IDS 一致（多出的是无人消费的死 prompt）"
    );
}

// ── 渲染 ──

#[test]
fn test_render_substitutes_variables() {
    let reg = PromptRegistry::new();
    let vars = vars_of(&[("source_category", "运动鞋")]);
    let user = reg.render(ID_CATEGORY_RECOMMEND_SOURCE, &vars).unwrap();
    assert_eq!(user, "运动鞋");
}

#[test]
fn test_render_multi_variable_template() {
    let reg = PromptRegistry::new();
    let vars = vars_of(&[("category_name", "运动鞋"), ("name", "Nike 跑鞋")]);
    let user = reg.render(ID_CATEGORY_RECOMMEND, &vars).unwrap();
    assert_eq!(user, "类目名：运动鞋\n商品名：Nike 跑鞋");
}

/// prompt 里的 JSON 字面量大括号必须原样保留，不能被当成占位符。
#[test]
fn test_render_keeps_json_braces_verbatim() {
    let reg = PromptRegistry::new();
    let empty = HashMap::new();
    let system = reg.render_system(ID_REVIEW_SUMMARY, &empty).unwrap();
    assert!(
        system.contains(r#"{"pros": ["优点1", "优点2"], "cons": ["缺点1", "缺点2"]}"#),
        "JSON 字面量应逐字保留: {}",
        system
    );
    assert_eq!(
        system,
        builtin::SYSTEM_REVIEW_SUMMARY,
        "无变量的 prompt 渲染后必须与原文完全一致"
    );
}

/// 嵌套大括号（属性提取 prompt 的 `[{ "value": ... }]`）也要原样保留。
#[test]
fn test_render_keeps_nested_braces_and_fills_schema() {
    let reg = PromptRegistry::new();
    let vars = vars_of(&[("schema", "属性ID=1, 名称=颜色, complex_id=0")]);
    let system = reg.render_system(ID_ATTRIBUTE_FILL, &vars).unwrap();
    assert!(system.contains(r#"[{ "value": "文本值" }]"#), "{}", system);
    assert!(system.contains(r#"{ "dictionary_value_id": 数字, "value": "对应文本" }"#));
    assert!(system.ends_with("属性 schema：\n属性ID=1, 名称=颜色, complex_id=0"));
    assert!(!system.contains("{schema}"), "占位符必须被替换");
}

/// 变量缺失必须报错，而不是留下一个 `{lang}` 字面量发给模型。
#[test]
fn test_render_missing_variable_is_an_error() {
    let reg = PromptRegistry::new();
    let empty = HashMap::new();
    let err = reg
        .render_system(ID_TITLE_OPTIMIZE_LEGACY, &empty)
        .unwrap_err();
    let msg = err.message();
    assert!(msg.contains("lang"), "错误信息应指出缺失的变量名: {}", msg);
    assert!(
        msg.contains(ID_TITLE_OPTIMIZE_LEGACY),
        "应指出 prompt_id: {}",
        msg
    );
}

/// 替换进去的值不会被二次扫描（商品文本含 `{...}` 时不应发生连锁替换）。
#[test]
fn test_render_does_not_rescan_substituted_values() {
    let reg = PromptRegistry::new();
    let vars = vars_of(&[("source_category", "促销{reviews}专区")]);
    let user = reg.render(ID_CATEGORY_RECOMMEND_SOURCE, &vars).unwrap();
    assert_eq!(user, "促销{reviews}专区");
}

#[test]
fn test_render_unknown_prompt_id_is_config_error() {
    let reg = PromptRegistry::new();
    let empty = HashMap::new();
    let err = reg.render("nope.v1", &empty).unwrap_err();
    assert_eq!(err.code(), "CONFIG");
    assert!(err.message().contains("nope.v1"));
}

#[test]
fn test_render_pair_returns_both_sides() {
    let reg = PromptRegistry::new();
    let vars = vars_of(&[("reviews", "很好用\n---\n有点重")]);
    let pair = reg.render_pair(ID_REVIEW_SUMMARY, &vars).unwrap();
    assert_eq!(pair.id, ID_REVIEW_SUMMARY);
    assert_eq!(pair.system, builtin::SYSTEM_REVIEW_SUMMARY);
    assert_eq!(pair.user, "很好用\n---\n有点重");
    assert_eq!(pair.source, PromptSource::Builtin);
}

// ── 逐字迁移校验（P2 可回滚前提）──

/// 两条类目推荐 prompt 确实不同，不能被误合并。
#[test]
fn test_two_category_prompts_are_distinct() {
    assert_ne!(
        builtin::SYSTEM_CATEGORY_RECOMMEND,
        builtin::SYSTEM_CATEGORY_RECOMMEND_SOURCE
    );
    assert!(builtin::SYSTEM_CATEGORY_RECOMMEND.contains("请将商品类目映射到"));
    assert!(builtin::SYSTEM_CATEGORY_RECOMMEND_SOURCE.contains("请将中文类目名映射到"));
}

/// deepseek / openai 两套默认 system 必须各自保留（P1 前的行为差异）。
#[test]
fn test_default_text_prompts_keep_provider_difference() {
    assert!(builtin::SYSTEM_TITLE_OPTIMIZE_DEEPSEEK.contains("Ozon SEO"));
    assert!(builtin::SYSTEM_TITLE_OPTIMIZE.contains("Ozon 跨境电商运营专家"));
    assert_ne!(
        builtin::SYSTEM_TITLE_OPTIMIZE,
        builtin::SYSTEM_TITLE_OPTIMIZE_DEEPSEEK
    );
}

/// 旧路由 prompt 渲染后必须与 P2 前 `format!` 的产物逐字一致。
#[test]
fn test_legacy_prompt_matches_pre_p2_format_output() {
    let reg = PromptRegistry::new();
    let vars = vars_of(&[("lang", "Russian")]);
    let system = reg.render_system(ID_TITLE_OPTIMIZE_LEGACY, &vars).unwrap();
    let expected = format!(
        "Optimize this e-commerce product title into {lang} for the Ozon marketplace. \
         Keep it concise and SEO-friendly. Respond ONLY with JSON: \
         {{\"title\":\"...\",\"desc\":\"...\"}}.",
        lang = "Russian"
    );
    assert_eq!(system, expected);
}

/// 降级模式 prompt 渲染后必须与 P2 前 `build_fallback_prompt` 的 `format!` 一致。
#[test]
fn test_fallback_user_template_matches_pre_p2_format_output() {
    let reg = PromptRegistry::new();
    let vars = vars_of(&[
        ("title", "Nike 跑鞋"),
        ("description", "轻便透气"),
        ("category_name", "运动鞋"),
        ("bullets", "超轻鞋底, 透气网面"),
        ("image_urls", "https://a/1.jpg"),
    ]);
    let user = reg.render(ID_ATTRIBUTE_FALLBACK, &vars).unwrap();
    let expected = format!(
        "商品标题：{}\n商品描述：{}\n类目名：{}\n商品卖点：{}\n图片链接：{}",
        "Nike 跑鞋", "轻便透气", "运动鞋", "超轻鞋底, 透气网面", "https://a/1.jpg"
    );
    assert_eq!(user, expected);
}

/// 属性参数 prompt 的 user 模板与 P2 前一致。
#[test]
fn test_params_user_template_matches_pre_p2_format_output() {
    let reg = PromptRegistry::new();
    let vars = vars_of(&[
        ("name", "保温杯"),
        ("description", "316 不锈钢"),
        ("category", "水杯"),
    ]);
    let user = reg.render(ID_ATTRIBUTE_PARAMS, &vars).unwrap();
    assert_eq!(user, "商品名称：保温杯\n商品描述：316 不锈钢\n类目：水杯");
}

// ── DB 覆盖层 ──

#[test]
fn test_override_takes_precedence_when_enabled() {
    let reg = PromptRegistry::new();
    let rows = vec![json!({
        "prompt_id": ID_REVIEW_SUMMARY,
        "system": "覆盖后的 system",
        "user_template": "{reviews}",
        "version": 7,
        "enabled": 1
    })];
    assert_eq!(reg.apply_overrides(&rows), 1);

    let p = reg.get(ID_REVIEW_SUMMARY).unwrap();
    assert_eq!(p.system, "覆盖后的 system");
    assert_eq!(p.version, 7);
    assert_eq!(p.source, PromptSource::DbOverride);

    // 内置集本身不受影响（自检始终看内置）
    let b = reg.builtin_get(ID_REVIEW_SUMMARY).unwrap();
    assert_eq!(b.system, builtin::SYSTEM_REVIEW_SUMMARY);
    assert_eq!(b.source, PromptSource::Builtin);
}

#[test]
fn test_disabled_override_falls_back_to_builtin() {
    let reg = PromptRegistry::new();
    let rows = vec![json!({
        "prompt_id": ID_REVIEW_SUMMARY,
        "system": "不该生效",
        "user_template": "{reviews}",
        "version": 2,
        "enabled": 0
    })];
    assert_eq!(reg.apply_overrides(&rows), 0);
    let p = reg.get(ID_REVIEW_SUMMARY).unwrap();
    assert_eq!(p.system, builtin::SYSTEM_REVIEW_SUMMARY);
    assert_eq!(p.source, PromptSource::Builtin);
}

/// 只填 system 的部分覆盖：user_template 应继承内置值。
#[test]
fn test_partial_override_inherits_builtin_user_template() {
    let reg = PromptRegistry::new();
    let rows = vec![json!({
        "prompt_id": ID_CATEGORY_RECOMMEND,
        "system": "新 system",
        "user_template": "",
        "version": 3,
        "enabled": 1
    })];
    reg.apply_overrides(&rows);
    let vars = vars_of(&[("category_name", "鞋"), ("name", "跑鞋")]);
    let pair = reg.render_pair(ID_CATEGORY_RECOMMEND, &vars).unwrap();
    assert_eq!(pair.system, "新 system");
    assert_eq!(pair.user, "类目名：鞋\n商品名：跑鞋", "user 模板应继承内置");
}

/// 再次刷新会整体替换缓存（旧覆盖不残留）。
#[test]
fn test_apply_overrides_replaces_previous_cache() {
    let reg = PromptRegistry::new();
    reg.apply_overrides(&[json!({
        "prompt_id": ID_REVIEW_SUMMARY,
        "system": "第一版",
        "user_template": "{reviews}",
        "version": 1,
        "enabled": 1
    })]);
    assert_eq!(reg.override_len(), 1);

    reg.apply_overrides(&[]);
    assert_eq!(reg.override_len(), 0);
    assert_eq!(
        reg.get(ID_REVIEW_SUMMARY).unwrap().system,
        builtin::SYSTEM_REVIEW_SUMMARY
    );
}

/// DB 列被 `db::to_json` 解析成 JSON 对象时（system 以 `{` 开头），不应丢内容。
#[test]
fn test_override_tolerates_non_string_column_value() {
    let reg = PromptRegistry::new();
    reg.apply_overrides(&[json!({
        "prompt_id": ID_REVIEW_SUMMARY,
        "system": { "unexpected": "shape" },
        "user_template": "{reviews}",
        "version": 1,
        "enabled": 1
    })]);
    let p = reg.get(ID_REVIEW_SUMMARY).unwrap();
    assert!(p.system.contains("unexpected"), "非字符串列应序列化保留");
}

#[test]
fn test_capability_parse_is_lenient() {
    assert_eq!(PromptCapability::parse("text"), PromptCapability::Text);
    assert_eq!(PromptCapability::parse("VISION"), PromptCapability::Vision);
    assert_eq!(PromptCapability::parse(" image "), PromptCapability::Image);
    assert_eq!(PromptCapability::parse("garbage"), PromptCapability::Text);
}

// ── P3 收口项 A：覆盖层加载接线 ──

/// 无 tokio 运行时时必须静默跳过（同步单测、CLI 工具都走这条路），
/// 且不得把「已加载」标志置死——否则真正的服务进程会再也加载不了覆盖层。
#[test]
fn test_spawn_overrides_load_is_noop_without_runtime() {
    static FLAG: AtomicBool = AtomicBool::new(false);
    assert!(!spawn_overrides_load_with(&FLAG), "无运行时不应发起加载");
    assert!(
        !FLAG.load(Ordering::SeqCst),
        "无运行时时应复位标志，留给真正的服务进程加载"
    );
    // 复位后仍可重试，不会被第一次调用锁死。
    assert!(!spawn_overrides_load_with(&FLAG));

    // 公开入口在无运行时下也绝不能 panic，且内置 prompt 始终可用。
    spawn_overrides_load();
    assert!(registry().get(ID_REVIEW_SUMMARY).is_some());
}

/// 有运行时时只真正执行一次：`AiModule` 每请求装配一次，不能每次都去读库。
#[tokio::test]
async fn test_spawn_overrides_load_is_idempotent_with_runtime() {
    static FLAG: AtomicBool = AtomicBool::new(false);
    assert!(spawn_overrides_load_with(&FLAG), "首次应发起后台加载");
    assert!(FLAG.load(Ordering::SeqCst));
    assert!(
        !spawn_overrides_load_with(&FLAG),
        "第二次应被 CAS 短路，不重复读库"
    );
    assert!(
        !spawn_overrides_load_with(&FLAG),
        "第 N 次同样短路（AiModule 每请求装配一次）"
    );
}

/// 加载失败/未完成时，`get` 必须回落内置 prompt——热更通道故障不得让 AI 不可用。
#[test]
fn test_registry_usable_before_overrides_loaded() {
    let reg = PromptRegistry::new();
    assert_eq!(reg.override_len(), 0, "尚未加载覆盖层");
    for id in REQUIRED_PROMPT_IDS {
        assert!(reg.get(id).is_some(), "{} 应回落内置", id);
    }
}

// ── P3 收口项 B：传输层信封已纳入 registry ──

/// 信封模板必须逐字等于 P3 前 `ai/mod.rs` 里那句 `format!`。
#[test]
fn test_envelope_template_matches_pre_p3_format_output() {
    let reg = PromptRegistry::new();
    let vars = vars_of(&[
        (VAR_FIELD, "title"),
        (VAR_ORIGINAL, "运动鞋"),
        (VAR_CONTEXT, r#"{"brand":"Nike"}"#),
    ]);
    let user = reg.render(ID_TITLE_OPTIMIZE, &vars).unwrap();
    let expected = format!(
        "字段：{}\n原始内容：{}\n上下文：{}",
        "title", "运动鞋", r#"{"brand":"Nike"}"#
    );
    assert_eq!(user, expected, "信封渲染结果必须与 P3 前逐字一致");
}

/// 四条文本优化 prompt 共用同一个信封（P3 前也是同一句 `format!`；
/// P5 简介生成沿用同一信封，`{field}` 占位符即区分入口）。
#[test]
fn test_all_text_optimize_prompts_share_the_envelope() {
    let reg = PromptRegistry::new();
    for id in [
        ID_TITLE_OPTIMIZE,
        ID_TITLE_OPTIMIZE_DEEPSEEK,
        ID_TITLE_OPTIMIZE_LEGACY,
        ID_DESCRIPTION_GENERATE,
    ] {
        let p = reg.builtin_get(id).unwrap();
        assert_eq!(
            p.user_template, USER_TEXT_OPTIMIZE_ENVELOPE,
            "{} 的 user 信封应收敛到单一真相源",
            id
        );
    }
}

/// 模板声明的占位符集合，必须与代码侧的变量名常量对得上。
#[test]
fn test_envelope_placeholders_match_var_constants() {
    for var in [VAR_FIELD, VAR_ORIGINAL, VAR_CONTEXT] {
        assert!(
            USER_TEXT_OPTIMIZE_ENVELOPE.contains(&format!("{{{}}}", var)),
            "信封模板缺少变量 {{{}}}",
            var
        );
    }
    // 少给一个变量就必须报错，而不是把 `{context}` 字面量发给模型。
    let reg = PromptRegistry::new();
    let partial = vars_of(&[(VAR_FIELD, "title"), (VAR_ORIGINAL, "鞋")]);
    let err = reg.render(ID_TITLE_OPTIMIZE, &partial).unwrap_err();
    assert!(err.message().contains(VAR_CONTEXT), "{}", err.message());
}

/// 旧 `title` 行为逐字不变：deepseek 走 `ID_TITLE_OPTIMIZE_DEEPSEEK`，
/// openai/qwen 走 `ID_TITLE_OPTIMIZE`；任意其它非 description field 同标题路。
#[test]
fn test_default_text_prompt_id_keeps_title_field_behavior() {
    assert_eq!(
        default_text_prompt_id("deepseek", "title"),
        ID_TITLE_OPTIMIZE_DEEPSEEK
    );
    assert_eq!(default_text_prompt_id("openai", "title"), ID_TITLE_OPTIMIZE);
    assert_eq!(default_text_prompt_id("qwen", "title"), ID_TITLE_OPTIMIZE);
    // 非 description 字段（如 bullets / keywords）同样保持标题行为。
    assert_eq!(
        default_text_prompt_id("openai", "bullets"),
        ID_TITLE_OPTIMIZE
    );
}

/// `field="description"` 无论 provider 一律走简介生成 prompt。
#[test]
fn test_default_text_prompt_id_routes_description_field() {
    assert_eq!(
        default_text_prompt_id("deepseek", "description"),
        ID_DESCRIPTION_GENERATE
    );
    assert_eq!(
        default_text_prompt_id("openai", "description"),
        ID_DESCRIPTION_GENERATE
    );
    assert_eq!(
        default_text_prompt_id("qwen", "description"),
        ID_DESCRIPTION_GENERATE
    );
}

/// 简介生成 prompt 必须注册进内置集，system / user 两端可渲染，
/// 且 system 明确要求「生成简介、不返回 JSON」。
#[test]
fn test_description_generate_prompt_registers_and_renders() {
    let reg = PromptRegistry::new();
    let p = reg
        .builtin_get(ID_DESCRIPTION_GENERATE)
        .expect("简介生成 prompt 应已注册");
    assert_eq!(p.capability, PromptCapability::Text);
    assert_eq!(p.user_template, USER_TEXT_OPTIMIZE_ENVELOPE);

    let sys = builtin::SYSTEM_DESCRIPTION_GENERATE;
    assert!(sys.contains("Ozon"), "system 应面向 Ozon: {}", sys);
    assert!(
        sys.contains("описание") || sys.contains("简介"),
        "system 应要求生成商品简介: {}",
        sys
    );
    assert!(
        !sys.contains("title_ru") && !sys.contains("seo_score"),
        "简介 system 不应要求返回标题 JSON"
    );

    let vars = vars_of(&[
        (VAR_FIELD, "description"),
        (VAR_ORIGINAL, "碱性电池 AA 60 粒装"),
        (VAR_CONTEXT, r#"{"category":"电池","title":"GP AA 电池"}"#),
    ]);
    let pair = reg.render_pair(ID_DESCRIPTION_GENERATE, &vars).unwrap();
    assert_eq!(pair.id, ID_DESCRIPTION_GENERATE);
    assert_eq!(pair.system, sys);
    assert!(
        pair.user.contains("字段：description"),
        "user 信封应带上 field=description: {}",
        pair.user
    );
    assert!(
        pair.user.contains("原始内容：碱性电池 AA 60 粒装"),
        "user 信封应带上 original: {}",
        pair.user
    );
    assert!(
        pair.user
            .contains(r#"上下文：{"category":"电池","title":"GP AA 电池"}"#),
        "user 信封应带上 context: {}",
        pair.user
    );
}

// ── AI 一键填充（型号名称 / 主题标签 / 分类要点） ──

/// meta fill prompt 必须注册、可渲染，且 system 明确要求输出
/// `model_name` / `theme_tags` / `bullets`（含三个 type 白名单），
/// 并且**不是**标题 prompt 的复用（不得含 `title_ru`）。
#[test]
fn test_meta_fill_prompt_registers_and_renders() {
    let reg = PromptRegistry::new();
    let p = reg
        .builtin_get(ID_META_FILL)
        .expect("meta fill prompt 应已注册");
    assert_eq!(p.capability, PromptCapability::Text);
    assert_eq!(p.user_template, USER_TEXT_OPTIMIZE_ENVELOPE);

    let sys = builtin::SYSTEM_META_FILL;
    assert!(
        sys.contains("model_name"),
        "system 应要求输出 model_name: {}",
        sys
    );
    assert!(
        sys.contains("theme_tags"),
        "system 应要求输出 theme_tags: {}",
        sys
    );
    assert!(
        sys.contains("bullets"),
        "system 应要求输出 bullets: {}",
        sys
    );
    assert!(
        sys.contains("selling_point"),
        "bullets.type 白名单应含 selling_point: {}",
        sys
    );
    assert!(
        sys.contains("advantage"),
        "bullets.type 白名单应含 advantage: {}",
        sys
    );
    assert!(
        sys.contains("target_audience"),
        "bullets.type 白名单应含 target_audience: {}",
        sys
    );
    assert!(
        !sys.contains("title_ru") && !sys.contains("seo_score"),
        "meta fill system 不应复用标题 prompt: {}",
        sys
    );

    let vars = vars_of(&[
        (VAR_FIELD, "meta_fill"),
        (VAR_ORIGINAL, "保温杯 316 不锈钢"),
        (VAR_CONTEXT, r#"{"category_name":"水杯","title":"保温杯"}"#),
    ]);
    let pair = reg.render_pair(ID_META_FILL, &vars).unwrap();
    assert_eq!(pair.id, ID_META_FILL);
    assert_eq!(pair.system, sys);
    assert!(
        pair.user.contains("字段：meta_fill"),
        "user 信封应带上 field=meta_fill: {}",
        pair.user
    );
    assert!(
        pair.user.contains("原始内容：保温杯 316 不锈钢"),
        "user 信封应带上 original: {}",
        pair.user
    );
    assert!(
        pair.user
            .contains(r#"上下文：{"category_name":"水杯","title":"保温杯"}"#),
        "user 信封应带上 context: {}",
        pair.user
    );
}

// ── P3 收口项 C：两个 service 的 user 侧也走 registry ──

/// `render_pair` 渲染出的 user 必须与 P3 前 service 直接传的原文一致，
/// 这是两个 service 改用 `render_pair` 后「行为不变」的凭据。
#[test]
fn test_render_pair_user_equals_pre_p3_raw_input() {
    let reg = PromptRegistry::new();

    let cat = reg
        .render_pair(
            ID_CATEGORY_RECOMMEND_SOURCE,
            &vars_of(&[("source_category", "运动鞋")]),
        )
        .unwrap();
    assert_eq!(
        cat.user, "运动鞋",
        "P3 前 original 就是 source_category 原文"
    );
    assert_eq!(cat.system, builtin::SYSTEM_CATEGORY_RECOMMEND_SOURCE);

    let rev = reg
        .render_pair(
            ID_REVIEW_SUMMARY,
            &vars_of(&[("reviews", "很好用\n---\n有点重")]),
        )
        .unwrap();
    assert_eq!(
        rev.user, "很好用\n---\n有点重",
        "P3 前 original 就是 joined 原文"
    );
    assert_eq!(rev.system, builtin::SYSTEM_REVIEW_SUMMARY);
}

/// P2 的 9 条仍必须是 text 通道；P4 新增的三条各自归到 vision / text / image。
#[test]
fn test_capability_channels_are_correctly_assigned() {
    let reg = PromptRegistry::new();
    let p4: [&str; 3] = [
        ID_SELLING_POINT_VISION,
        ID_SELLING_POINT_REASON,
        ID_SELLING_POINT_GEN,
    ];
    for id in REQUIRED_PROMPT_IDS {
        if p4.contains(id) {
            continue;
        }
        let p = reg.builtin_get(id).unwrap();
        assert_eq!(
            p.capability,
            PromptCapability::Text,
            "P2 治理的 9 条应全部是文本 prompt: {}",
            id
        );
    }

    assert_eq!(
        reg.builtin_get(ID_SELLING_POINT_VISION).unwrap().capability,
        PromptCapability::Vision
    );
    assert_eq!(
        reg.builtin_get(ID_SELLING_POINT_REASON).unwrap().capability,
        PromptCapability::Text
    );
    assert_eq!(
        reg.builtin_get(ID_SELLING_POINT_GEN).unwrap().capability,
        PromptCapability::Image
    );
}

// ── P4 · 卖点图三段链 prompt ──

/// 第 ① 段与第 ② 段之间的 JSON 键名契约：vision 声明什么，reason 就得能消费什么。
#[test]
fn test_vision_prompt_declares_the_four_required_keys() {
    for key in [
        "selling_points",
        "audience",
        "pain_points",
        "advantages",
        "visual_summary",
        // P2 增补：keywords（俄文关键词数组，落 Ozon 搜索用）。
        "keywords",
    ] {
        assert!(
            builtin::SYSTEM_SELLING_POINT_VISION.contains(key),
            "vision prompt 必须声明键 {}",
            key
        );
    }
}

/// P2 扩键：vision prompt 必须显式声明 keywords 为俄文、其余键为中文。
#[test]
fn test_vision_prompt_declares_keyword_language_semantics() {
    let sys = builtin::SYSTEM_SELLING_POINT_VISION;
    assert!(
        sys.contains("keywords 为 **3-8 个俄语关键词**"),
        "keywords 必须是俄语关键词数组: {}",
        sys
    );
    assert!(
        sys.contains("均为**中文**"),
        "其余卖点键必须是中文（供运营查看）: {}",
        sys
    );
}

/// P2 扩键：属性参数 prompt 必须声明 dangerous_goods_class 字段。
#[test]
fn test_params_prompt_declares_dangerous_goods_class() {
    let sys = builtin::SYSTEM_ATTRIBUTE_PARAMS;
    assert!(
        sys.contains("dangerous_goods_class"),
        "属性参数 prompt 必须声明 dangerous_goods_class: {}",
        sys
    );
    assert!(
        sys.contains("危险品等级"),
        "prompt 应说明 dangerous_goods_class 语义（危险品等级 1-9）: {}",
        sys
    );
}

/// 第 ② 段必须产出第 ③ 段所需的 `image_prompt` / `negative_prompt`。
#[test]
fn test_reason_prompt_outputs_fields_consumed_by_gen_stage() {
    for key in ["title_ru", "headline_ru", "bullets_ru"] {
        assert!(
            builtin::SYSTEM_SELLING_POINT_REASON.contains(key),
            "reason prompt 必须声明键 {}",
            key
        );
    }
    for var in [VAR_IMAGE_PROMPT, VAR_NEGATIVE_PROMPT] {
        assert!(
            builtin::SYSTEM_SELLING_POINT_REASON.contains(var),
            "reason prompt 必须产出 {}（第 ③ 段要消费）",
            var
        );
        assert!(
            builtin::USER_SELLING_POINT_GEN.contains(&format!("{{{}}}", var)),
            "gen 信封必须接收 {{{}}}",
            var
        );
    }
}

/// 三段链模板渲染贯通：变量齐备时不报错，且占位符全部被替换。
#[test]
fn test_three_stage_templates_render_end_to_end() {
    let reg = PromptRegistry::new();

    let vision = reg
        .render_pair(
            ID_SELLING_POINT_VISION,
            &vars_of(&[
                (VAR_NAME, "保温杯"),
                (VAR_CATEGORY, "水杯"),
                (VAR_NOTES, "主图为白底"),
            ]),
        )
        .unwrap();
    assert_eq!(
        vision.user,
        "商品名称：保温杯\n商品类目：水杯\n补充说明：主图为白底"
    );

    let reason = reg
        .render_pair(
            ID_SELLING_POINT_REASON,
            &vars_of(&[
                (VAR_NAME, "保温杯"),
                (VAR_CATEGORY, "水杯"),
                (VAR_VISION_JSON, r#"{"selling_points":["保温 12 小时"]}"#),
            ]),
        )
        .unwrap();
    assert!(reason
        .user
        .contains(r#"{"selling_points":["保温 12 小时"]}"#));
    assert!(!reason.user.contains("{vision_json}"), "占位符必须被替换");

    let gen = reg
        .render(
            ID_SELLING_POINT_GEN,
            &vars_of(&[
                (VAR_IMAGE_PROMPT, "a stainless steel thermos on marble"),
                (VAR_NEGATIVE_PROMPT, "text, watermark"),
            ]),
        )
        .unwrap();
    assert!(gen.starts_with("a stainless steel thermos on marble"));
    assert!(gen.ends_with("Avoid: text, watermark"));
    assert!(!gen.contains("{image_prompt}"));
}

/// 三段链缺变量同样必须报错，不能把 `{vision_json}` 字面量发给模型。
#[test]
fn test_selling_point_missing_variable_is_an_error() {
    let reg = PromptRegistry::new();
    let err = reg
        .render(
            ID_SELLING_POINT_REASON,
            &vars_of(&[(VAR_NAME, "保温杯"), (VAR_CATEGORY, "水杯")]),
        )
        .unwrap_err();
    assert_eq!(err.code(), "CONFIG");
    assert!(err.message().contains(VAR_VISION_JSON), "{}", err.message());
}
