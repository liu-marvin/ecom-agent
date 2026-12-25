//! AI 补全段的型号、标签、要点、描述与富内容写回。

use serde_json::{json, Value};

use crate::application::listing_optimize_service as optimize;
use crate::application::meta_fill_service::contains_cjk;

use super::ListingDraftService;

impl ListingDraftService {
    /// ⑤ meta 补全写回：基础字段 → 简介/描述 → JSON 富内容。
    pub(crate) fn apply_meta_result(body: &mut Value, run: &optimize::ListingOptimizeRun) {
        Self::apply_meta_basics(body, run);
        Self::apply_meta_description(body, run);
        Self::apply_meta_rich_content(body, run);
    }

    /// meta 基础字段：型号名称 / 主题标签 / 要点。
    ///
    /// 统一 fill-if-empty 策略，不覆盖用户已填内容；
    /// 唯一例外是 bullets：存量含中文（旧版 【卖点】 包装）时强制替换。
    fn apply_meta_basics(body: &mut Value, run: &optimize::ListingOptimizeRun) {
        let Some(meta) = run.complete_output.get("meta").filter(|v| v.is_object()) else {
            return;
        };

        let model_have = body
            .get("model_name")
            .and_then(|v| v.as_str())
            .map(|s| !s.trim().is_empty())
            .unwrap_or(false);
        if !model_have {
            if let Some(mn) = meta.get("model_name").and_then(|v| v.as_str()) {
                if !mn.trim().is_empty() {
                    body["model_name"] = json!(mn.trim());
                }
            }
        }

        let tags_have = body
            .get("subject_tags")
            .and_then(|v| v.as_array())
            .map(|a| !a.is_empty())
            .unwrap_or(false);
        if !tags_have {
            if let Some(tags) = meta.get("theme_tags").and_then(|v| v.as_array()) {
                if !tags.is_empty() {
                    body["subject_tags"] = json!(tags);
                }
            }
        }

        let cur_bullets = body
            .get("bullets")
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default();
        let bullets_bad = cur_bullets.is_empty()
            || cur_bullets
                .iter()
                .any(|b| b.as_str().map(contains_cjk).unwrap_or(false));

        if bullets_bad {
            if let Some(bl) = meta.get("bullets").and_then(|v| v.as_array()) {
                let lines: Vec<String> = bl
                    .iter()
                    .filter_map(|b| {
                        let text = b.get("text").and_then(|v| v.as_str())?.trim();
                        if text.is_empty() {
                            return None;
                        }
                        let label = bullet_type_label_ru(
                            b.get("type").and_then(|v| v.as_str()).unwrap_or(""),
                        );
                        Some(format!("{} — {}", label, text))
                    })
                    .collect();
                if !lines.is_empty() {
                    body["bullets"] = json!(lines);
                }
            }
        }
    }

    /// 简介 / 描述：存量为空、或含 CJK（典型是 1688 中文原文污染）时采用 ⑤ 段俄语简介。
    ///
    /// CJK 检测是 Ozon 后台的硬性合规要求：杜绝【平台活动】【卖点】等中文段落出现在上架文案里。
    fn apply_meta_description(body: &mut Value, run: &optimize::ListingOptimizeRun) {
        let desc_have = body
            .get("description")
            .and_then(|v| v.as_str())
            .map(|s| {
                let trimmed = s.trim();
                !trimmed.is_empty() && !contains_cjk(trimmed)
            })
            .unwrap_or(false);
        if desc_have {
            return;
        }
        if let Some(d) = run
            .complete_output
            .get("description")
            .and_then(|v| v.as_str())
        {
            let trimmed = d.trim();
            if !trimmed.is_empty() && !contains_cjk(trimmed) {
                body["description"] = json!(trimmed);
            }
        }
    }

    /// JSON 富内容：为空时采用 ⑤ 段生成结果（图片 + 描述 + 属性的结构化详情）。
    fn apply_meta_rich_content(body: &mut Value, run: &optimize::ListingOptimizeRun) {
        let rich_have = body
            .get("rich_content")
            .map(|v| {
                v.as_array().map(|a| !a.is_empty()).unwrap_or(false)
                    || v.as_str().map(|s| !s.trim().is_empty()).unwrap_or(false)
            })
            .unwrap_or(false);
        if rich_have {
            return;
        }
        if let Some(rc) = run.complete_output.get("rich_content") {
            if rc.as_array().map(|a| !a.is_empty()).unwrap_or(false) {
                body["rich_content"] = rc.clone();
            }
        }
    }
}

/// bullets 分类 type → 俄文行内标签（与前端 `META_BULLET_TYPE_LABELS` 一致）。
///
/// 上架文案绝不出现中文：type 前缀用俄语单词 + ASCII 破折号拼接，
/// 运营在 textarea 里仍能一眼看出分类（продажа=卖点 / преимущество=优势 / аудитория=目标人群）。
pub(crate) fn bullet_type_label_ru(btype: &str) -> &'static str {
    match btype {
        "selling_point" => "продажа",
        "advantage" => "преимущество",
        "target_audience" => "аудитория",
        _ => "продажа",
    }
}
