//! 批量提交 Ozon 与一键导入（按店铺分组、每店铺每 100 个一批）。
//!
//! 与单条提交共用 [`ListingDraftService::import_chunk_and_settle`]：
//! 拿到 task_id 后轮询 `/v1/product/import/info`，按逐条结果落地状态。

use std::collections::HashMap;

use serde_json::{json, Value};

use crate::adapter_port::adapters::ozon_api::OzonApiAdapter;
use crate::adapter_port::ozon_port::OzonPort;
use crate::persistence::blocking;
use crate::persistence::repositories::listing_draft_repository::{
    ListingDraftRepository, RusqliteListingDraftRepository,
};
use crate::persistence::repositories::listing_draft_sku_repository::{
    ListingDraftSkuRepository, RusqliteListingDraftSkuRepository,
};

use super::ozon_currency::{contract_country, normalize_vat_for_country};
use super::ListingDraftService;

/// 批量入口共用的上下文：店铺适配器 + 合同国家（VAT 归一用）。
struct BatchContext {
    port: OzonApiAdapter,
    country: Option<String>,
}

impl ListingDraftService {
    /// 查店铺构造适配器，并预取合同国家；店铺缺失返回 None。
    /// 合同信息获取失败不阻断批量（与单条 submit 的降级口径一致）。
    async fn batch_context(shop_id: i64) -> Option<BatchContext> {
        let shop = blocking::get_one_vals(
            "SELECT * FROM shops WHERE id=?".to_string(),
            vec![json!(shop_id)],
        )
        .await
        .ok()
        .flatten()?;
        let client_id = shop.get("client_id").and_then(|v| v.as_str()).unwrap_or("");
        let api_key = shop.get("api_key").and_then(|v| v.as_str()).unwrap_or("");
        let port = OzonApiAdapter::new(
            "https://api-seller.ozon.ru".to_string(),
            client_id.to_string(),
            api_key.to_string(),
        );
        let country = port
            .seller_info()
            .await
            .ok()
            .as_ref()
            .and_then(|info| contract_country(info));
        Some(BatchContext { port, country })
    }

    pub async fn batch_submit(ids: Vec<i64>) -> Value {
        let groups = Self::group_by_shop(ids).await;
        let mut total_success = 0;
        let mut total_fail = 0;
        for (shop_id, group) in groups {
            let Some(ctx) = Self::batch_context(shop_id).await else {
                continue;
            };
            for chunk in group.chunks(100) {
                let (items, draft_ids) = Self::collect_items(&ctx, chunk, true).await;
                if items.is_empty() {
                    continue;
                }
                let (ok, fail, _pending, _tid, _err) =
                    Self::import_chunk_and_settle(&ctx.port, items, &draft_ids).await;
                total_success += ok;
                total_fail += fail;
            }
        }
        json!({"ok": true, "success": total_success, "fail": total_fail})
    }

    /// 仅构建并上报：对给定草稿（已通过上游校验）构建 Ozon items，按店铺分组走
    /// 单次 `import_products_v3`（每店铺每 100 个一批）。**不做字段再校验**——调用方
    /// （批量「一键补全并发布」）已用 ⑤⑥ 校验门控。返回聚合结果
    /// `{ ok, success, fail, task_ids }`。
    pub async fn import_ids(ids: Vec<i64>) -> Value {
        let groups = Self::group_by_shop(ids).await;
        let mut total_success = 0;
        let mut total_fail = 0;
        let mut task_ids: Vec<String> = Vec::new();
        for (shop_id, group) in groups {
            let Some(ctx) = Self::batch_context(shop_id).await else {
                continue;
            };
            for chunk in group.chunks(100) {
                let (items, draft_ids) = Self::collect_items(&ctx, chunk, false).await;
                if items.is_empty() {
                    continue;
                }
                let (ok, fail, _pending, tid, _err) =
                    Self::import_chunk_and_settle(&ctx.port, items, &draft_ids).await;
                if !tid.is_empty() {
                    task_ids.push(tid);
                }
                total_success += ok;
                total_fail += fail;
            }
        }
        json!({"ok": true, "success": total_success, "fail": total_fail, "task_ids": task_ids})
    }

    /// 按 shop_id 分组，保持原有入参顺序。
    async fn group_by_shop(ids: Vec<i64>) -> HashMap<i64, Vec<i64>> {
        let mut by_shop: HashMap<i64, Vec<i64>> = HashMap::new();
        for id in ids {
            if let Ok(Some(d)) = RusqliteListingDraftRepository::get(id).await {
                let sid = d.get("shop_id").and_then(|v| v.as_i64()).unwrap_or(0);
                by_shop.entry(sid).or_default().push(id);
            }
        }
        by_shop
    }

    /// 把一批草稿构建为 Ozon items（注入 SKU 子表、VAT 按合同国家归一；
    /// `do_validate` 控制是否做提交前校验）。跳过取不到的草稿。
    async fn collect_items(
        ctx: &BatchContext,
        chunk: &[i64],
        do_validate: bool,
    ) -> (Vec<Value>, Vec<i64>) {
        let mut items = vec![];
        let mut draft_ids = vec![];
        // 同类目只需拉一次 schema（批量里通常是同一批类目），失败结果也缓存避免重复请求。
        let mut schema_cache: HashMap<(i64, i64), Option<Vec<i64>>> = HashMap::new();
        for &id in chunk {
            let Ok(Some(mut d)) = RusqliteListingDraftRepository::get(id).await else {
                continue;
            };
            if let Ok(skus) = RusqliteListingDraftSkuRepository::list_for_draft(id).await {
                if let Some(obj) = d.as_object_mut() {
                    obj.insert("variants".to_string(), json!(skus));
                }
            }
            let key = (
                d.get("description_category_id")
                    .and_then(|v| v.as_i64())
                    .unwrap_or(0),
                d.get("type_id").and_then(|v| v.as_i64()).unwrap_or(0),
            );
            let ids = match schema_cache.get(&key) {
                Some(cached) => cached.clone(),
                None => {
                    let fetched = Self::category_attribute_ids(&ctx.port, &d).await;
                    schema_cache.insert(key, fetched.clone());
                    fetched
                }
            };
            if let Some(ids) = ids {
                d["_ozon_schema_ids"] = json!(ids);
            }
            if let Some(country) = &ctx.country {
                normalize_vat_for_country(&mut d, country);
            }
            if do_validate {
                // validate 内部已包含发布护栏门禁。
                if Self::validate(&d).is_some() {
                    continue;
                }
            } else {
                // ★ 2026-11-08：import_ids（一键补全并发布）原本 do_validate=false 完全免检，
                //   至少保住合规红线，否则类目错放/张冠李戴的卡片会被直接发到 Ozon。
                let guard = crate::application::pre_publish_guard::check_draft(&d);
                if guard.has_blocking() {
                    log::warn!(
                        "[发布护栏] 免检旁路拦截 draft_id={}：{}",
                        id,
                        crate::application::pre_publish_guard::guard_summary(&guard)
                    );
                    continue;
                }
            }
            items.extend(Self::build_ozon_items(&d));
            draft_ids.push(id);
        }
        (items, draft_ids)
    }
}
