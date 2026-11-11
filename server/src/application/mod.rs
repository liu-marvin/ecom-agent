//! M2 应用服务层（用例编排）。
//!
//! 本模块承载原 `lib.rs` 上帝模块按用例拆分后的全部服务。本文件集中放置各服务
//! 共享的辅助函数（`now_str`/`f`/`round2`/`s`/`json_or_string`/`normalize_target_urls`）
//! 与统一的错误约定，并声明各服务子模块。
use chrono::Local;
use serde_json::Value;

/// 统一结果类型（未来 M1 阶段可改为 `Result<Value, AppError>` 再在 `main.rs` 序列化）。
/// 本次各服务仍直接返回 `Value`，shim 透传，故仅作约定占位。
pub type AppResult = Result<Value, String>;

/// 当前本地时间字符串（格式 `YYYY-MM-DD HH:MM:SS`）。
pub fn now_str() -> String {
    Local::now().format("%Y-%m-%d %H:%M:%S").to_string()
}

/// 从 JSON 对象按 key 取 f64，缺省 0.0。
pub fn f(v: &Value, k: &str) -> f64 {
    v.get(k).and_then(|x| x.as_f64()).unwrap_or(0.0)
}

/// 四舍五入保留两位小数。
pub fn round2(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

/// 从 JSON 对象按 key 取字符串，缺省空串。
pub fn s(v: &Value, k: &str) -> String {
    v.get(k).and_then(|x| x.as_str()).unwrap_or("").to_string()
}

/// 把字符串或对象按 key 解析：若为 JSON 字符串则尝试反序列化，否则返回原值。
pub fn json_or_string(v: &Value, k: &str) -> Value {
    match v.get(k) {
        Some(Value::String(s)) => serde_json::from_str(s).unwrap_or(Value::String(s.clone())),
        Some(other) => other.clone(),
        None => Value::Null,
    }
}

/// 判断一段「描述」是否只是链接（伪描述），是则视为无效。
///
/// 背景：Ozon 页面 states 里大量 widget 带 `text` 字段，其中分享/锚点类 widget 的
/// `text` 就是商品自身的绝对 URL。探针一旦命中，`collected_products.description`
/// 会被写成 `https://www.ozon.ru/product/<slug>-<sku>/?_bctx=…`，草稿的「简介/描述」
/// 就变成一串链接（真实事故：sku 1432504525 / 5792081929 的 description 均为 URL）。
///
/// 探针侧已做过滤，这里是落库前的最后一道闸：宁可留空，也不把链接当正文写进库。
pub fn is_url_like(text: &str) -> bool {
    let t = text.trim();
    if t.is_empty() {
        return true;
    }
    let lower = t.to_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") || lower.starts_with("www.") {
        return true;
    }
    if lower.starts_with("mailto:") || lower.starts_with("tel:") {
        return true;
    }
    let single_line = !t.contains(char::is_whitespace);
    // 单行站内相对路径：/product/xxx/、/category/xxx/
    if single_line
        && t.starts_with('/')
        && t[1..]
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_' || c == '/')
    {
        return true;
    }
    // 单行且含 Ozon 域名/图床域名（裸串、无协议）
    if single_line
        && ["ozon.ru", "ozon.com", "ozonstatic", "ozonusercontent", "ozon.kz", "ozon.by"]
            .iter()
            .any(|d| lower.contains(d))
    {
        return true;
    }
    false
}

/// 判断一段「描述」是否只是噪音，是则不应写进 `description`。
///
/// 实测（同批三个商品，描述区都只有图片、没有正文）探针会抓到四类垃圾：
/// - `https://www.ozon.ru/product/<slug>-<sku>/?_bctx=…`（分享按钮的 `text`）
/// - `{"name":"cms.header","component":"header","id":7278143,…}`（widget 配置对象）
/// - `{"@context":"http://schema.org","@type":"Product",…}`（JSON-LD 整块）
/// - 商品标题 + Ozon SEO 购买后缀（`… купить на OZON по низкой цене (2109087348)`）
/// - 商品标题本身（或标题的前缀截断）
///
/// 判据按「宁可留空」设计：真描述是自然语言句子，不会以 JSON 起始符开头，
/// 也不带 Ozon 自己的营销后缀。`title_hint` 传空串时跳过标题比对（调用方拿不到标题时）。
pub fn is_noise_description(text: &str, title_hint: &str) -> bool {
    let t = text.trim();
    if is_url_like(t) {
        return true;
    }
    // widget 配置 JSON / JSON-LD：`{...}` / `[...]` 且能被 JSON 解析
    let starts_structural = t.starts_with('{') || t.starts_with('[');
    if starts_structural && serde_json::from_str::<Value>(t).is_ok() {
        return true;
    }
    // Ozon 页面自身的营销/SEO 文案（页面 <title>、og:title、分享预览文本）
    let lower = t.to_lowercase();
    const SEO_MARKERS: [&str; 6] = [
        "купить на ozon",
        "по низкой цене",
        "купить по низкой",
        "ozon по низкой",
        // 「扫码下载 App」横幅（sku 4176908568）：整句是 UI 引导语，不是商品正文。
        "наведите камеру",
        "скачайте бесплатное приложение",
    ];
    if SEO_MARKERS.iter().any(|m| lower.contains(m)) {
        return true;
    }
    // Ozon 类目 SEO 横幅：`Товары для <类目> из Китая/<面包屑路径>/<叶子类目>`
    // （sku 4314568789）。它是类目导航文案，不是商品正文。
    if lower.starts_with("товары для ") && lower.contains("из китая/") {
        return true;
    }
    // 标题当描述：去空白 + 小写后比较。
    //
    // 只判「描述 == 标题」与「标题以描述开头」（探针把标题截断那次）。
    // **不能**反向判 `描述以标题开头` —— Ozon 真实描述经常第一句就是商品标题，
    // 那样会把正常描述误杀（case：`Сборная модель танка Королевский Тигр …` 开头的正文）。
    let norm = |s: &str| {
        s.split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .to_lowercase()
    };
    let nt = norm(t);
    let nh = norm(title_hint);
    if !nh.is_empty() && (nt == nh || nh.starts_with(&nt)) {
        return true;
    }
    false
}

/// 将前端传入的目标 URL 统一转换为 JSON 字符串数组。
/// 支持数组、JSON 字符串、换行/逗号分隔的纯文本以及空值。
pub fn normalize_target_urls(v: &Value) -> String {
    match v {
        Value::Array(arr) => {
            let urls: Vec<String> = arr
                .iter()
                .filter_map(|x| x.as_str().map(|s| s.trim().to_string()))
                .filter(|s| !s.is_empty())
                .collect();
            serde_json::to_string(&urls).unwrap_or_else(|_| "[]".to_string())
        }
        Value::String(s) => {
            // 先尝试按 JSON 数组解析
            if let Ok(arr) = serde_json::from_str::<Vec<String>>(s) {
                let urls: Vec<String> = arr
                    .into_iter()
                    .map(|x| x.trim().to_string())
                    .filter(|x| !x.is_empty())
                    .collect();
                return serde_json::to_string(&urls).unwrap_or_else(|_| "[]".to_string());
            }
            // 否则按换行或逗号分隔处理
            let urls: Vec<String> = s
                .split(|c| c == '\n' || c == ',')
                .map(|x| x.trim().to_string())
                .filter(|x| !x.is_empty())
                .collect();
            serde_json::to_string(&urls).unwrap_or_else(|_| "[]".to_string())
        }
        _ => "[]".to_string(),
    }
}

pub mod ai_service;
pub mod app_config_service;
pub mod attribute_fill_service;
pub mod category_mapping_service;
/// 启动补种：运行库类目表为空时从随包只读库回填（打包后旧空库自愈）。
pub mod category_seed_service;
pub mod category_resolver;
pub mod characteristics_map;
pub mod collection_enricher;
pub mod collection_orchestrator;
pub mod commission_service;
pub mod config_migration;
pub mod config_service;
pub mod enrichment_orchestrator;
pub mod exchange_service;
/// 用系统默认浏览器打开外部链接（Tauri IPC 之外的确定兜底路径）。
pub mod external_browser;
pub mod fixed_attribute_binder;
pub mod listing_draft_service;
/// P3：一键 AI 优化 4 段编排（unify 端点）。
pub mod listing_optimize_service;
pub mod listing_service;
pub mod logistics_service;
/// AI 一键填充（型号名称 / 主题标签 / 分类要点）。
pub mod meta_fill_service;
/// P1：Ozon 类目树后台同步服务。
pub mod ozon_category_sync_service;
/// Ozon 反馈响应纯解析（无 IO，可单测）。
pub mod ozon_feedback_parse;
/// OGL / rFBS carriage 发运单：人工触发的创建/确认/取消与只读查询。
pub mod ozon_carriage_service;
/// 上架后反馈回写：四路拉取、合并、定时/手动同步、权限体检。
pub mod ozon_feedback_service;
/// FBS / rFBS 仓库列表与库存设置。
pub mod ozon_warehouse_service;
/// 跟卖报价分布（最低/P25/P50/均值 × 跨境/本地）统计与核价基准解析。
pub mod offer_stats;
/// PDP 详情页按需深度采集（补齐价格体系/卖家/库存/变体等列表页拿不到的字段）。
pub mod pdp_field_service;
pub mod pricing_service;
/// 一键 AI 优化全字段补全：发布前本地校验器（B2 / C3 / E3 本地层）。
pub mod pre_publish_guard;
pub mod publish_validator;
pub mod review_summary_service;
/// P4：卖点图三段链（Vision → Reason → Image）用例编排。
pub mod selling_point_image_service;
pub mod shop_service;
pub mod sourcing_service;
pub mod task_service;
/// 从 `sourcing_service` 拆出的定价 / 利润 / 运费纯计算（无 DB 副作用，可单测）。
pub mod profit_calc;

#[cfg(test)]
mod tests_application;
