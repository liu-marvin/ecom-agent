//! 从采集商品生成或复用上架草稿，并解析 Ozon 类目。

use serde_json::{json, Value};

use crate::persistence::blocking;
use crate::persistence::repositories::category_mapping_repository::{
    CategoryMappingRepository, RusqliteCategoryMappingRepository,
};
use crate::persistence::repositories::listing_draft_repository::{
    ListingDraftRepository, RusqliteListingDraftRepository,
};

use super::draft_payload::{
    attach_category_resolution, build_draft_payload, save_draft_skus, DraftOutcome,
};
use super::product_enrich::{backfill_existing_draft, enrich_draft_from_product};
use super::ListingDraftService;

impl ListingDraftService {
    /// 从采集商品批量生成草稿。若同一商品+店铺已存在草稿则复用。
    /// 返回生成的 draft id 列表，便于前端直接进入编辑页。
    pub async fn generate(product_ids: Vec<i64>, shop_id: i64) -> Value {
        let mut created = 0;
        let mut draft_ids: Vec<i64> = vec![];
        for pid in product_ids {
            match Self::generate_one_draft(pid, shop_id).await {
                DraftOutcome::Created(id) => {
                    draft_ids.push(id);
                    created += 1;
                }
                DraftOutcome::Reused(id) => draft_ids.push(id),
                DraftOutcome::Skipped => {}
            }
        }
        json!({"ok": true, "created": created, "draft_ids": draft_ids})
    }

    /// 为单个商品生成（或复用）上架草稿。
    async fn generate_one_draft(pid: i64, shop_id: i64) -> DraftOutcome {
        let mut product = match blocking::get_one_vals(
            "SELECT * FROM collected_products WHERE id=?".to_string(),
            vec![json!(pid)],
        )
        .await
        {
            Ok(Some(v)) => v,
            _ => return DraftOutcome::Skipped,
        };
        // 展开 characteristics.raw（中文键）→ 表单字段，
        // 否则 enrich_draft_from_product 里的 chars.get("country_of_origin") 全部落空。
        crate::application::characteristics_map::merge_into_product(&mut product);

        // 复用已存在的草稿（同一商品+店铺）
        if let Ok(Some(existing)) = blocking::get_one_vals(
            "SELECT id FROM listing_drafts WHERE product_id=? AND shop_id=? AND status IN ('pending','ready','error')".to_string(),
            vec![json!(pid), json!(shop_id)],
        ).await {
            if let Some(id) = existing.get("id").and_then(|v| v.as_i64()) {
                // 存量草稿也要回填：否则 characteristics 映射上线后，
                // 用户点「生成上架草稿」走复用分支直接 continue，页面上看不到任何变化。
                backfill_existing_draft(id, &product).await;
                return DraftOutcome::Reused(id);
            }
        }

        let (description_category_id, type_id, category_resolution) =
            Self::resolve_category_for_product(&product, pid).await;

        let mut draft =
            build_draft_payload(&product, pid, shop_id, description_category_id, type_id);
        // 将采集商品中的扩展字段（属性参数、产品属性、内部备注等）补充到 draft，
        // 由 repository 统一收集到 extra_data 列，避免前端编辑后丢失。
        enrich_draft_from_product(&mut draft, &product);
        attach_category_resolution(&mut draft, category_resolution);

        match RusqliteListingDraftRepository::insert(&draft).await {
            Ok(id) => {
                // 若采集源提供多 SKU，自动写入 SKU 子表。
                save_draft_skus(id, &product, pid).await;
                DraftOutcome::Created(id)
            }
            Err(e) => {
                eprintln!("生成草稿失败 pid={}: {}", pid, e);
                DraftOutcome::Skipped
            }
        }
    }

    /// 解析商品的 Ozon 类目：先查映射表，未命中则用本地类目树反查。
    ///
    /// ★ 轨道 B 前置：没有 description_category_id / type_id 就拉不到属性词典，
    /// 属性永远只能靠 AI 降级（id=-1，提交必拒）。只在**唯一命中**时自动填；
    /// 歧义（如「电池」命中 AA 充电电池/笔记本电池/摩托车电池）绝不猜 ——
    /// 猜错会把整批属性带偏。
    ///
    /// 返回 `(description_category_id, type_id, 候选留档)`。
    async fn resolve_category_for_product(product: &Value, pid: i64) -> (i64, i64, Option<Value>) {
        let cat_name = product
            .get("category_name")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        let mapping = RusqliteCategoryMappingRepository::find_by_source(cat_name)
            .await
            .ok()
            .flatten();
        let mut description_category_id = mapping
            .as_ref()
            .and_then(|m| m.get("description_category_id"))
            .and_then(|v| v.as_i64())
            .unwrap_or(0);
        let mut type_id = mapping
            .as_ref()
            .and_then(|m| m.get("type_id"))
            .and_then(|v| v.as_i64())
            .unwrap_or(0);

        let mut category_resolution: Option<Value> = None;
        if description_category_id == 0 || type_id == 0 {
            let breadcrumbs: Vec<Value> = product
                .get("breadcrumbs")
                .and_then(|v| match v {
                    Value::Array(a) => Some(a.clone()),
                    Value::String(s) => serde_json::from_str::<Vec<Value>>(s).ok(),
                    _ => None,
                })
                .unwrap_or_default();
            let query = crate::application::category_resolver::pick_query(&breadcrumbs, cat_name);
            if !query.is_empty() {
                let rows = crate::persistence::blocking::query_vals(
                    "SELECT description_category_id AS id, type_id, name_zh, path_zh, is_leaf \
                     FROM ozon_category_catalog WHERE type_id > 0"
                        .to_string(),
                    vec![],
                )
                .await
                .unwrap_or_default();
                let outcome =
                    crate::application::category_resolver::resolve_from_rows(&query, &rows);
                // 候选留档：歧义时前端可列出供人工选，避免「类目空着却不知道有哪些可选」。
                category_resolution = Some(outcome.to_value());
                match &outcome {
                    crate::application::category_resolver::ResolveOutcome::Unique(c) => {
                        description_category_id = c.id;
                        type_id = c.type_id;
                        log::info!(
                            "[类目解析] product_id={} 「{}」→ 类目 {} ({}) type_id={}",
                            pid,
                            query,
                            c.id,
                            c.name_zh,
                            c.type_id
                        );
                    }
                    crate::application::category_resolver::ResolveOutcome::Ambiguous(list) => {
                        log::info!(
                            "[类目解析] product_id={} 「{}」命中 {} 个候选，需人工确认：{}",
                            pid,
                            query,
                            list.len(),
                            list.iter()
                                .take(3)
                                .map(|c| format!("{}({})", c.name_zh, c.type_id))
                                .collect::<Vec<_>>()
                                .join(" / ")
                        );
                    }
                    crate::application::category_resolver::ResolveOutcome::NotFound => {
                        log::debug!(
                            "[类目解析] product_id={} 「{}」在本地类目树无候选",
                            pid,
                            query
                        );
                    }
                }
            }
        }
        (description_category_id, type_id, category_resolution)
    }
}
