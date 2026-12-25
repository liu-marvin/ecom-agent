//! P2 · Prompt 治理（设计 §4.1）。
//!
//! 解决 P2 前的三个具体问题：
//!
//! 1. **8 处内联 prompt 散落在 4 个 service 里**，改一句文案要翻遍 application 层；
//! 2. **`attribute_fill_service.rs:886` 与 `:927` 是同一段字符串复制两遍**，
//!    改一处漏一处就是线上行为分裂；
//! 3. **没有任何机制保证「代码引用的 prompt 确实存在」**——auto-ozon 的 #4/#5
//!    正是模板查不到却静默 404，跑了很久才被发现。
//!
//! 对应的三条设计：
//!
//! | 机制 | 实现 |
//! |------|------|
//! | 单一真相源 + 编译期嵌入 | [`builtin`]（载体选型理由见该模块文档） |
//! | `prompt_id` 单一主键 | [`PromptRegistry`] 以 `prompt_id` 为唯一键，**不做** `platform × language × category` 组合路由 |
//! | DB 覆盖层（热更 / A-B） | `prompt_overrides` 表 → [`PromptRegistry::apply_overrides`] |
//! | 启动自检（缺失即 panic） | [`REQUIRED_PROMPT_IDS`] + [`PromptRegistry::assert_required`]，在 `AiModule` 首次装配时执行 |
//!
//! # 典型用法
//!
//! ```ignore
//! use std::collections::HashMap;
//! use crate::ai::prompt::{registry, ID_REVIEW_SUMMARY};
//!
//! let vars = HashMap::from([("reviews", joined.as_str())]);
//! let rendered = registry().render_pair(ID_REVIEW_SUMMARY, &vars)?;
//! // rendered.system -> system 提示；rendered.user -> 拼好的 user 文本
//! ```

pub mod builtin;

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock, RwLock};

use serde_json::Value;

use crate::ai::error::{AiError, AiResult};

pub use builtin::{
    BuiltinPromptDef, BUILTIN_PROMPTS, ID_ATTRIBUTE_COMPLEX, ID_ATTRIBUTE_FALLBACK,
    ID_ATTRIBUTE_FILL, ID_ATTRIBUTE_MAP_FILL, ID_ATTRIBUTE_PARAMS, ID_ATTRIBUTE_RICH_CONTENT,
    ID_CATEGORY_MATCH_RU, ID_CATEGORY_RECOMMEND, ID_CATEGORY_RECOMMEND_CONTEXTUAL,
    ID_CATEGORY_RECOMMEND_SOURCE, ID_DESCRIPTION_GENERATE, ID_KEYWORDS_GEN, ID_META_FILL,
    ID_REVIEW_SUMMARY, ID_SELLING_POINT_GEN, ID_SELLING_POINT_REASON, ID_SELLING_POINT_VISION,
    ID_TITLE_OPTIMIZE, ID_TITLE_OPTIMIZE_DEEPSEEK, ID_TITLE_OPTIMIZE_LEGACY,
    USER_TEXT_OPTIMIZE_ENVELOPE,
};

/// 文本优化信封的三个变量名（[`builtin::USER_TEXT_OPTIMIZE_ENVELOPE`] 的占位符）。
///
/// 抽成常量是为了让「模板里写了哪些变量」与「代码里传了哪些变量」能被测试对上，
/// 而不是靠两处字符串字面量恰好一致。
pub const VAR_FIELD: &str = "field";
/// 见 [`VAR_FIELD`]。
pub const VAR_ORIGINAL: &str = "original";
/// 见 [`VAR_FIELD`]。
pub const VAR_CONTEXT: &str = "context";

/// 按 provider + field 选择默认文本优化 prompt 的 `prompt_id`。
///
/// `field="description"` 走商品简介生成（输出**纯俄文富文本**，与标题 JSON 形态不同）；
/// 其余 field 维持 P1 前的 provider 分支（DeepSeek 那份要求返回 JSON，
/// 改掉会让前端解析失败）。收敛成一个函数，避免 `ai/mod.rs` 与埋点两处
/// 各写一遍 if/else。
pub fn default_text_prompt_id(provider: &str, field: &str) -> &'static str {
    if field == "description" {
        return ID_DESCRIPTION_GENERATE;
    }
    if provider == "deepseek" {
        ID_TITLE_OPTIMIZE_DEEPSEEK
    } else {
        ID_TITLE_OPTIMIZE
    }
}

/// **业务代码实际引用的全部 `prompt_id`**——启动自检的检查清单。
///
/// 任何一个在这里列出、却不存在于 [`BUILTIN_PROMPTS`] 的 id，都会让进程在
/// `AiModule` 首次装配时 **panic**，而不是等到用户点了按钮才静默失败。
///
/// 维护约定：**新增 prompt 引用点时必须同步加进本表**。漏加的后果是「该 id
/// 不被自检覆盖」（退化回 P2 前的状态），而不是误报——所以宁可多加。
pub const REQUIRED_PROMPT_IDS: &[&str] = &[
    ID_TITLE_OPTIMIZE,
    ID_TITLE_OPTIMIZE_DEEPSEEK,
    // P5 · 商品简介生成（field="description" 入口）
    ID_DESCRIPTION_GENERATE,
    ID_TITLE_OPTIMIZE_LEGACY,
    ID_ATTRIBUTE_FILL,
    ID_ATTRIBUTE_FALLBACK,
    ID_ATTRIBUTE_PARAMS,
    ID_CATEGORY_RECOMMEND,
    ID_CATEGORY_RECOMMEND_SOURCE,
    // P2 · 上下文化类目推荐（recommend_contextual）
    ID_CATEGORY_RECOMMEND_CONTEXTUAL,
    // 卖家后台俄语类目/属性映射（Seller API 被封的替代路径）
    ID_CATEGORY_MATCH_RU,
    ID_ATTRIBUTE_MAP_FILL,
    ID_REVIEW_SUMMARY,
    // AI 一键填充（型号名称 / 主题标签 / 分类要点）
    ID_META_FILL,
    // 一键 AI 优化全字段补全：rich_content / complex_attributes / keywords
    ID_ATTRIBUTE_RICH_CONTENT,
    ID_ATTRIBUTE_COMPLEX,
    ID_KEYWORDS_GEN,
    // P4 · 卖点图三段链（vision → reason → image）
    ID_SELLING_POINT_VISION,
    ID_SELLING_POINT_REASON,
    ID_SELLING_POINT_GEN,
];

/// [`builtin::USER_SELLING_POINT_VISION`] / [`builtin::USER_SELLING_POINT_REASON`]
/// 的占位符键名。与 [`VAR_FIELD`] 同理：让模板与调用方靠常量对齐，而非字面量巧合。
pub const VAR_NAME: &str = "name";
/// 见 [`VAR_NAME`]。
pub const VAR_CATEGORY: &str = "category";
/// 见 [`VAR_NAME`]。
pub const VAR_NOTES: &str = "notes";
/// 见 [`VAR_NAME`]。
pub const VAR_VISION_JSON: &str = "vision_json";
/// 见 [`VAR_NAME`]。
pub const VAR_IMAGE_PROMPT: &str = "image_prompt";
/// 见 [`VAR_NAME`]。
pub const VAR_NEGATIVE_PROMPT: &str = "negative_prompt";

/// prompt 适用的能力通道（对应 `ai.text` / `ai.vision` / `ai.image` 三路配置）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PromptCapability {
    Text,
    Vision,
    Image,
}

impl PromptCapability {
    /// 稳定字符串表示（用于日志与 DB 存储）。
    pub fn as_str(self) -> &'static str {
        match self {
            PromptCapability::Text => "text",
            PromptCapability::Vision => "vision",
            PromptCapability::Image => "image",
        }
    }

    /// 由字符串解析；无法识别时回落 [`PromptCapability::Text`]。
    ///
    /// 刻意不实现 `FromStr`：这里需要的是「永不失败的宽松解析」，
    /// 让一条脏 DB 数据不至于拖垮整个 registry 加载。
    pub fn parse(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "vision" => PromptCapability::Vision,
            "image" => PromptCapability::Image,
            _ => PromptCapability::Text,
        }
    }
}

/// prompt 的来源：内置常量，还是 DB 覆盖层。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PromptSource {
    /// 来自 [`BUILTIN_PROMPTS`]（编译期嵌入）。
    Builtin,
    /// 来自 `prompt_overrides` 表且 `enabled = 1`。
    DbOverride,
}

impl PromptSource {
    pub fn as_str(self) -> &'static str {
        match self {
            PromptSource::Builtin => "builtin",
            PromptSource::DbOverride => "db_override",
        }
    }
}

/// 一条 prompt 定义。
#[derive(Debug, Clone)]
pub struct Prompt {
    /// 单一主键。
    pub id: String,
    /// 适用能力通道。
    pub capability: PromptCapability,
    /// system 提示（可含 `{var}` 占位符）。
    pub system: String,
    /// user 内容模板（可含 `{var}` 占位符）。
    pub user_template: String,
    /// 采样温度；`None` 表示沿用传输层默认值。
    pub temperature: Option<f32>,
    /// 建议模型；`None` 表示沿用三路配置里的 `model`。
    pub model_hint: Option<String>,
    /// 版本号：内置恒为 1，DB 覆盖取该行 `version`。
    pub version: i64,
    /// 来源。
    pub source: PromptSource,
}

impl Prompt {
    /// 由静态定义构造（内置）。
    fn from_builtin(def: &BuiltinPromptDef) -> Self {
        Self {
            id: def.id.to_string(),
            capability: PromptCapability::parse(def.capability),
            system: def.system.to_string(),
            user_template: def.user_template.to_string(),
            temperature: def.temperature,
            model_hint: def.model_hint.map(|s| s.to_string()),
            version: 1,
            source: PromptSource::Builtin,
        }
    }
}

/// 渲染结果：system 与 user 分开返回（二者语义不同，不能拼成一坨）。
#[derive(Debug, Clone)]
pub struct RenderedPrompt {
    pub id: String,
    pub system: String,
    pub user: String,
    pub temperature: Option<f32>,
    pub model_hint: Option<String>,
    pub source: PromptSource,
}

/// Prompt 注册表：内置集 + DB 覆盖层。
///
/// # 查找顺序
///
/// `get(id)` → 先查覆盖层（存在且 `enabled = 1`）→ 否则回落内置集。
///
/// # 并发模型
///
/// - `builtin` 建好即只读，无锁；
/// - `overrides` 用 [`RwLock`] 保护，写只发生在启动/热更刷新时，读路径几乎无竞争；
/// - 返回 [`Arc<Prompt>`] 而非 `&Prompt`：覆盖层在锁后面，无法安全外借引用。
///   设计草案写的是 `Option<&Prompt>`，此处按 Rust 借用规则调整为 `Option<Arc<Prompt>>`，
///   语义一致且克隆开销为一次指针递增。
pub struct PromptRegistry {
    builtin: HashMap<&'static str, Arc<Prompt>>,
    overrides: RwLock<HashMap<String, Arc<Prompt>>>,
}

impl Default for PromptRegistry {
    fn default() -> Self {
        Self::new()
    }
}

impl PromptRegistry {
    /// 加载全部内置 prompt（不触库，因此可在任意上下文同步调用）。
    pub fn new() -> Self {
        let mut builtin: HashMap<&'static str, Arc<Prompt>> =
            HashMap::with_capacity(BUILTIN_PROMPTS.len());
        for def in BUILTIN_PROMPTS {
            if let Some(prev) = builtin.insert(def.id, Arc::new(Prompt::from_builtin(def))) {
                // 同一 id 注册两次是明确的编码错误：后者会静默覆盖前者，
                // 正是 P2 要消灭的「同一段 prompt 存在两份」问题。
                panic!(
                    "duplicated builtin prompt_id: {} (前一条 capability={})",
                    def.id,
                    prev.capability.as_str()
                );
            }
        }
        Self {
            builtin,
            overrides: RwLock::new(HashMap::new()),
        }
    }

    /// 只查内置集（启动自检用：DB 覆盖层不能作为「prompt 存在」的依据）。
    pub fn builtin_get(&self, id: &str) -> Option<Arc<Prompt>> {
        self.builtin.get(id).cloned()
    }

    /// 按查找顺序取 prompt：DB 覆盖层优先，回落内置集。
    pub fn get(&self, id: &str) -> Option<Arc<Prompt>> {
        if let Ok(guard) = self.overrides.read() {
            if let Some(p) = guard.get(id) {
                return Some(p.clone());
            }
        }
        self.builtin_get(id)
    }

    /// 取 prompt，缺失时给出**可定位**的错误（而非 `None` 被调用方吞掉）。
    pub fn require(&self, id: &str) -> AiResult<Arc<Prompt>> {
        self.get(id).ok_or_else(|| {
            AiError::Config(format!(
                "未注册的 prompt_id: {}（请检查 ai::prompt::builtin::BUILTIN_PROMPTS）",
                id
            ))
        })
    }

    /// 渲染 user 文本：把 `user_template` 里的 `{var}` 替换为 `vars` 中的值。
    pub fn render(&self, id: &str, vars: &HashMap<&str, &str>) -> AiResult<String> {
        let p = self.require(id)?;
        render_template(id, &p.user_template, vars)
    }

    /// 渲染 system 文本（部分 prompt 的变量落在 system 侧，如 `{schema}` / `{lang}`）。
    pub fn render_system(&self, id: &str, vars: &HashMap<&str, &str>) -> AiResult<String> {
        let p = self.require(id)?;
        render_template(id, &p.system, vars)
    }

    /// 一次性渲染 system + user，避免调用方查两次表。
    pub fn render_pair(&self, id: &str, vars: &HashMap<&str, &str>) -> AiResult<RenderedPrompt> {
        let p = self.require(id)?;
        Ok(RenderedPrompt {
            id: p.id.clone(),
            system: render_template(id, &p.system, vars)?,
            user: render_template(id, &p.user_template, vars)?,
            temperature: p.temperature,
            model_hint: p.model_hint.clone(),
            source: p.source,
        })
    }

    /// 内置 prompt 数量。
    pub fn builtin_len(&self) -> usize {
        self.builtin.len()
    }

    /// 当前生效的覆盖条数。
    pub fn override_len(&self) -> usize {
        self.overrides.read().map(|g| g.len()).unwrap_or(0)
    }

    /// 全部内置 `prompt_id`（顺序不保证，仅用于日志/诊断）。
    pub fn builtin_ids(&self) -> Vec<&'static str> {
        self.builtin.keys().copied().collect()
    }

    /// 用 `prompt_overrides` 表的行**整体替换**覆盖层缓存，返回生效条数。
    ///
    /// 规则：
    /// - 只接受 `enabled = 1` 的行（`enabled = 0` 等同于「回落内置」）；
    /// - `system` / `user_template` 为空时**继承内置值**，支持只覆盖其中一侧；
    /// - `capability` 继承同 id 的内置定义（覆盖层不改变能力通道归属）；
    /// - 未知 `prompt_id`（内置集里没有）同样接受，便于灰度新 prompt；
    ///   此类条目 capability 默认 `text`。
    pub fn apply_overrides(&self, rows: &[Value]) -> usize {
        let mut next: HashMap<String, Arc<Prompt>> = HashMap::new();

        for row in rows {
            let id = text_of(row.get("prompt_id"));
            if id.trim().is_empty() {
                continue;
            }
            let enabled = row.get("enabled").and_then(|v| v.as_i64()).unwrap_or(0);
            if enabled != 1 {
                continue;
            }

            let base = self.builtin_get(&id);
            let system = {
                let s = text_of(row.get("system"));
                if s.is_empty() {
                    base.as_ref().map(|b| b.system.clone()).unwrap_or_default()
                } else {
                    s
                }
            };
            let user_template = {
                let s = text_of(row.get("user_template"));
                if s.is_empty() {
                    base.as_ref()
                        .map(|b| b.user_template.clone())
                        .unwrap_or_default()
                } else {
                    s
                }
            };

            let prompt = Prompt {
                id: id.clone(),
                capability: base
                    .as_ref()
                    .map(|b| b.capability)
                    .unwrap_or(PromptCapability::Text),
                system,
                user_template,
                temperature: base.as_ref().and_then(|b| b.temperature),
                model_hint: base.as_ref().and_then(|b| b.model_hint.clone()),
                version: row.get("version").and_then(|v| v.as_i64()).unwrap_or(1),
                source: PromptSource::DbOverride,
            };
            next.insert(id, Arc::new(prompt));
        }

        let count = next.len();
        if let Ok(mut guard) = self.overrides.write() {
            *guard = next;
        } else {
            log::warn!("[AI][prompt] 覆盖层写锁获取失败，本次刷新跳过");
            return 0;
        }
        count
    }

    /// 列出 [`REQUIRED_PROMPT_IDS`] 中**内置集缺失**的 id。
    pub fn missing_required(&self) -> Vec<&'static str> {
        REQUIRED_PROMPT_IDS
            .iter()
            .copied()
            .filter(|id| self.builtin_get(id).is_none())
            .collect()
    }

    /// **启动自检**：业务代码引用的每个 `prompt_id` 都必须存在于内置集，否则 panic。
    ///
    /// 刻意只校验内置集：DB 覆盖层是可选的热更通道，不能让「表里恰好有一行」
    /// 掩盖「代码引用了一个根本没实现的 prompt」这一事实。
    ///
    /// # Panics
    ///
    /// 任一 required id 缺失即 panic，错误信息形如
    /// `missing required prompt_id: ozon.review.summary.v1`。
    pub fn assert_required(&self) {
        let missing = self.missing_required();
        if !missing.is_empty() {
            for id in &missing {
                log::error!("[AI][prompt] missing required prompt_id: {}", id);
            }
            panic!(
                "missing required prompt_id: {} （共 {} 个缺失；请在 ai::prompt::builtin::BUILTIN_PROMPTS 中补齐）",
                missing.join(", "),
                missing.len()
            );
        }
    }
}

/// 进程级 registry 单例。
static GLOBAL_REGISTRY: OnceLock<PromptRegistry> = OnceLock::new();

/// 取（并在首次调用时初始化并自检）进程级 prompt registry。
///
/// 首次调用会执行 [`PromptRegistry::assert_required`]——这正是「启动自检」的落点：
/// `AiModule` 装配时必然触达此处，任何漏抽的 prompt 都会在启动阶段炸掉。
pub fn registry() -> &'static PromptRegistry {
    GLOBAL_REGISTRY.get_or_init(|| {
        let reg = PromptRegistry::new();
        reg.assert_required();
        log::info!(
            "[AI][prompt] registry 就绪 | builtin={} required={} 全部校验通过",
            reg.builtin_len(),
            REQUIRED_PROMPT_IDS.len()
        );
        reg
    })
}

/// 从 `prompt_overrides` 表刷新覆盖层，返回生效条数。
///
/// 在应用启动时调用一次即可；后续如需热更，再次调用本函数即可整体换掉缓存。
/// 读库走 `spawn_blocking`，不会在 tokio worker 线程上阻塞（修的正是设计 §1.2 #5 那类问题）。
pub async fn refresh_overrides() -> usize {
    let rows = match tokio::task::spawn_blocking(crate::db::list_prompt_overrides).await {
        Ok(rows) => rows,
        Err(e) => {
            log::warn!(
                "[AI][prompt] 读取 prompt_overrides 失败（沿用内置 prompt）: {}",
                e
            );
            return 0;
        }
    };
    let n = registry().apply_overrides(&rows);
    if n > 0 {
        log::info!("[AI][prompt] 已加载 {} 条 DB 覆盖 prompt", n);
    }
    n
}

/// 覆盖层是否已发起过加载（保证 [`spawn_overrides_load`] 进程内只真正执行一次）。
static OVERRIDES_LOAD_STARTED: AtomicBool = AtomicBool::new(false);

/// **P3 收口项 A**：在同步上下文里把 `prompt_overrides` 载入覆盖层。
///
/// [`AiModule::new`](crate::ai::AiModule::new) 是同步函数，而
/// [`refresh_overrides`] 是 `async`，二者之间需要这层胶水。三条硬性约束：
///
/// 1. **幂等**：`AiModule` 每请求构造一次，但读库只在进程内做一次；
/// 2. **不阻塞装配**：后台 spawn 加载，装配路径零等待。加载完成前的调用命中
///    内置 prompt——这正是「回落内置」的期望行为；
/// 3. **容错**：无 tokio 运行时（同步单测、CLI 工具）时静默跳过，不 panic；
///    读库失败时 [`refresh_overrides`] 内部已吞掉错误，内置 prompt 继续生效。
///
/// 换言之：**热更通道故障绝不能让 AI 能力整体不可用**。
pub fn spawn_overrides_load() {
    let _ = spawn_overrides_load_with(&OVERRIDES_LOAD_STARTED);
}

/// [`spawn_overrides_load`] 的实现体，「是否已加载」标志由调用方注入。
///
/// 抽出参数纯粹是为了**可测**：单测各用各的标志位，不会因为共享一个进程级
/// 静态量而互相干扰（`cargo test` 默认多线程并发跑同一进程内的用例）。
///
/// 返回 `true` 表示本次真正发起了后台加载；`false` 表示已加载过、或当前无运行时。
fn spawn_overrides_load_with(started: &AtomicBool) -> bool {
    // CAS 而非 `load` + `store`：多个请求并发装配 AiModule 时只允许一个赢家。
    if started
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        return false;
    }

    // 无运行时（同步单测 / 非 tokio 宿主）时 `Handle::try_current` 返回 Err，
    // 直接跳过：内置 prompt 已经可用，覆盖层只是可选增强。
    match tokio::runtime::Handle::try_current() {
        Ok(handle) => {
            handle.spawn(async {
                let n = refresh_overrides().await;
                log::info!("[AI][prompt] 覆盖层加载完成 | 生效 {} 条", n);
            });
            true
        }
        Err(_) => {
            // 复位标志：当前没有运行时，但后续在 tokio 上下文里再次装配时应能补上。
            started.store(false, Ordering::SeqCst);
            log::debug!("[AI][prompt] 当前无 tokio 运行时，跳过 prompt_overrides 加载（沿用内置）");
            false
        }
    }
}

// ─────────────────────────── 模板渲染 ───────────────────────────

/// 从 DB 取出的列值转文本。
///
/// `db::to_json` 会把以 `{` / `[` 开头的文本列反序列化成 JSON `Value`，
/// 所以这里必须容忍非字符串形态，按原样序列化回去。
fn text_of(v: Option<&Value>) -> String {
    match v {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Null) | None => String::new(),
        Some(other) => other.to_string(),
    }
}

/// 判断 `{...}` 中的内容是否为占位符键名。
///
/// 只有 ASCII 字母/数字/下划线组成的短串才算占位符。这条规则让 prompt 里大量存在的
/// JSON 字面量（`{"pros": [...]}`、`{ "id": 属性ID }`）被原样保留，
/// 而不需要调用方写 `{{` 转义——迁移时才能做到与原文逐字一致。
fn is_placeholder_key(key: &str) -> bool {
    !key.is_empty() && key.len() <= 64 && key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// 单趟扫描替换 `{var}`。
///
/// 单趟的意义：替换进去的值**不会被再次扫描**，因此商品描述里出现 `{name}`
/// 之类的文本不会被二次替换成别的变量值。
///
/// 未在 `vars` 中提供的占位符会报错而非静默留空——静默留空正是这次要消灭的失败模式。
fn render_template(
    prompt_id: &str,
    template: &str,
    vars: &HashMap<&str, &str>,
) -> AiResult<String> {
    let mut out = String::with_capacity(template.len() + 64);
    let mut rest = template;

    loop {
        let open = match rest.find('{') {
            Some(i) => i,
            None => {
                out.push_str(rest);
                break;
            }
        };
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];

        match after.find('}') {
            Some(close) => {
                let key = &after[..close];
                if is_placeholder_key(key) {
                    match vars.get(key) {
                        Some(v) => out.push_str(v),
                        None => {
                            return Err(AiError::Config(format!(
                            "prompt 模板变量缺失: prompt_id={} 变量={{{}}}（调用方未提供该变量）",
                            prompt_id, key
                        )))
                        }
                    }
                } else {
                    // 非占位符（JSON 字面量等），原样保留大括号。
                    out.push('{');
                    out.push_str(key);
                    out.push('}');
                }
                rest = &after[close + 1..];
            }
            None => {
                // 没有配对的 '}'，剩余部分原样输出。
                out.push('{');
                out.push_str(after);
                break;
            }
        }
    }

    Ok(out)
}

#[cfg(test)]
mod tests_prompt;
