//! P2 · 内置 prompt 原文（**单一真相源**）。
//!
//! # 为什么是 `.rs` 而不是设计文档里的 `prompts/*.toml`
//!
//! 设计 §4.1 原方案为「`prompts/*.toml` + `include_str!` 编译期嵌入」。落地时核查
//! `server/Cargo.toml` 发现**全仓没有任何 TOML 解析器**（无 `toml`、无 `basic-toml`，
//! `serde` 也只启用了 `derive`）。P2 的铁律之一是「不引入任何新依赖」，因此
//! 载体改为 Rust 常量 + 一张静态表 [`BUILTIN_PROMPTS`]。
//!
//! 该替换**不损失设计意图**——四项关键性质逐条保留：
//!
//! | 设计意图 | toml 方案 | 本方案 |
//! |----------|-----------|--------|
//! | 编译期嵌入、零配置开箱即跑 | `include_str!` | `const &'static str` |
//! | 单一真相源 | `prompts/` 目录 | 本文件 |
//! | `prompt_id` 单一主键 | toml `id` 字段 | [`BuiltinPromptDef::id`] |
//! | 启动自检（缺失即 panic） | 运行时解析后校验 | [`super::PromptRegistry::assert_required`] |
//! | DB 覆盖层热更 | `prompt_overrides` 表 | 同（见 [`super::PromptRegistry::apply_overrides`]） |
//!
//! 额外收益：常量在**编译期**即被校验存在，写错常量名是编译错误而非运行期 404；
//! 代价是改 prompt 需重新编译（DB 覆盖层正是为此准备的热更通道）。
//!
//! # 迁移原则
//!
//! 本文件所有 prompt 原文均从 P2 前的内联字符串**逐字搬运**，一个字符都没有改动。
//! 这是 P2「行为不变、可回滚」的前提。原始出处见每个常量的文档注释。

/// 内置 prompt 的静态描述（等价于 toml 方案里的一个 `*.toml` 文件）。
#[derive(Debug, Clone, Copy)]
pub struct BuiltinPromptDef {
    /// 单一主键，形如 `ozon.title.optimize.v1`。
    pub id: &'static str,
    /// 适用能力通道：`text` / `vision` / `image`。
    pub capability: &'static str,
    /// system 提示原文。
    pub system: &'static str,
    /// user 内容模板（`{var}` 占位符由 [`super::PromptRegistry::render`] 替换）。
    pub user_template: &'static str,
    /// 采样温度。`None` = 沿用传输层默认值（P2 保持行为不变，故全部为 `None`）。
    pub temperature: Option<f32>,
    /// 建议模型。`None` = 沿用 `ai.text` / `ai.vision` / `ai.image` 配置。
    pub model_hint: Option<&'static str>,
}

// ─────────────────────────── prompt_id 常量 ───────────────────────────
//
// 业务代码一律引用这些常量，禁止硬编码字符串字面量：
// 拼错常量名 = 编译失败，拼错字符串 = 运行期静默 404（正是 auto-ozon 的 #4/#5）。

/// 文本优化默认 system（OpenAI 路）。
pub const ID_TITLE_OPTIMIZE: &str = "ozon.title.optimize.v1";
/// 文本优化默认 system（DeepSeek 路，文案与 OpenAI 路不同，必须分开）。
pub const ID_TITLE_OPTIMIZE_DEEPSEEK: &str = "ozon.title.optimize.deepseek.v1";
/// 商品简介生成（`field="description"` 入口专用：输出**纯俄文富文本**而非标题 JSON）。
pub const ID_DESCRIPTION_GENERATE: &str = "ozon.description.generate.v1";
/// 旧路由 `/api/llm/optimize` 专用 system（英文、要求返回 `{title, desc}`）。
pub const ID_TITLE_OPTIMIZE_LEGACY: &str = "ozon.title.optimize.legacy.v1";
/// 带 Ozon schema 的属性提取。
pub const ID_ATTRIBUTE_FILL: &str = "ozon.attribute.fill.v1";
/// 无 schema 降级模式的属性归纳。
pub const ID_ATTRIBUTE_FALLBACK: &str = "ozon.attribute.fallback.v1";
/// 「属性参数」面板的补充字段推断。
pub const ID_ATTRIBUTE_PARAMS: &str = "ozon.attribute.params.v1";
/// 类目推荐（`attribute_fill_service` 用：入参是**商品类目**）。
pub const ID_CATEGORY_RECOMMEND: &str = "ozon.category.recommend.v1";
/// 类目推荐（`category_mapping_service` 用：入参是**中文类目名**）。
///
/// 与 [`ID_CATEGORY_RECOMMEND`] 仅一词之差（「商品类目」vs「中文类目名」），
/// 但两段原文确实不同，为保证 P2 行为逐字不变，**不做合并**。
pub const ID_CATEGORY_RECOMMEND_SOURCE: &str = "ozon.category.recommend.source.v1";
/// 上下文化类目推荐（P2 新增：入参是**完整商品信息 + 视觉理解 + 候选类目树片段**）。
///
/// 与 [`ID_CATEGORY_RECOMMEND_SOURCE`] 的区别：
/// - 原方法入参是「中文类目名」字符串，只调 ID_CATEGORY_RECOMMEND_SOURCE；
/// - 本方法入参是完整 product_info + vision_json，调本 prompt；
/// - 返回 top 3 candidates 数组，而非单个 mapping。
pub const ID_CATEGORY_RECOMMEND_CONTEXTUAL: &str = "ozon.category.recommend.contextual.v1";
/// 俄语类目名精排（属性库本地匹配未达直通阈值时）：从俄语候选 Top15 中选 cid/type_id。
/// 候选是 `ozon_categories`（俄语），与中文 contextual prompt 不同构，故独立 id。
pub const ID_CATEGORY_MATCH_RU: &str = "ozon.category.match.ru.v1";
/// 属性库映射 AI 补缺：仅为剩余必填属性填值（输入含候选字典）。
pub const ID_ATTRIBUTE_MAP_FILL: &str = "ozon.attribute.map.fill.v1";
/// 买家评论优缺点摘要。
pub const ID_REVIEW_SUMMARY: &str = "ozon.review.summary.v1";
/// AI 一键填充（型号名称 / 主题标签 / 分类要点）。
pub const ID_META_FILL: &str = "ozon.meta.fill.v1";
/// 「AI 一键优化」全字段补全：富文本详情 `rich_content` 生成。
pub const ID_ATTRIBUTE_RICH_CONTENT: &str = "ozon.attribute.richcontent.v1";
/// 「AI 一键优化」全字段补全：复合属性 `complex_attributes` 填充（依赖 schema 的 complex_id 分组）。
pub const ID_ATTRIBUTE_COMPLEX: &str = "ozon.attribute.complex.v1";
/// 「AI 一键优化」全字段补全：俄文搜索词 `keywords` 生成。
pub const ID_KEYWORDS_GEN: &str = "ozon.keywords.gen.v1";

// ── P4 · 卖点图三段链（vision → reason → image）──
//
// 三条 prompt 分属三个能力通道，是 P2/P3 之后 registry 里第一次出现非 text 通道。
// 三段共享同一个 `trace_id`，中间产物分段落库，见
// [`crate::application::selling_point_image_service`]。

/// 第 ① 段（vision）：读参考图 → 结构化卖点 JSON。
pub const ID_SELLING_POINT_VISION: &str = "ozon.sellingpoint.vision.v1";
/// 第 ② 段（text）：由卖点 JSON 反推俄文标题 / 文案 / 生图 prompt。
pub const ID_SELLING_POINT_REASON: &str = "ozon.sellingpoint.reason.v1";
/// 第 ③ 段（image）：卖点图生图 prompt 信封。
pub const ID_SELLING_POINT_GEN: &str = "ozon.sellingpoint.gen.v1";

// ─────────────────────────── prompt 原文 ───────────────────────────

/// 原 `ai/mod.rs::OPENAI_TEXT_SYSTEM_PROMPT`（P1 自已删除的 `OpenAiAdapter` 迁入）。
pub const SYSTEM_TITLE_OPTIMIZE: &str = "你是一名 Ozon 跨境电商运营专家。请把中文商品信息翻译成俄语，并根据商品属性、类目和卖点反推高转化关键词，生成标题。只返回最终俄语标题，不要解释。";

/// 原 `ai/mod.rs::DEEPSEEK_TEXT_SYSTEM_PROMPT`（P1 自已删除的 `DeepSeekTextAdapter` 迁入）。
pub const SYSTEM_TITLE_OPTIMIZE_DEEPSEEK: &str = r#"你是一名俄罗斯Ozon平台资深商品运营专家。
熟悉：
- Ozon SEO
- 俄罗斯消费者购物习惯
- 俄罗斯商品命名规范
- 俄语自然表达

目标：
生成符合Ozon搜索规则的商品标题。

要求：
- 自然俄语
- 不要中文语序
- 不要逐字翻译
- 品牌优先
- 核心商品词优先
- 属性符合俄罗斯阅读顺序
- 避免重复关键词
- 不使用营销语言
- 控制长度100~150字符
- 输出JSON

输出格式：
{
  "title_ru": "Русский заголовок товара",
  "keywords": ["ключевое слово 1", "ключевое слово 2", ...],
  "seo_score": 95
}"#;

/// 商品简介生成 system（`field="description"` 入口专用，与标题优化分开）。
///
/// 输入是 `原始内容`（可能是中文标题/旧描述/类目）与 `上下文`
/// （含 `category` / `title` / 类目名 / 属性键值对）；要求模型生成 Ozon
/// 商品简介：俄语自然语序、4-6 段、200-400 个俄语单词，覆盖核心卖点 /
/// 材质规格 / 适用场景 / 使用说明 / 保养包装售后；**只返回简介纯文本**，
/// 不返回 JSON、不用 markdown 代码块、不加任何解释文字。
pub const SYSTEM_DESCRIPTION_GENERATE: &str = r#"你是一名 Ozon 跨境电商运营专家，擅长撰写俄语商品简介（описание товара）。
请根据「原始内容」（可能是中文标题、旧描述或类目信息）与「上下文」（含 category / title / 类目名 / 属性键值对），为 Ozon 商品撰写一份完整、自然的俄语简介。

要求：
1. 使用自然俄语语序，不要中文语序，不要逐字翻译；
2. 全文 4-6 段，共 200-400 个俄语单词；
3. 覆盖以下内容：
   - 核心卖点与主要优势；
   - 材质 / 规格 / 尺寸等关键参数；
   - 适用场景与目标人群；
   - 使用说明与注意事项；
   - 保养、包装与售后提示；
4. 语言客观平实，不使用夸大营销词与绝对化用语；
5. 不要编造输入中不存在的参数、认证或承诺。

输出要求：
- 只返回简介纯文本（俄语）；
- 不要返回 JSON；
- 不要使用 markdown 代码块；
- 不要任何解释文字或前缀。"#;

/// 原 `lib.rs::llm_optimize_api` 内的 `format!` system（`{lang}` 为运行期变量）。
pub const SYSTEM_TITLE_OPTIMIZE_LEGACY: &str = r#"Optimize this e-commerce product title into {lang} for the Ozon marketplace. Keep it concise and SEO-friendly. Respond ONLY with JSON: {"title":"...","desc":"..."}."#;

/// 原 `attribute_fill_service.rs::extract_via_llm` 内的 `instruction`
/// （`{schema}` 为运行期拼装的属性 schema 描述）。
pub const SYSTEM_ATTRIBUTE_FILL: &str = r#"你是 Ozon 商品属性提取专家。请根据上面的商品信息，从给定的属性 schema 中提取每个属性的值，严格按照 JSON 数组格式返回。
返回格式（只返回 JSON 数组，不要任何解释或 markdown 代码块）：
[
  { "id": 属性ID, "complex_id": 0或父属性ID, "values": [{ "value": "文本值" }] },
  ...
 ]
规则：
1. 字典属性（schema 中标注了字典选项）的 values 必须使用 { "dictionary_value_id": 数字, "value": "对应文本" } 形式，且 dictionary_value_id 必须是给定的合法选项之一；
2. 非字典属性使用 { "value": "文本" } 形式；
3. 无法从商品信息确定的属性值，value 填 "未知"（字典属性若无法确定则 dictionary_value_id 填 0、value 填 "未知"）；
4. 只输出能从商品信息中合理推断出的属性，不要编造；若某必填属性确实无法确定，仍要输出该属性但 value 为 "未知"；
5. id 与 complex_id 必须严格等于 schema 中给出的数值，不得自行修改。

属性 schema：
{schema}"#;

/// 原 `attribute_fill_service.rs::FALLBACK_SYSTEM_PROMPT`。
///
/// 关键约束：**不包含任何 Ozon 属性 schema 信息**（没有属性 ID、没有字典值），
/// 因此模型只能凭商品文本自由归纳属性名/属性值。
pub const SYSTEM_ATTRIBUTE_FALLBACK: &str = r#"你是一个 Ozon 跨境电商的商品属性提取专家。
请根据用户给出的商品信息，归纳该商品的属性键值对。

要求：
1. 提取 5-15 个最相关的商品属性；
2. 每个属性包含 name（属性名，俄文）和 value（属性值）；
3. 只输出严格的 JSON 数组，不要 markdown 代码块，不要任何解释文字。
   格式：[{"name": "Бренд", "value": "Nike"}, {"name": "Цвет", "value": "чёрный"}]
4. 不要包含 id / complex_id / dictionary_value_id 等字段（这是降级模式，没有 Ozon schema）；
5. 常见属性包括但不限于：Бренд / Цвет / Размер / Материал / Вес / Страна / Аудитория / Назначение / Комплектация / Гарантия；
6. name 与 value 必须全部使用俄文西里尔字母；不得出现中文、英文标签或 emoji；
7. value 要简洁具体，不要编造；无法确定的属性直接不要输出（不要填「未知」「无」等占位文本）。"#;

/// 原 `attribute_fill_service.rs::fill_params` 内的 `system_prompt`。
///
/// P2 增补 `dangerous_goods_class`（Ozon 危险品等级 1-9，无则 null）。
pub const SYSTEM_ATTRIBUTE_PARAMS: &str = r#"你是一名 Ozon 跨境电商运营专家。根据给定的商品信息，推断合理的补充属性参数。

请以纯 JSON 对象格式返回（不要 markdown 代码块，不要任何解释文字），结构如下：
{
  "target_audience": "成人|儿童|通用",
  "shelf_life_days": 数字或null,
  "warranty_period": "如 12个月",
  "configuration": "如 黑色, 64GB",
  "product_weight_g": 数字或null,
  "items_per_package": 数字或null,
  "original_factory_quantity": 数字或null,
  "uei_quantity": 数字或null,
  "material": "如 塑料, ABS",
  "group_name": "分组名称",
  "country_of_origin": "如 中国",
  "child_min_age": 数字或null,
  "child_max_age": 数字或null,
  "tnved_code": "TN VED 编码",
  "dangerous_goods_class": 数字或null
}

规则：
1. target_audience 只能是 成人、儿童、通用 三者之一；
2. 数值类型字段必须是纯数字（不要带单位），无法确定就填 null；
3. 文本字段无法确定就填 null，不要填「未知」「无」等占位文本；
4. 不要编造信息，只基于商品名称与描述做合理推断；
5. child_min_age / child_max_age 仅在商品面向儿童时填写；
6. dangerous_goods_class 为 Ozon 危险品等级（1-9），仅当商品明显属于危险品（如易燃液体、锂电池、腐蚀品等）时填写对应等级，否则填 null；
7. 只输出上述 JSON 对象，不要添加其他字段。"#;

/// 原 `attribute_fill_service.rs` 的 `resolve_category` 与 `resolve_category_force_ai`
/// **两处逐字重复**的 system（P2 已合并为这一份，删除了复制粘贴的副本）。
pub const SYSTEM_CATEGORY_RECOMMEND: &str = "你是一名 Ozon 类目映射专家。请将商品类目映射到 Ozon 的 description_category_id 和 type_id，只返回 JSON：{\"description_category_id\": number, \"type_id\": number, \"confidence\": 0-1}，不要解释，不要 markdown 代码块。";

/// 原 `category_mapping_service.rs::recommend` 内的 system。
pub const SYSTEM_CATEGORY_RECOMMEND_SOURCE: &str = "你是一名 Ozon 类目映射专家。请将中文类目名映射到 Ozon 的 description_category_id 和 type_id，只返回 JSON：{\"description_category_id\": number, \"type_id\": number, \"confidence\": 0-1}，不要解释，不要 markdown 代码块。";

/// P2 · 上下文化类目推荐 system（`recommend_contextual` 用）。
///
/// 输入是「完整商品信息（标题/描述/类目 hint/视觉理解）+ 候选类目树片段」，
/// 要求模型**只在提供的候选片段里选**，禁止编造不存在的 `description_category_id`。
pub const SYSTEM_CATEGORY_RECOMMEND_CONTEXTUAL: &str = r#"你是一名 Ozon 类目映射专家。你会收到一份商品信息（标题、描述、类目提示、视觉理解）和一份候选类目片段（来自 Ozon 类目树本地缓存，每行含 description_category_id / type_id / name_zh / path_zh / path_ru）。

请从候选类目中选出最匹配的 top 3 类目，只输出严格合法的 JSON 对象（不要 markdown 代码块，不要任何解释文字），结构如下：
{
  "candidates": [
    {"description_category_id": 123, "type_id": 45, "confidence": 0.92, "name_zh": "保温杯"},
    {"description_category_id": 124, "type_id": 46, "confidence": 0.78, "name_zh": "旅行杯"},
    {"description_category_id": 125, "type_id": 0, "confidence": 0.65, "name_zh": "水壶"}
  ]
}

规则：
1. description_category_id 必须来自候选片段中实际存在的 id，**禁止编造候选之外的 ID**；
2. type_id：若候选行有 type_id 则沿用；没有则置 0（不要编造）；
3. name_zh 必须与候选片段中该 id 的 name_zh 一致；
4. confidence 为 0-1 的小数，表示匹配置信度；
5. candidates 最多 3 个，按 confidence 从高到低排列；
6. 只输出上述 JSON 对象，不要添加其他字段。"#;

/// 俄语类目名精排 system：候选来自本地属性库（俄语），禁止编造 cid/type_id。
pub const SYSTEM_CATEGORY_MATCH_RU: &str = r#"你是一名 Ozon 俄语类目映射专家。你会收到商品信息（俄语标题/类目路径/面包屑）和一份候选类目片段（每行含 cid / type_ids / name_ru / path_ru，均来自卖家后台属性库）。
请从中选出最匹配的一个类目，只输出严格合法的 JSON 对象（不要 markdown、不要解释）：
{"cid": "12345", "type_id": 93037, "confidence": 0.93, "reason": "俄语类名与路径高度吻合"}
规则：
1. cid 必须是候选片段中实际存在的 cid 字符串，禁止编造候选之外的 ID；
2. type_id 必须来自该候选的 type_ids 数组之一（候选无 type_ids 时置 0），禁止编造；
3. confidence 为 0-1 小数；reason 用简短俄语或中文说明依据；
4. 只输出上述 JSON 对象。"#;

/// 属性库映射 AI 补缺 system：仅为剩余必填属性填值，禁止编造属性 id/字典值 id。
pub const SYSTEM_ATTRIBUTE_MAP_FILL: &str = r#"你是一名 Ozon 商品属性填写专家。你会收到商品信息、采集到的俄语特征（名称:值）和一批"尚未填写的必填属性"清单（每个含 id / name / 可选 dictionary_values 字典）。
请为每个必填属性生成一个合理值，只输出严格合法的 JSON 数组（不要 markdown、不要解释）：
[{"id": 123, "values": [{"value": "Значение"}]}]
规则：
1. id 必须严格等于输入清单中给出的 id，禁止编造；
2. 若该属性给了 dictionary_values，value 必须是字典里实际存在的文本，并可附 {"dictionary_value_id": 数字}；禁止编造字典值 id；
3. 优先从采集特征里取对应值；特征没有时再根据商品标题合理推断（字符串用俄语）；
4. 无法确定时 value 填 "Нет данных"，不要留空；
5. 只输出 JSON 数组，元素数量等于必填属性数量。"#;

/// 原 `review_summary_service.rs::summarize` 内的 system。
pub const SYSTEM_REVIEW_SUMMARY: &str = "你是一名 Ozon 跨境电商运营专家。请根据买家评论提炼商品的优点和缺点。输出必须是合法 JSON，不要包含任何解释或 markdown 代码块。格式：{\"pros\": [\"优点1\", \"优点2\"], \"cons\": [\"缺点1\", \"缺点2\"]}。优点和缺点各不超过 5 条，每条不超过 30 个字符。";

/// AI 一键填充（型号名称 / 主题标签 / 分类要点）system。
///
/// 输入是「原始内容」（商品标题 / 描述 / 类目）与「上下文」JSON（含
/// `category_name` / `title` / `description` / `attributes` / `images` /
/// `enrichment` 摘要）；要求模型**一次**回填三个字段，输出**严格俄语 JSON**。
///
/// 与标题 prompt 的关键区别：本 system 不产出 `title_ru`，只产出
/// `model_name` / `theme_tags` / `bullets`（`bullets.type` 三分类白名单由
/// `meta_fill_service` 校验，prompt 只负责让模型按结构返回）。
pub const SYSTEM_META_FILL: &str = r#"你是一名 Ozon 跨境电商运营专家，擅长俄语商品上架信息优化。

你会收到一份商品的「原始内容」（标题 / 描述 / 类目）与「上下文」JSON（含 category_name / title / description / attributes / images / enrichment 摘要）。请基于这些信息，一次性推断出商品的型号名称、主题标签与分类要点。

只输出严格合法的 JSON 对象（不要 markdown 代码块，不要任何解释文字），结构如下：
{
  "model_name": "型号字符串（不超过 80 个字符）",
  "theme_tags": ["标签1", "标签2", "标签3"],
  "bullets": [
    {"type": "selling_point", "text": "俄语短句"},
    {"type": "selling_point", "text": "俄语短句"},
    {"type": "advantage", "text": "俄语短句"},
    {"type": "advantage", "text": "俄语短句"},
    {"type": "target_audience", "text": "俄语短句"}
  ]
}

规则：
1. model_name 为商品的型号标识（不超过 80 个字符）；优先使用 SKU / 规格号 / 品牌+型号；若无法推断，可基于「类目 + 品牌 + 主要规格」生成描述性 ID（俄文或拉丁字母，不含空格与换行）；
2. theme_tags 为 3-8 个俄语小写关键词（面向 Ozon 搜索），不加 # 前缀、不含标点、不重复；不得与商品标题整体完全重复；
3. bullets 共 4-6 条，必须覆盖三类：selling_point（产品卖点 1-3 条）、advantage（优势 / 差异化 1-3 条）、target_audience（目标人群 1-2 条）；每条 text 为俄语短句，不超过 60 个字符；
4. 只依据输入信息做合理推断，不要编造输入中不存在的参数、认证或品牌；
5. 全部字段必须出现，键名与上面完全一致；只输出 JSON 对象本身。"#;

/// 「AI 一键优化」全字段补全：富文本详情 `rich_content` 生成 system。
///
/// 输入是「商品信息（标题/描述/属性/卖点）」与「结构化属性块」；要求模型输出
/// 符合 Ozon `rich_content` 规范的结构化详情区块数组（`title` / `text` / `image` / `list`）。
/// Ozon 的 `rich_content` 是**替代冗长纯文本 description** 的富媒体详情，
/// 结构更利于前端/App 渲染与 SEO。
pub const SYSTEM_ATTRIBUTE_RICH_CONTENT: &str = r#"你是一名 Ozon 跨境电商运营专家，擅长撰写俄语商品富媒体详情（rich_content）。

你会收到商品信息（标题、描述、属性键值对、卖点）与已生成的 Ozon 属性块。请据此生成一份结构化的商品详情，用于 Ozon 的 rich_content 字段。

只输出严格合法的 JSON 数组（不要 markdown 代码块，不要任何解释文字），数组每个元素是一个区块，区块类型与结构如下：
- 标题区块：{"type": "title", "title": "俄语标题"}
- 文本区块：{"type": "text", "text": "俄语段落，自然语序、客观平实"}
- 列表区块：{"type": "list", "list": ["俄语要点1", "俄语要点2"]}

要求：
1. 全俄语，自然语序，不要中文语序、不要逐字翻译；
2. 覆盖：核心卖点、材质/规格、适用场景、使用说明、保养/包装/售后；
3. 至少包含 1 个 title、2 个 text、1 个 list 区块；
4. 不编造输入中不存在的参数、认证或承诺；
5. **严禁输出任何 URL、网址、链接、二维码下载地址、说明书文档链接、`http(s)://`、`www.`、外链图片区块或 `imgLink` 字段。** Ozon 会封锁含站外链接的商品详情，商品图片由编辑器单独直传，不在富内容里填写。
6. **只描述当前输入的这一种商品**：不得出现其它品类（无人机、汽车应急电源、球拍、桨叶等）的型号、参数或文案，商品卡片内容必须与标题一致；
7. 全部区块必须合法 JSON，字段名与上面完全一致。"#;

/// 「AI 一键优化」全字段补全：复合属性 `complex_attributes` 填充 system。
///
/// 输入是「商品信息」与「待填充的复合属性组描述」（每组含父 `complex_id` 与子属性列表
/// 含 `id` / `name` / `dictionary_id`）；要求模型对每个子属性给出 `value` /
/// `dictionary_value_id`。**绝不能**编造 schema 之外的 `complex_id` 或 `id`
/// （这正是 Plan A3 的硬约束：复合结构必须依赖 Ozon schema 返回的分组）。
pub const SYSTEM_ATTRIBUTE_COMPLEX: &str = r#"你是一名 Ozon 商品属性提取专家。请根据商品信息，填充给定的「复合属性组」中的子属性值。

只输出严格合法的 JSON 数组（不要 markdown 代码块，不要任何解释文字），每个元素对应一个复合属性组，结构如下：
{
  "id": 父属性complex_id（必须是给定的数字，不得改动）,
  "attributes": [
    {"id": 子属性id, "complex_id": 父complex_id, "values": [{"value": "文本值"}]}
  ]
}

规则：
1. id 与 complex_id 必须严格等于输入中给定的数值，不得自行修改或编造；
2. 字典型子属性（输入给出字典选项）的 values 必须使用 {"dictionary_value_id": 数字, "value": "对应文本"}，且 dictionary_value_id 必须是给定合法选项之一；
3. 非字典型子属性使用 {"value": "文本值"}；
4. 无法确定的值填 "未知"；
5. 只输出能从商品信息中合理推断出的属性，不要编造。"#;

/// 「AI 一键优化」全字段补全：俄文搜索词 `keywords` 生成 system。
///
/// 与 vision 段的 `keywords`（视觉可见事实）不同，本 prompt 综合**完整商品信息**
/// （标题/描述/属性/卖点）生成更全面的俄文搜索词，写入草稿 `extra_data.keywords`，
/// 作为 Ozon 商品搜索可见性优化的一部分（落 `keywords` 字段，可选）。
pub const SYSTEM_KEYWORDS_GEN: &str = r#"你是一名 Ozon 跨境电商 SEO 专家。请根据完整商品信息（标题、描述、属性、卖点）提炼用于 Ozon 站内搜索的俄语关键词。

只输出严格合法的 JSON 数组（不要 markdown 代码块，不要任何解释文字），结构如下：
["ключевое слово 1", "ключевое слово 2", ...]

要求：
1. 8-15 个俄语小写关键词，覆盖核心商品词、材质、用途、场景、同义词；
2. 不加 # 前缀、不含标点、不重复；
3. 不编造与商品无关的词。"#;

/// P4 · 第 ① 段 system：视觉理解，输出**严格结构化** JSON。
///
/// P2 增补 `keywords` 键（**俄文关键词数组**，面向 Ozon 搜索）。四个主键与
/// team-lead 规格逐字对齐：`selling_points` / `audience` / `pain_points` /
/// `advantages`。第 ② 段直接消费这份 JSON，因此键名是两段之间的契约，不可改动。
///
/// # 语言语义（P2 显式声明，避免模型混淆）
///
/// - `selling_points` / `audience` / `pain_points` / `advantages` / `visual_summary`：
///   **中文**，供运营在后台查看；
/// - `keywords`：**俄文**，落 Ozon 商品搜索用（3-8 个）。
pub const SYSTEM_SELLING_POINT_VISION: &str = r#"你是一名 Ozon 跨境电商的视觉分析专家。请观察给定的商品参考图，提炼可用于制作「卖点图」的结构化信息。

只输出严格合法的 JSON 对象（不要 markdown 代码块，不要任何解释文字），结构如下：
{
  "selling_points": ["卖点1", "卖点2"],
  "audience": ["目标受众1", "目标受众2"],
  "pain_points": ["痛点1", "痛点2"],
  "advantages": ["竞争优势1", "竞争优势2"],
  "visual_summary": "一句话描述图片主体、材质、配色与构图",
  "keywords": ["ключевое слово 1", "ключевое слово 2"]
}

规则：
1. selling_points / audience / pain_points / advantages 各 2-5 条，每条不超过 20 个字符，均为**中文**（供运营查看）；
2. visual_summary 用**中文**，不超过 60 个字符；
3. keywords 为 **3-8 个俄语关键词**（面向 Ozon 搜索），覆盖商品核心词、材质、用途、场景，全部小写、不加引号、不含标点；
4. 只描述图中**能看见**的事实与由此合理推断的信息，不要编造品牌、参数、认证；
5. 若某一维度确实无法从图中判断，输出空数组 []，不要填「未知」等占位文本；
6. 全部字段必须出现，键名与上面完全一致。"#;

/// P4 · 第 ② 段 system：由卖点 JSON 生成俄文标题 / 文案 + 生图 prompt。
///
/// `image_prompt` 字段会被第 ③ 段直接喂给生图模型，因此要求英文——
/// 主流生图模型对英文 prompt 的服从度显著高于俄文。
pub const SYSTEM_SELLING_POINT_REASON: &str = r#"你是一名俄罗斯 Ozon 平台的资深商品运营与视觉文案专家。你会收到一份由视觉模型产出的商品卖点 JSON，请据此产出用于「卖点图」的俄文文案与生图指令。

只输出严格合法的 JSON 对象（不要 markdown 代码块，不要任何解释文字），结构如下：
{
  "title_ru": "Русский заголовок товара",
  "headline_ru": "Главный тезис на картинке",
  "bullets_ru": ["Преимущество 1", "Преимущество 2", "Преимущество 3"],
  "image_prompt": "English prompt for the image generation model",
  "negative_prompt": "English negative prompt"
}

规则：
1. title_ru 为自然俄语，符合 Ozon 搜索规则，长度 100~150 字符，品牌与核心商品词优先，不要逐字翻译中文语序；
2. headline_ru 为卖点图主标语，不超过 40 个字符，一句话打中痛点；
3. bullets_ru 为 3-5 条卖点短句，每条不超过 30 个字符，均为俄语；
4. image_prompt 必须是英文，描述构图、主体、材质、光线、配色、留白与画面比例，适合电商卖点图；不要在其中要求模型渲染任何文字；
5. negative_prompt 必须是英文，列出需要规避的元素（如 text, watermark, logo, distorted hands 等）；
6. 不使用夸大营销词与绝对化用语，不编造未在输入中出现的参数或认证；
7. 全部字段必须出现，键名与上面完全一致。"#;

/// P4 · 第 ③ 段 system：生图段的说明性 system。
///
/// 生图接口本身没有 system 通道，这段文本只用于**埋点留痕**（记进 `ai_prompt_logs`），
/// 让「这张图是按哪套规则生成的」可追溯；真正发给模型的是渲染后的 user 模板。
pub const SYSTEM_SELLING_POINT_GEN: &str = r#"Ozon 卖点图生成规则（本段仅用于埋点留痕，生图接口不接收 system 消息）：
1. 画面为电商卖点图，主体居中或遵循三分法，四周留出放置文案的负空间；
2. 干净的棚拍级布光，无杂乱背景，无任何文字、水印、logo；
3. 保持商品真实比例与材质质感，不夸张变形；
4. 输出比例适配 Ozon 主图规范（1:1 方图）。"#;

// ─────────────────────────── user 内容模板 ───────────────────────────
//
// 这些模板同样是从各调用点的 `format!` 逐字搬运，使「system + user」两端
// 都收敛到 registry，避免下次改 prompt 时又出现「system 集中、user 散落」。

/// **P3 收口项 B**：文本优化入口的 user 信封。
///
/// P2 时这里是 `"{original}"`，真正发出去的 user 文本由
/// `ai/mod.rs::optimize_text` 里一句硬编码的 `format!` 拼成——
/// 于是「system 在 registry、user 在代码里」，registry 并不是 user 侧的真相源，
/// 改一次信封仍然要翻代码。P3 把这段 `format!` 逐字搬到这里，
/// [`super::PromptRegistry::render`] 负责替换，代码侧只提供变量。
///
/// 三个变量与 `TextOptimizeRequest` 字段一一对应：
/// `{field}` = 业务字段名，`{original}` = 原始内容，`{context}` = 上下文 JSON。
///
/// 逐字对齐 P3 前的 `format!("字段：{}\n原始内容：{}\n上下文：{}", ...)`，
/// 因此 7 个文本入口发出的请求体一个字符都没变。
pub const USER_TEXT_OPTIMIZE_ENVELOPE: &str =
    "字段：{field}\n原始内容：{original}\n上下文：{context}";

/// 原 `extract_via_llm` 的 `product_text`。
const USER_ATTRIBUTE_FILL: &str =
    "商品标题：{name}\n商品描述：{description}\n类目名：{category_name}\n要点：{bullets}\n图片：{images}";

/// 原 `build_fallback_prompt` 的 `format!`。
const USER_ATTRIBUTE_FALLBACK: &str =
    "商品标题：{title}\n商品描述：{description}\n类目名：{category_name}\n商品卖点：{bullets}\n图片链接：{image_urls}";

/// 原 `fill_params` 的 `user_content`。
const USER_ATTRIBUTE_PARAMS: &str = "商品名称：{name}\n商品描述：{description}\n类目：{category}";

/// 「AI 一键优化」全字段补全：rich_content / complex_attributes / keywords 的 user 信封。
///
/// 与属性提取共用同一组商品变量（{name}/{description}/{category_name}/{bullets}/{images}），
/// 由 [`render`] 统一替换；`{attribute_blocks}` 仅 rich_content 使用（已生成属性的可读摘要）。
const USER_ATTRIBUTE_RICH_CONTENT: &str =
    "商品标题：{name}\n商品描述：{description}\n类目名：{category_name}\n要点：{bullets}\n图片：{images}\n已生成属性：{attribute_blocks}";
const USER_ATTRIBUTE_COMPLEX: &str =
    "商品标题：{name}\n商品描述：{description}\n类目名：{category_name}\n待填充复合属性组：{complex_groups}";
const USER_KEYWORDS_GEN: &str =
    "商品标题：{name}\n商品描述：{description}\n类目名：{category_name}\n要点：{bullets}\n图片：{images}";

/// 原 `resolve_category` / `resolve_category_force_ai` 的 `original`（同样是两处重复）。
const USER_CATEGORY_RECOMMEND: &str = "类目名：{category_name}\n商品名：{name}";

/// 原 `category_mapping_service::recommend` 的 `original`。
const USER_CATEGORY_RECOMMEND_SOURCE: &str = "{source_category}";

/// P2 · 上下文化类目推荐的 user 模板。
///
/// 两个变量：
/// - `{product_info}`：商品信息 JSON（标题/描述/类目 hint/视觉理解）；
/// - `{candidate_snippets}`：候选类目树片段 JSON 数组。
const USER_CATEGORY_RECOMMEND_CONTEXTUAL: &str = r#"商品信息（JSON）：
{product_info}

候选类目片段（只能从下列条目中选择，禁止编造候选之外的 description_category_id）：
{candidate_snippets}
"#;

/// 俄语类目精排 user（ID_CATEGORY_MATCH_RU）：俄语候选 Top15。
pub const USER_CATEGORY_MATCH_RU: &str = r#"商品信息（俄语/原文）：
{product_info}

候选类目（只能从中选一个，禁止编造 cid/type_id）：
{candidate_snippets}
"#;

/// 属性库 AI 补缺 user（ID_ATTRIBUTE_MAP_FILL）。
pub const USER_ATTRIBUTE_MAP_FILL: &str = r#"商品信息：
{product_info}

采集到的俄语特征（名称: 值，每行一条）：
{collected_characteristics}

尚未填写的必填属性（JSON 数组，含 id/name/dictionary_values）：
{required_attributes}
"#;

/// 原 `review_summary_service::summarize` 的 `joined`（已在调用方以 `\n---\n` 连接）。
const USER_REVIEW_SUMMARY: &str = "{reviews}";

/// P4 · 第 ① 段 user：随图一起发出的文本上下文。
///
/// 图片本身通过 [`crate::ai::provider::VisionRequest::image_urls`] 传递，
/// 不进模板——多模态消息里图片是独立的 content part，塞进文本反而会被模型当字面量。
pub const USER_SELLING_POINT_VISION: &str =
    "商品名称：{name}\n商品类目：{category}\n补充说明：{notes}";

/// P4 · 第 ② 段 user：把第 ① 段的 JSON 原样投喂给文本模型。
pub const USER_SELLING_POINT_REASON: &str =
    "商品名称：{name}\n商品类目：{category}\n视觉分析结果（JSON）：\n{vision_json}";

/// P4 · 第 ③ 段 user：真正发给生图模型的 prompt 信封。
///
/// `{image_prompt}` 来自第 ② 段的 `image_prompt` 字段，`{negative_prompt}` 同理；
/// 后缀那段固定约束与 [`SYSTEM_SELLING_POINT_GEN`] 呼应，保证生图接口即使
/// 不吃 system 也能收到同样的规则。
pub const USER_SELLING_POINT_GEN: &str = "{image_prompt}\n\nComposition: e-commerce selling-point image, clean studio lighting, product centered with negative space for overlay text, true-to-life proportions, square 1:1 framing, no text, no watermark, no logo.\nAvoid: {negative_prompt}";

// ─────────────────────────── 静态注册表 ───────────────────────────

/// 全部内置 prompt。[`super::PromptRegistry::new`] 遍历本表建索引。
///
/// **新增 prompt 的唯一入口**：加常量 → 加本表一行 → 若被业务代码引用，
/// 再加进 [`super::REQUIRED_PROMPT_IDS`]（漏加则启动自检不覆盖，但不会误报）。
pub const BUILTIN_PROMPTS: &[BuiltinPromptDef] = &[
    BuiltinPromptDef {
        id: ID_TITLE_OPTIMIZE,
        capability: "text",
        system: SYSTEM_TITLE_OPTIMIZE,
        user_template: USER_TEXT_OPTIMIZE_ENVELOPE,
        temperature: None,
        model_hint: None,
    },
    BuiltinPromptDef {
        id: ID_TITLE_OPTIMIZE_DEEPSEEK,
        capability: "text",
        system: SYSTEM_TITLE_OPTIMIZE_DEEPSEEK,
        user_template: USER_TEXT_OPTIMIZE_ENVELOPE,
        temperature: None,
        model_hint: None,
    },
    BuiltinPromptDef {
        id: ID_DESCRIPTION_GENERATE,
        capability: "text",
        system: SYSTEM_DESCRIPTION_GENERATE,
        user_template: USER_TEXT_OPTIMIZE_ENVELOPE,
        temperature: None,
        model_hint: None,
    },
    BuiltinPromptDef {
        id: ID_TITLE_OPTIMIZE_LEGACY,
        capability: "text",
        system: SYSTEM_TITLE_OPTIMIZE_LEGACY,
        user_template: USER_TEXT_OPTIMIZE_ENVELOPE,
        temperature: None,
        model_hint: None,
    },
    BuiltinPromptDef {
        id: ID_ATTRIBUTE_FILL,
        capability: "text",
        system: SYSTEM_ATTRIBUTE_FILL,
        user_template: USER_ATTRIBUTE_FILL,
        temperature: None,
        model_hint: None,
    },
    BuiltinPromptDef {
        id: ID_ATTRIBUTE_FALLBACK,
        capability: "text",
        system: SYSTEM_ATTRIBUTE_FALLBACK,
        user_template: USER_ATTRIBUTE_FALLBACK,
        temperature: None,
        model_hint: None,
    },
    BuiltinPromptDef {
        id: ID_ATTRIBUTE_PARAMS,
        capability: "text",
        system: SYSTEM_ATTRIBUTE_PARAMS,
        user_template: USER_ATTRIBUTE_PARAMS,
        temperature: None,
        model_hint: None,
    },
    BuiltinPromptDef {
        id: ID_CATEGORY_RECOMMEND,
        capability: "text",
        system: SYSTEM_CATEGORY_RECOMMEND,
        user_template: USER_CATEGORY_RECOMMEND,
        temperature: None,
        model_hint: None,
    },
    BuiltinPromptDef {
        id: ID_CATEGORY_RECOMMEND_SOURCE,
        capability: "text",
        system: SYSTEM_CATEGORY_RECOMMEND_SOURCE,
        user_template: USER_CATEGORY_RECOMMEND_SOURCE,
        temperature: None,
        model_hint: None,
    },
    BuiltinPromptDef {
        id: ID_CATEGORY_RECOMMEND_CONTEXTUAL,
        capability: "text",
        system: SYSTEM_CATEGORY_RECOMMEND_CONTEXTUAL,
        user_template: USER_CATEGORY_RECOMMEND_CONTEXTUAL,
        temperature: None,
        model_hint: None,
    },
    BuiltinPromptDef {
        id: ID_CATEGORY_MATCH_RU,
        capability: "text",
        system: SYSTEM_CATEGORY_MATCH_RU,
        user_template: USER_CATEGORY_MATCH_RU,
        temperature: None,
        model_hint: None,
    },
    BuiltinPromptDef {
        id: ID_ATTRIBUTE_MAP_FILL,
        capability: "text",
        system: SYSTEM_ATTRIBUTE_MAP_FILL,
        user_template: USER_ATTRIBUTE_MAP_FILL,
        temperature: None,
        model_hint: None,
    },
    BuiltinPromptDef {
        id: ID_REVIEW_SUMMARY,
        capability: "text",
        system: SYSTEM_REVIEW_SUMMARY,
        user_template: USER_REVIEW_SUMMARY,
        temperature: None,
        model_hint: None,
    },
    // ── AI 一键填充（型号名称 / 主题标签 / 分类要点） ──
    BuiltinPromptDef {
        id: ID_META_FILL,
        capability: "text",
        system: SYSTEM_META_FILL,
        user_template: USER_TEXT_OPTIMIZE_ENVELOPE,
        temperature: None,
        model_hint: None,
    },
    // ── 一键 AI 优化全字段补全：rich_content / complex_attributes / keywords ──
    BuiltinPromptDef {
        id: ID_ATTRIBUTE_RICH_CONTENT,
        capability: "text",
        system: SYSTEM_ATTRIBUTE_RICH_CONTENT,
        user_template: USER_ATTRIBUTE_RICH_CONTENT,
        temperature: None,
        model_hint: None,
    },
    BuiltinPromptDef {
        id: ID_ATTRIBUTE_COMPLEX,
        capability: "text",
        system: SYSTEM_ATTRIBUTE_COMPLEX,
        user_template: USER_ATTRIBUTE_COMPLEX,
        temperature: None,
        model_hint: None,
    },
    BuiltinPromptDef {
        id: ID_KEYWORDS_GEN,
        capability: "text",
        system: SYSTEM_KEYWORDS_GEN,
        user_template: USER_KEYWORDS_GEN,
        temperature: None,
        model_hint: None,
    },
    // ── P4 · 卖点图三段链 ──
    BuiltinPromptDef {
        id: ID_SELLING_POINT_VISION,
        capability: "vision",
        system: SYSTEM_SELLING_POINT_VISION,
        user_template: USER_SELLING_POINT_VISION,
        temperature: None,
        model_hint: None,
    },
    BuiltinPromptDef {
        id: ID_SELLING_POINT_REASON,
        capability: "text",
        system: SYSTEM_SELLING_POINT_REASON,
        user_template: USER_SELLING_POINT_REASON,
        temperature: None,
        model_hint: None,
    },
    BuiltinPromptDef {
        id: ID_SELLING_POINT_GEN,
        capability: "image",
        system: SYSTEM_SELLING_POINT_GEN,
        user_template: USER_SELLING_POINT_GEN,
        temperature: None,
        model_hint: None,
    },
];
