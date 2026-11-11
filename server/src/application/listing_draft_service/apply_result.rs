//! 将 AI 优化各段结果写回上架草稿。

use serde_json::{json, Value};

use crate::application::listing_optimize_service as optimize;
use crate::application::now_str;
use crate::persistence::repositories::listing_draft_repository::{
    ListingDraftRepository, RusqliteListingDraftRepository,
};
use crate::persistence::repositories::ozon_description_category_repository::OzonDescriptionCategoryRepository;

use super::ListingDraftService;

/// P3 · params 段写回的 15 个补充参数字段（§7.3）。
const OPTIMIZE_PARAMS_FIELDS: &[&str] = &[
    "target_audience",
    "shelf_life_days",
    "warranty_period",
    "configuration",
    "product_weight_g",
    "items_per_package",
    "original_factory_quantity",
    "uei_quantity",
    "material",
    "group_name",
    "country_of_origin",
    "child_min_age",
    "child_max_age",
    "tnved_code",
    "dangerous_goods_class",
];

impl ListingDraftService {
    /// P3 · 把一键 AI 优化的成功/部分成功段结果写回 draft（§7.4 写回策略）。
    ///
    /// 只写 `status=success` 或 `status=partial` 的段：
    /// - vision 段 success → `name` 更新为俄文标题（keywords 拼接）+ extra_data.ai_listing_optimization 缓存；
    /// - category 段 success → `description_category_id` + `type_id` 取 candidates[0]；
    /// - attributes 段 success/partial → `attributes` + `complex_attributes` 覆盖；
    /// - params 段 success → 15 字段写回顶层（非核心字段由 repository 自动归入 extra_data）。
    ///
    /// 统一经 [`Self::update`] 持久化（extra_data JSON 列自动 round-trip）。
    pub async fn apply_optimization_result(
        draft_id: i64,
        run: &optimize::ListingOptimizeRun,
    ) -> Result<(), String> {
        if draft_id <= 0 {
            return Err("draft_id 无效".to_string());
        }
        let current = match RusqliteListingDraftRepository::get(draft_id).await {
            Ok(Some(v)) => v,
            _ => return Err(format!("draft 不存在: {}", draft_id)),
        };

        let mut body = current.clone();
        Self::strip_managed_fields(&mut body);

        Self::apply_vision_result(&mut body, run);
        Self::apply_category_result(&mut body, run);
        Self::apply_attributes_result(&mut body, run);
        Self::apply_params_result(&mut body, run);
        Self::ensure_publish_required(&mut body);
        Self::apply_meta_result(&mut body, run);

        // 经 update 持久化（extra_data round-trip）。
        let res = Self::update(draft_id, &body).await;
        if res.get("ok").and_then(|v| v.as_bool()).unwrap_or(false) {
            Ok(())
        } else {
            Err(res
                .get("error")
                .and_then(|v| v.as_str())
                .unwrap_or("写回 draft 失败")
                .to_string())
        }
    }

    /// 移除不可写回的管理字段，避免被 collect_extra_data 收进 extra_data。
    fn strip_managed_fields(body: &mut Value) {
        if let Some(obj) = body.as_object_mut() {
            for key in [
                "id",
                "created_at",
                "updated_at",
                "status",
                "error_message",
                "variants",
            ] {
                obj.remove(key);
            }
        }
    }

    /// ① vision 段写回：俄文标题（关键词前 3 个拼接）+ AI 优化缓存。
    fn apply_vision_result(body: &mut Value, run: &optimize::ListingOptimizeRun) {
        if run.vision_status != optimize::STATUS_SUCCESS {
            return;
        }
        let title_ru = run
            .vision_json
            .get("keywords")
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|x| x.as_str())
                    .filter(|s| !s.is_empty())
                    .take(3)
                    .collect::<Vec<_>>()
                    .join(" ")
            })
            .filter(|s| !s.is_empty())
            .unwrap_or_default();
        if !title_ru.is_empty() {
            body["name"] = json!(title_ru);
        }
        let mut cache = json!({});
        for key in ["selling_points", "advantages", "keywords", "audience"] {
            if let Some(v) = run.vision_json.get(key) {
                cache[key] = v.clone();
            }
        }
        cache["vision_json"] = run.vision_json.clone();
        cache["trace_id"] = json!(run.trace_id);
        cache["optimized_at"] = json!(now_str());
        body["ai_listing_optimization"] = cache;
    }

    /// ② category 段写回（candidates[0]），并在 type_id 缺失时从本地类目树反查兜底。
    ///
    /// Ozon 上架要求 type_id 与 description_category_id 配对，否则提交会被拒。
    /// 仅当 description_category_id 已确定且 type_id 仍为 0 时触发；
    /// 查询失败（类目树未同步）静默跳过。
    fn apply_category_result(body: &mut Value, run: &optimize::ListingOptimizeRun) {
        if run.category_status == optimize::STATUS_SUCCESS {
            if let Some(c0) = run
                .category_output
                .get("candidates")
                .and_then(|v| v.as_array())
                .and_then(|a| a.first())
            {
                if let Some(cid) = c0.get("description_category_id").and_then(|v| v.as_i64()) {
                    if cid > 0 {
                        body["description_category_id"] = json!(cid);
                    }
                }
                if let Some(tid) = c0.get("type_id").and_then(|v| v.as_i64()) {
                    if tid > 0 {
                        body["type_id"] = json!(tid);
                    }
                }
            }
        }

        if body.get("type_id").and_then(|v| v.as_i64()).unwrap_or(0) != 0 {
            return;
        }
        let Some(cid) = body
            .get("description_category_id")
            .and_then(|v| v.as_i64())
            .filter(|x| *x > 0)
        else {
            return;
        };
        if let Ok(Some(row)) = OzonDescriptionCategoryRepository::from_global().find_by_id(cid) {
            if let Some(tree_tid) = row.get("type_id").and_then(|v| v.as_i64()) {
                if tree_tid > 0 {
                    body["type_id"] = json!(tree_tid);
                }
            }
        }
    }

    /// ③ attributes 段写回（success / partial）：属性、复合属性、富媒体、搜索词。
    fn apply_attributes_result(body: &mut Value, run: &optimize::ListingOptimizeRun) {
        let attr_status = run.attributes_status.as_str();
        if attr_status != optimize::STATUS_SUCCESS && attr_status != optimize::STATUS_PARTIAL {
            return;
        }

        if let Some(attrs) = run.attributes_output.get("attributes") {
            // ★ 剔除 id<=0 的占位属性：fallback 路径会产出 `{id: -1, complex_id: 0, _fallback: true}`，
            //   这种"假占位"对 Ozon 上传无效（API 会用 400 拒）。不剔除就会「明明有属性
            //   却全部报错」——用户无法分辨哪些是真属性哪些是占位。
            let cleaned: Vec<Value> = attrs
                .as_array()
                .map(|arr| {
                    arr.iter()
                        .filter(|a| {
                            a.get("id")
                                .and_then(|v| v.as_i64())
                                .map(|id| id > 0)
                                .unwrap_or(true)
                        })
                        .cloned()
                        .collect::<Vec<Value>>()
                })
                .unwrap_or_default();
            if cleaned.is_empty() && attrs.as_array().map(|a| !a.is_empty()).unwrap_or(false) {
                log::warn!(
                    "[AI Listing] ③ 段产出全部为 id<=0 占位，已剔除；attributes 留空走发布校验"
                );
            }
            body["attributes"] = json!(cleaned);
        }
        if let Some(ca) = run.attributes_output.get("complex_attributes") {
            body["complex_attributes"] = ca.clone();
        }
        // 富媒体详情：仅在非空时写回——③ 降级路径会返回 []，无条件覆盖会清掉已有富内容。
        if let Some(rc) = run.attributes_output.get("rich_content") {
            let non_empty = rc.as_array().map(|a| !a.is_empty()).unwrap_or(false)
                || rc.as_str().map(|s| !s.trim().is_empty()).unwrap_or(false);
            if non_empty {
                body["rich_content"] = rc.clone();
            }
        }
        if let Some(kw) = run.attributes_output.get("keywords") {
            body["keywords"] = kw.clone();
        }
    }

    /// ④ params 段写回：15 个补充参数字段（非核心字段自动进 extra_data）。
    fn apply_params_result(body: &mut Value, run: &optimize::ListingOptimizeRun) {
        if run.params_status != optimize::STATUS_SUCCESS {
            return;
        }
        for key in OPTIMIZE_PARAMS_FIELDS {
            if let Some(v) = run.params_output.get(*key) {
                if !v.is_null() {
                    body[*key] = v.clone();
                }
            }
        }
    }

    /// ⑤ 发布必填兜底（「AI 一键优化」= 参数全部补齐，手动仅在 AI 失败时兜底）：
    ///
    /// - barcode 为空 → 生成 EAN-13 店内码（前缀 200，Ozon 接受纯数字条码）；
    /// - vat 缺失（null/空串/非数字）→ 默认 20（店铺默认税率）。税率是商业决策，
    ///   自动填充后打 `vat_auto_filled` 标记，用户可手动改。
    fn ensure_publish_required(body: &mut Value) {
        let barcode_empty = body
            .get("barcode")
            .and_then(|v| v.as_str())
            .map(|s| s.trim().is_empty())
            .unwrap_or(true);
        if barcode_empty {
            body["barcode"] = json!(generate_ean13());
        }

        let vat_missing = match body.get("vat") {
            None => true,
            Some(v) => {
                v.is_null()
                    || v.as_str().map(|s| s.trim().is_empty()).unwrap_or(false)
                    || (v.as_f64().is_none() && v.as_str().is_none())
            }
        };
        if vat_missing {
            body["vat"] = json!(20.0);
            body["vat_auto_filled"] = json!(true);
        }
    }
}

/// 生成符合 EAN-13 校验规则的条形码（与前端 generateEan13 同算法）：
/// 前缀 200（店内码段），后接 9 位随机数字，末位为校验位。
/// Ozon /v3/product/import 接受纯数字条码；店内码不会与厂商 EAN 冲突。
pub(crate) fn generate_ean13() -> String {
    use rand::Rng;
    let mut rng = rand::thread_rng();
    let mut digits: Vec<u32> = vec![2, 0, 0];
    for _ in 0..9 {
        digits.push(rng.gen_range(0..10));
    }
    let sum: u32 = digits
        .iter()
        .enumerate()
        .map(|(i, d)| d * if i % 2 == 0 { 1 } else { 3 })
        .sum();
    let check = (10 - (sum % 10)) % 10;
    digits.push(check);
    digits.iter().map(|d| d.to_string()).collect()
}
