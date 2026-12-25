//! Ozon 提交前的属性守卫与原产国解析。

use serde_json::{json, Value};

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

/// 最小可提交属性集：当属性守卫剥离掉全部 AI 降级产物后，attributes 为空——
/// 若原样发给 Ozon 会被拒（"attributes empty"），且本地校验看到的是剥离前的非空数组，
/// 形成「校验通过但发布失败」的死锁（S1 修复）。
///
/// 用两个跨类目通用的必填属性兜底：brand(85) + country(4389)。
/// 只提交纯文本 `value`，**不带 dictionary_value_id**——字典值 ID 跨类目不稳定，
/// 硬塞实测值会触发 `error_attribute_values_out_of_range`（见 ozon_content.rs 注释）。
pub(crate) fn minimal_submit_attributes(draft: &Value) -> Vec<Value> {
    let brand = draft
        .get("brand")
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .or_else(|| {
            draft
                .get("characteristics_mapped")
                .and_then(|m| m.get("brand"))
                .and_then(|v| v.as_str())
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
        })
        .unwrap_or_else(|| "Нет бренда".to_string());

    let country = draft
        .get("country_of_origin")
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "Китай".to_string());

    vec![
        json!({
            "id": 85,
            "complex_id": 0,
            "values": [{ "value": brand }]
        }),
        json!({
            "id": 4389,
            "complex_id": 0,
            "values": [{ "value": country }]
        }),
    ]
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
