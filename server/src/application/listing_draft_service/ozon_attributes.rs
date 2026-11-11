//! Ozon 提交前的属性守卫与原产国解析。

use serde_json::Value;

/// 提交前属性守卫：先绑定真 ID（含按名称绑回），再剥离仍未绑定的 AI 降级产物。
///
/// `draft.attributes` 可能混入 AI 降级产物（id=-1/-2…、`_fallback: true`），
/// Ozon 对 id<=0 直接拒，原样透传必然失败。放在提交前而非草稿生成时，
/// 是因为 AI 填充（⑤ 段）晚于草稿创建写入 attributes。
pub(crate) fn guard_attributes(draft: &Value, offer_id: &str) -> Vec<Value> {
    let raw: Vec<Value> = draft
        .get("attributes")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let (bound, stat) = crate::application::fixed_attribute_binder::bind(draft, &raw);
    let out = crate::application::fixed_attribute_binder::strip_unbound(&bound);
    if stat.unbound > 0 {
        log::warn!(
            "[属性守卫] offer_id={} 剥离 {} 条未绑定属性（id<=0 且无法按名称绑回），\
             保留 {} 条可提交（固定ID {} / 名称绑回 {} / 原有 {}）。\
             未绑定原因：类目未确定或属性词典未拉取，AI 降级产物无 Ozon 属性 ID。",
            offer_id,
            stat.unbound,
            out.len(),
            stat.bound_fixed,
            stat.bound_by_name,
            stat.kept
        );
    }
    out
}

/// 原产国：草稿顶层 → extra_data → extra_data.commercial，缺省「中国」。
///
/// Ozon 必填；跨境 1688 → Ozon 场景下没有别的合理默认。
pub(crate) fn resolve_country_of_origin(draft: &Value, commercial: &Value) -> String {
    let pick = |v: Option<&Value>| {
        v.and_then(|x| x.as_str())
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
    };
    pick(draft.get("country_of_origin"))
        .or_else(|| {
            pick(
                draft
                    .get("extra_data")
                    .and_then(|e| e.get("country_of_origin")),
            )
        })
        .or_else(|| pick(commercial.get("country_of_origin")))
        .unwrap_or_else(|| "中国".to_string())
}
