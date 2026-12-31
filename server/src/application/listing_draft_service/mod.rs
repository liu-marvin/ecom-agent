//! 上架草稿服务：生成、编辑、校验、提交、重试。

use serde_json::{json, Value};

use crate::persistence::blocking;
use crate::persistence::repositories::listing_draft_repository::{
    ListingDraftRepository, RusqliteListingDraftRepository,
};
use crate::persistence::repositories::listing_draft_sku_repository::{
    ListingDraftSkuRepository, RusqliteListingDraftSkuRepository,
};

mod apply_meta;
mod apply_result;
mod draft_payload;
mod generation;
mod ozon_attributes;
mod ozon_content;
mod ozon_currency;
mod ozon_model;
mod ozon_payload;
mod ozon_price;
mod ozon_variants;
mod variant_prices;
pub(crate) use variant_prices::collected_variants;
mod product_enrich;
// 富内容派生规则需要被 pricing_service::get_one 复用（商品详情接口注入 rich_content）。
pub(crate) mod rich_content;
mod submission;
mod submission_batch;
mod validate;

pub struct ListingDraftService;

impl ListingDraftService {
    pub async fn get(id: i64) -> Value {
        match RusqliteListingDraftRepository::get(id).await {
            Ok(Some(mut v)) => {
                // 将 SKU 子表数据注入 draft.variants，供前端变体设置使用。
                if let Ok(skus) = RusqliteListingDraftSkuRepository::list_for_draft(id).await {
                    if let Some(obj) = v.as_object_mut() {
                        obj.insert("variants".to_string(), json!(skus));
                    }
                }
                json!({"ok": true, "draft": v})
            }
            _ => json!({"ok": false, "error": "not found"}),
        }
    }

    pub async fn list(filters: &Value) -> Value {
        match RusqliteListingDraftRepository::list(filters).await {
            Ok(rows) => json!({"ok": true, "items": rows}),
            Err(e) => json!({"ok": false, "error": e.to_string()}),
        }
    }

    /// 删除本地上架草稿（单条与批量共用）。
    ///
    /// 只删草稿主表与其 SKU 子表：采集商品、Ozon 平台上的商品、反馈快照、
    /// AI 优化 run 与上传日志都是独立历史，删除本地草稿不影响它们。
    pub async fn delete(ids: &[i64]) -> Value {
        let ids: Vec<i64> = ids.iter().copied().filter(|id| *id > 0).collect();
        if ids.is_empty() {
            return json!({"ok": false, "error": "未选择要删除的草稿"});
        }
        match RusqliteListingDraftRepository::delete_many(&ids).await {
            Ok(0) => json!({"ok": false, "error": "草稿不存在或已被删除"}),
            Ok(deleted) => json!({"ok": true, "deleted": deleted}),
            Err(e) => json!({"ok": false, "error": e.to_string()}),
        }
    }

    pub async fn update(id: i64, body: &Value) -> Value {
        // ★ 2026-11-08 写库源头净化：前端「JSON 富内容」textarea 可直接粘贴任意 JSON，
        //   PUT 原本零校验，站外链接 / 幻觉文档链接会先落到库里再被提交给 Ozon。
        //   保存时就净化，保证库里不留存违规内容（净化只改已有键，支持部分更新）。
        let mut cleaned = body.clone();
        let report = crate::application::pre_publish_guard::scrub(&mut cleaned);
        let body = &cleaned;
        if report.changed() {
            log::warn!(
                "[发布护栏] 保存草稿 id={} 时净化内容：{:?}",
                id,
                report.to_value()
            );
        }
        if let Err(e) = RusqliteListingDraftRepository::update(id, body).await {
            return json!({"ok": false, "error": e.to_string()});
        }

        // 同步保存变体（SKU）数据到子表。
        let variants = body.get("variants").cloned().unwrap_or(json!([]));
        if let Some(arr) = variants.as_array() {
            if let Err(e) = RusqliteListingDraftSkuRepository::replace_for_draft(id, arr).await {
                return json!({"ok": false, "error": e.to_string()});
            }
        } else {
            let _ = RusqliteListingDraftSkuRepository::delete_for_draft(id).await;
        }

        let _ = RusqliteListingDraftRepository::update_status(id, "ready", "", "").await;
        json!({"ok": true})
    }

    /// 仅合并写入草稿 `extra_data` 的某个子键（不触碰其它字段、不重置变体/SKU 子表）。
    ///
    /// 用于「全字段补全」的 ⑤ 补全段 / ⑥ 校验段把 `commercial` / `publish_readiness`
    /// 等扩展数据写回草稿，而不触发 [`Self::update`] 的变体同步逻辑（避免误删 SKU）。
    pub async fn merge_extra_data(id: i64, patch: &Value) -> Value {
        let current = match RusqliteListingDraftRepository::get(id).await {
            Ok(Some(v)) => v,
            _ => return json!({ "ok": false, "error": "draft not found" }),
        };
        let extra = current.get("extra_data").cloned().unwrap_or(json!({}));
        let mut extra_obj = extra.as_object().cloned().unwrap_or_default();
        if let Some(p) = patch.as_object() {
            for (k, v) in p {
                extra_obj.insert(k.clone(), v.clone());
            }
        }
        let new_extra = json!(extra_obj);
        match blocking::execute_vals_result(
            "UPDATE listing_drafts SET extra_data=? WHERE id=?".to_string(),
            vec![new_extra, json!(id)],
        )
        .await
        {
            Ok(_) => json!({ "ok": true }),
            Err(e) => json!({ "ok": false, "error": e.to_string() }),
        }
    }
}

// 测试通道：恢复原单文件模块命名空间，供 tests 的 use super::* 取用。
#[cfg(test)]
#[allow(unused_imports)]
pub(crate) use crate::application::meta_fill_service::contains_cjk;
#[cfg(test)]
#[allow(unused_imports)]
pub(crate) use apply_meta::bullet_type_label_ru;
#[cfg(test)]
#[allow(unused_imports)]
pub(crate) use apply_result::generate_ean13;
#[cfg(test)]
#[allow(unused_imports)]
pub(crate) use ozon_currency::{
    aggregate_import_result, contract_country, contract_currency, convert_price,
    normalize_draft_currency, normalize_vat_for_country, ImportOutcome,
};
#[cfg(test)]
#[allow(unused_imports)]
pub(crate) use ozon_price::{ozon_old_price_string, ozon_price_string, ozon_vat_string};
#[cfg(test)]
#[allow(unused_imports)]
pub(crate) use product_enrich::enrich_draft_from_product;

#[cfg(test)]
#[path = "tests_listing_draft_service_ozon_price_string.rs"]
mod tests_listing_draft_service_ozon_price_string;

#[cfg(test)]
#[path = "tests_listing_draft_service_vat_barcode.rs"]
mod tests_listing_draft_service_vat_barcode;

#[cfg(test)]
#[path = "tests_listing_draft_service_currency.rs"]
mod tests_listing_draft_service_currency;

#[cfg(test)]
#[path = "tests_listing_draft_service_characteristics_backfill.rs"]
mod tests_listing_draft_service_characteristics_backfill;

#[cfg(test)]
#[path = "tests_listing_draft_service_attribute_guard.rs"]
mod tests_listing_draft_service_attribute_guard;

#[cfg(test)]
#[path = "tests_rich_content_seed.rs"]
mod tests_rich_content_seed;

#[cfg(test)]
#[path = "tests_draft_backfill_extra_data.rs"]
mod tests_draft_backfill_extra_data;

#[cfg(test)]
#[path = "tests_listing_draft_service_ozon_content.rs"]
mod tests_listing_draft_service_ozon_content;

#[cfg(test)]
#[path = "tests_listing_draft_service_payload_contract.rs"]
mod tests_listing_draft_service_payload_contract;
