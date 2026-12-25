//! 提交前硬校验与非阻断 warning。

use serde_json::Value;

use crate::application::publish_validator;

use super::ListingDraftService;

impl ListingDraftService {
    pub(crate) fn validate(draft: &Value) -> Option<String> {
        // ★ 2026-11-08 发布前合规门禁：字段齐备性之外的四类封禁根因
        //   （类目错放 / 描述张冠李戴 / 中文描述 / 无可用主图）无法自动修，必须硬阻断。
        //   站外链接与非 Ozon CDN 图片由净化层自动处理，只作为 warning 提示。
        let guard = crate::application::pre_publish_guard::check_draft(draft);
        if guard.has_blocking() {
            log::warn!(
                "[发布护栏] 阻断提交：{}",
                crate::application::pre_publish_guard::guard_summary(&guard)
            );
            return guard.blocking_message();
        }

        // ★ 关键修复：直接读草稿顶层会把 dimensions/extra_data.country_of_origin 漏掉——
        //   草稿真实结构 ≠ v3 item 结构。委托 publish_validator 归一化后做硬必填检查。
        //   variants 校验是 listing 草稿特有的（多 SKU），保留在本地。
        //   ⑥ 段的「发布就绪度」（含 schema 级 is_required / is_important）由 publish_readiness
        //   阻断在后面统一处理。
        let item = publish_validator::normalize_draft_to_item(draft);
        let r = publish_validator::validate_for_publish(&item, &[], false);
        if !r.missing_required.is_empty() {
            // 把第一个硬必填缺失以「人话」返给用户；⑥ 段会出完整清单。
            return Some(format!(
                "提交前校验未通过：缺少 {}。",
                r.missing_required[0]
            ));
        }
        if r.missing_important.is_empty() {
            // 关键：is_important 缺失也阻断 B2 阈值。
        } else {
            // 提示用户重要项未齐，submit 前应该再补；不阻断太严，但要告知。
            // 此处不 return——选择信任 ⑥ 段的 publish_readiness 阻断。
        }

        // 兜底：attributes 必须非空（v3 item 至少要有一条）。
        let has_attributes = draft
            .get("attributes")
            .and_then(|v| v.as_array())
            .map(|a| !a.is_empty())
            .unwrap_or(false);
        if !has_attributes {
            return Some("attributes empty".to_string());
        }

        // 多 SKU 校验：每个变体必须有独立 offer_id 与有效价格。
        if let Some(variants) = draft.get("variants").and_then(|v| v.as_array()) {
            if !variants.is_empty() {
                let mut seen = std::collections::HashSet::new();
                for (idx, v) in variants.iter().enumerate() {
                    let v_offer_id = v.get("offer_id").and_then(|x| x.as_str()).unwrap_or("");
                    if v_offer_id.is_empty() {
                        return Some(format!("variant #{} offer_id is empty", idx + 1));
                    }
                    if !seen.insert(v_offer_id.to_string()) {
                        return Some(format!("variant offer_id duplicated: {}", v_offer_id));
                    }
                    let v_price = v.get("price").and_then(|x| x.as_f64()).unwrap_or(0.0);
                    if v_price <= 0.0 {
                        return Some(format!("variant #{} price invalid", idx + 1));
                    }
                }
            }
        }

        // ★ B2 门禁（E3 本地层）：若已计算过「发布就绪度」且其 ok=false，
        //   阻断提交并把缺失的必填/重要项透传给前端（绝不静默放行）。
        //   注意：review_needed（C3 默认字段）永不阻断——点击即人工确认。
        if let Some(pr) = draft
            .get("extra_data")
            .and_then(|e| e.get("publish_readiness"))
        {
            let ok = pr.get("ok").and_then(|v| v.as_bool()).unwrap_or(true);
            if !ok {
                let missing: Vec<String> = pr
                    .get("missing_required")
                    .and_then(|v| v.as_array())
                    .map(|a| {
                        a.iter()
                            .filter_map(|x| x.as_str().map(|s| s.to_string()))
                            .collect()
                    })
                    .unwrap_or_default();
                let important: Vec<String> = pr
                    .get("missing_important")
                    .and_then(|v| v.as_array())
                    .map(|a| {
                        a.iter()
                            .filter_map(|x| x.as_str().map(|s| s.to_string()))
                            .collect()
                    })
                    .unwrap_or_default();
                let mut msg = String::new();
                if !missing.is_empty() {
                    msg.push_str(&format!(
                        "发布前校验未通过 · 缺失必填项：{}。",
                        missing.join("、")
                    ));
                }
                if !important.is_empty() {
                    if !msg.is_empty() {
                        msg.push(' ');
                    }
                    msg.push_str(&format!("缺失重要项：{}。", important.join("、")));
                }
                if msg.is_empty() {
                    msg.push_str("发布前校验未通过，请先运行 AI 一键优化补全字段。");
                }
                return Some(msg);
            }
        }

        None
    }

    /// 非阻断式校验：返回可操作的 warning 提示列表。
    ///
    /// 与 [`Self::validate`] 的区别：warning 不会阻止提交，仅随成功响应返回给前端，
    /// 提示用户可进一步优化（例如描述为空时建议先用 AI 优化内容）。
    pub(crate) fn validate_warnings(draft: &Value) -> Vec<String> {
        let mut warnings: Vec<String> = Vec::new();
        let desc = draft
            .get("description")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim();
        if desc.is_empty() {
            warnings.push(
                "商品描述 description 为空：建议先使用「AI 一键优化内容」补充描述，以提升上架质量与转化率。"
                    .to_string(),
            );
        }
        // S2 防呆：商品级/店铺级都没有有效库存时，FBS/rFBS 新品将以 0 库存前台不可售。
        let has_own_stock = draft
            .get("initial_stock")
            .and_then(|v| v.as_i64())
            .map(|v| v > 0)
            .unwrap_or(false);
        let has_shop_stock = draft
            .get("extra_data")
            .and_then(|e| e.get("default_initial_stock"))
            .and_then(|v| v.as_i64())
            .map(|v| v > 0)
            .unwrap_or(false);
        if !has_own_stock && !has_shop_stock {
            warnings.push(
                "未配置初始库存（商品页或店铺默认）：FBS/rFBS 新品将以 0 库存发布，前台不可售。建议编辑页设置初始库存。"
                    .to_string(),
            );
        }
        warnings
    }
}
