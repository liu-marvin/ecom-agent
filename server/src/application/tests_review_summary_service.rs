//! `review_summary_service.rs` 中 `mod tests` 的测试代码。
//!
//! 从生产文件抽出，避免实现与测试混排；模块内 `use super::*;` 指向原生产模块，
//! 语义与抽出前一致。

use super::*;
use crate::ai::prompt::builtin::SYSTEM_REVIEW_SUMMARY;
use serde_json::Value;

// ── P3 收口项 C：system + user 均出自 registry ──

/// 契约：system 取自内置 prompt，user 由 `USER_REVIEW_SUMMARY`（`{reviews}`）
/// 渲染而来，结果必须等于 P3 前直接传的 `joined` 原文。
#[test]
fn test_build_summary_request_pulls_both_sides_from_registry() {
    let joined = "很好用\n---\n有点重";
    let req = build_summary_request(joined).expect("内置 prompt 必然存在");
    assert_eq!(
        req.system.as_deref(),
        Some(SYSTEM_REVIEW_SUMMARY),
        "system 必须取自 registry"
    );
    assert_eq!(req.original, joined, "user 渲染结果应与 P3 前逐字一致");
    assert_eq!(req.field, FIELD_REVIEW_SUMMARY);
}

/// 评论原文里的大括号（买家爱写「{好评}」）不得触发二次替换。
#[test]
fn test_build_summary_request_keeps_braces_in_reviews() {
    let joined = "包装写着{赠品}\n---\n还行";
    assert_eq!(build_summary_request(joined).unwrap().original, joined);
}

/// system 必须要求返回 pros/cons JSON——`extract_summary` 的解析依赖这一点。
#[test]
fn test_summary_system_prompt_demands_pros_cons_json() {
    let system = build_summary_request("x")
        .unwrap()
        .system
        .unwrap_or_default();
    assert!(system.contains(r#"{"pros": ["优点1", "优点2"], "cons": ["缺点1", "缺点2"]}"#));
}

#[test]
fn test_extract_json_markdown_pros_cons() {
    let text = "```json\n{\"pros\":[\"续航长\"],\"cons\":[\"充电慢\"]}\n```";
    let s = ReviewSummaryService::extract_json(text);
    assert!(
        s.contains('{') && s.contains('}'),
        "应提取出含 {{}} 的 JSON 文本: {}",
        s
    );
    let parsed: Value = serde_json::from_str(&s).expect("提取结果应为合法 JSON");
    assert_eq!(parsed["pros"][0].as_str(), Some("续航长"));
    assert_eq!(parsed["cons"][0].as_str(), Some("充电慢"));
}
