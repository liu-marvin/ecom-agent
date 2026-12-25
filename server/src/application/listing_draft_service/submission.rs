//! 单个提交 Ozon、合同币种归一、导入结果轮询与失败重试。
//!
//! 事故修复（2026-11-07）：`/v3/product/import` 返回 task_id 只代表「受理」，
//! 必须轮询 `/v1/product/import/info` 消费逐条校验结果（failed/skipped 均为
//! 上架失败）；提交前按 `/v1/seller/info` 的合同币种归一价格、中国主体 VAT 归 0。

use serde_json::{json, Value};

use crate::adapter_port::adapters::ozon_api::OzonApiAdapter;
use crate::adapter_port::ozon_port::OzonPort;
use crate::exchange;
use crate::persistence::blocking;
use crate::persistence::repositories::listing_draft_repository::{
    ListingDraftRepository, RusqliteListingDraftRepository,
};
use crate::persistence::repositories::listing_draft_sku_repository::{
    ListingDraftSkuRepository, RusqliteListingDraftSkuRepository,
};
use crate::persistence::repositories::listing_upload_log_repository::{
    ListingUploadLogRepository, RusqliteListingUploadLogRepository,
};
use crate::persistence::repositories::OzonFeedbackRepository;

use super::ozon_currency::{
    aggregate_import_result, contract_country, contract_currency, normalize_draft_currency,
    normalize_vat_for_country, ImportOutcome,
};
use super::ListingDraftService;

impl ListingDraftService {
    /// 将 SKU 子表数据注入 draft Value，供校验与提交使用。
    async fn load_skus_into_draft(draft: &mut Value) {
        if let Some(id) = draft.get("id").and_then(|v| v.as_i64()) {
            if let Ok(skus) = RusqliteListingDraftSkuRepository::list_for_draft(id).await {
                if let Some(obj) = draft.as_object_mut() {
                    obj.insert("variants".to_string(), json!(skus));
                }
            }
        }
    }

    pub async fn submit(id: i64) -> Value {
        let mut draft = match RusqliteListingDraftRepository::get(id).await {
            Ok(Some(v)) => v,
            _ => return json!({"ok": false, "error": "draft not found"}),
        };
        Self::load_skus_into_draft(&mut draft).await;
        if draft.get("status").and_then(|v| v.as_str()).unwrap_or("") == "success" {
            return json!({"ok": true, "message": "already submitted"});
        }
        if let Some(err) = Self::validate(&draft) {
            let _ = RusqliteListingDraftRepository::update_status(id, "error", &err, "").await;
            return json!({"ok": false, "error": err});
        }
        // ★ 根因#5 修复：非阻断 warning（如 description 为空），随成功响应一并返回。
        let warnings = Self::validate_warnings(&draft);
        let Some(port) = Self::port_for_draft(&draft).await else {
            return json!({"ok": false, "error": "shop not found"});
        };
        // ★ 2026-11-07：提交前按合同币种归一价格（RUB→CNY，含变体 SKU），中国主体 VAT 归 0。
        let converted = match Self::normalize_for_contract(&mut draft, &port).await {
            Ok(c) => c,
            Err(e) => {
                let _ = RusqliteListingDraftRepository::update_status(id, "error", &e, "").await;
                return json!({"ok": false, "error": e});
            }
        };
        if converted {
            Self::persist_normalized_draft(&draft).await;
        }
        // ★ 2026-11-07：拉该类目的属性 ID 白名单，让「描述 / 隐藏特征」只映射到
        // 类目真实存在的属性（不同类目 ID 不同，硬塞会被 Ozon 拒）。拉取失败则
        // 由 build_ozon_items 降级到跨类目通用静态表。
        if let Some(ids) = Self::category_attribute_ids(&port, &draft).await {
            draft["_ozon_schema_ids"] = json!(ids);
        }
        let items = Self::build_ozon_items(&draft);
        let _ = RusqliteListingDraftRepository::update_status(id, "importing", "", "").await;
        let (imported, failed, pending, task_id, err) =
            Self::import_chunk_and_settle(&port, items.clone(), &[id]).await;
        let log_status = if failed > 0 {
            "error"
        } else if pending > 0 {
            "importing"
        } else {
            "success"
        };
        let _ = RusqliteListingUploadLogRepository::insert(&json!({
            "draft_id": id,
            "offer_id": draft.get("offer_id").cloned().unwrap_or(json!("")),
            "request_payload": items,
            "response_payload": json!({"task_id": task_id}),
            "status": log_status,
            "error_code": err,
        }));
        if imported > 0 {
            // 上架成功：同步标记采集商品为 listed。
            let product_id = draft
                .get("product_id")
                .and_then(|v| v.as_i64())
                .unwrap_or(0);
            let _ = blocking::execute_vals_result(
                "UPDATE collected_products SET listing_status='listed' WHERE id=?".to_string(),
                vec![json!(product_id)],
            )
            .await;
            // 默认仓库初始库存下发：FBS/rFBS 新品默认 0 库存前台不可售。
            // 配置缺失 / 库存 0（关闭）时静默跳过；失败仅告警，不阻断上架主流程。
            Self::maybe_apply_initial_stock(&draft).await;
        }
        Self::submit_outcome(warnings, pending, task_id, err)
    }

    /// 上架成功后，按店铺配置下发默认仓库初始库存。
    /// 仅当店铺配置了 `default_warehouse_id>0` 且 `default_initial_stock>0` 时执行；
    /// FBO 卖家无需设置库存，由配置方决定是否开启。失败仅告警不阻断。
    /// 解析最终库存配置：商品级 > 店铺默认（就近优先）。供下发与单测共用。
    pub(crate) fn resolve_initial_stock(draft: &Value, shop: &Value) -> (i64, i64) {
        let warehouse_id = draft
            .get("warehouse_id")
            .and_then(|v| v.as_i64())
            .filter(|v| *v > 0)
            .or_else(|| shop.get("default_warehouse_id").and_then(|v| v.as_i64()))
            .unwrap_or(0);
        let stock = draft
            .get("initial_stock")
            .and_then(|v| v.as_i64())
            .filter(|v| *v > 0)
            .or_else(|| shop.get("default_initial_stock").and_then(|v| v.as_i64()))
            .unwrap_or(0);
        (warehouse_id, stock)
    }

    async fn maybe_apply_initial_stock(draft: &Value) {
        let shop_id = draft.get("shop_id").and_then(|v| v.as_i64()).unwrap_or(0);
        let offer_id = draft
            .get("offer_id")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .to_string();
        if shop_id <= 0 || offer_id.is_empty() {
            return;
        }
        let draft_id = draft.get("id").and_then(|v| v.as_i64()).unwrap_or(0);
        let shop = match blocking::get_one_vals(
            "SELECT * FROM shops WHERE id=?".to_string(),
            vec![json!(shop_id)],
        )
        .await
        {
            Ok(Some(s)) => s,
            _ => return,
        };
        let (warehouse_id, stock) = Self::resolve_initial_stock(draft, &shop);
        if warehouse_id <= 0 || stock <= 0 {
            // S2：失败可见——写回草稿，编辑页/列表能看到"商品已上架但库存未下发"。
            let _ = Self::merge_extra_data(
                draft_id,
                &json!({ "stock_error": format!("未配置有效仓库/库存（仓库={}，库存={}），商品可能不可售", warehouse_id, stock) }),
            ).await;
            log::warn!(
                "[库存] 店铺 {} offer {} 无有效库存配置（仓库 {} / 库存 {}），跳过下发——商品可能以 0 库存发布而不可售",
                shop_id, offer_id, warehouse_id, stock
            );
            return;
        }
        let Some(svc) =
            crate::application::ozon_warehouse_service::OzonWarehouseService::from_shop(shop_id)
                .await
        else {
            let _ = Self::merge_extra_data(
                draft_id,
                &json!({ "stock_error": "店铺未配置 Seller 凭据，初始库存未下发" }),
            )
            .await;
            log::warn!(
                "[库存] 店铺 {} 未配置 Seller 凭据，跳过初始库存下发",
                shop_id
            );
            return;
        };
        let items = json!([{ "offer_id": offer_id, "stock": stock }]);
        let res = svc.apply_stocks(warehouse_id, &items).await;
        if res.get("ok").and_then(|v| v.as_bool()).unwrap_or(false) {
            // 下发成功：清除可能残留的旧错误标记。
            let _ = Self::merge_extra_data(draft_id, &json!({ "stock_error": null })).await;
            log::info!(
                "[库存] 店铺 {} offer {} 初始库存 {} 已下发至仓库 {}",
                shop_id,
                offer_id,
                stock,
                warehouse_id
            );
        } else {
            let err = res
                .get("error")
                .and_then(|v| v.as_str())
                .unwrap_or("未知")
                .to_string();
            let _ = Self::merge_extra_data(
                draft_id,
                &json!({ "stock_error": format!("初始库存下发失败：{}", err) }),
            )
            .await;
            log::warn!(
                "[库存] 店铺 {} offer {} 初始库存下发失败（不阻断上架）: {}",
                shop_id,
                offer_id,
                err
            );
        }
    }

    /// 按导入结果组装 submit 的响应：failed → 失败；pending → 受理中；其余 → 成功。
    fn submit_outcome(
        warnings: Vec<String>,
        pending: usize,
        task_id: String,
        err: String,
    ) -> Value {
        if pending > 0 {
            return json!({
                "ok": true,
                "task_id": task_id,
                "warnings": warnings,
                "pending": true,
                "message": "Ozon 仍在处理导入任务，结果以卖家后台为准",
            });
        }
        if !err.is_empty() {
            return json!({"ok": false, "error": err, "task_id": task_id});
        }
        json!({"ok": true, "task_id": task_id, "warnings": warnings})
    }

    /// 按草稿 shop_id 查 shops 表构造 Ozon 适配器；店铺缺失返回 None。
    async fn port_for_draft(draft: &Value) -> Option<OzonApiAdapter> {
        let shop_id = draft.get("shop_id").and_then(|v| v.as_i64()).unwrap_or(0);
        let shop = blocking::get_one_vals(
            "SELECT * FROM shops WHERE id=?".to_string(),
            vec![json!(shop_id)],
        )
        .await
        .ok()
        .flatten()?;
        let client_id = shop.get("client_id").and_then(|v| v.as_str()).unwrap_or("");
        let api_key = shop.get("api_key").and_then(|v| v.as_str()).unwrap_or("");
        Some(OzonApiAdapter::new(
            "https://api-seller.ozon.ru".to_string(),
            client_id.to_string(),
            api_key.to_string(),
        ))
    }

    /// 币种换算后落库：主表价格/币种/VAT + SKU 子表价格，保证 UI 与提交口径一致。
    async fn persist_normalized_draft(draft: &Value) {
        let id = draft.get("id").and_then(|v| v.as_i64()).unwrap_or(0);
        if id <= 0 {
            return;
        }
        let _ = blocking::execute_vals_result(
            "UPDATE listing_drafts SET price=?, old_price=?, vat=?, currency_code=?, extra_data=? WHERE id=?".to_string(),
            vec![
                draft.get("price").cloned().unwrap_or(json!(0)),
                draft.get("old_price").cloned().unwrap_or(json!(0)),
                draft.get("vat").cloned().unwrap_or(json!(0)),
                draft.get("currency_code").cloned().unwrap_or(json!("RUB")),
                draft.get("extra_data").cloned().unwrap_or(json!({})),
                json!(id),
            ],
        )
        .await;
        if let Some(arr) = draft.get("variants").and_then(|v| v.as_array()) {
            let _ = RusqliteListingDraftSkuRepository::replace_for_draft(id, arr).await;
        }
    }

    /// 取类目真实属性 ID 集合，用于过滤内容字段映射；失败返回 None（降级静态表）。
    pub(crate) async fn category_attribute_ids(
        port: &OzonApiAdapter,
        draft: &Value,
    ) -> Option<Vec<i64>> {
        let cat = draft
            .get("description_category_id")
            .and_then(|v| v.as_i64())
            .unwrap_or(0);
        let typ = draft.get("type_id").and_then(|v| v.as_i64()).unwrap_or(0);
        if cat <= 0 {
            return None;
        }
        match port.category_attributes(cat, typ).await {
            Ok(resp) => {
                let ids: Vec<i64> = resp
                    .get("result")
                    .and_then(|v| v.as_array())
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|a| a.get("id").and_then(|x| x.as_i64()))
                            .collect()
                    })
                    .unwrap_or_default();
                if ids.is_empty() {
                    log::warn!(
                        "[listing] 类目 {} 属性 schema 为空，内容字段按静态表提交",
                        cat
                    );
                    None
                } else {
                    Some(ids)
                }
            }
            Err(e) => {
                log::warn!(
                    "[listing] 类目 {} 属性 schema 拉取失败，内容字段按静态表提交: {}",
                    cat,
                    e
                );
                None
            }
        }
    }

    /// 按 `/v1/seller/info` 合同信息归一草稿：价格换算到合同币种、中国主体 VAT 归 0。
    ///
    /// 返回 Ok(true) 表示发生了币种换算（调用方负责落库）；
    /// seller_info 失败 → WARN 并按草稿原币种提交（降级，不阻断）；
    /// 汇率服务不可用 → Err 拦截提交（避免带着错误币种再被 Ozon 拒一次）。
    pub(crate) async fn normalize_for_contract(
        draft: &mut Value,
        port: &OzonApiAdapter,
    ) -> Result<bool, String> {
        let info = match port.seller_info().await {
            Ok(v) => v,
            Err(e) => {
                log::warn!("[listing] /v1/seller/info 失败，按草稿原币种提交: {}", e);
                return Ok(false);
            }
        };
        if let Some(country) = contract_country(&info) {
            normalize_vat_for_country(draft, &country);
        }
        let Some(currency) = contract_currency(&info) else {
            return Ok(false);
        };
        let current = draft
            .get("currency_code")
            .and_then(|v| v.as_str())
            .unwrap_or("RUB");
        if current.eq_ignore_ascii_case(&currency) {
            return Ok(false);
        }
        let rate = exchange::ensure_rate().await;
        if rate <= 0.0 {
            return Err(format!(
                "合同币种为 {}，但汇率服务暂不可用，无法换算价格；请稍后重试",
                currency
            ));
        }
        normalize_draft_currency(draft, &currency, rate);
        log::info!(
            "[listing] 价格已按合同币种 {} 归一（1 RUB = {} CNY）",
            currency,
            rate
        );
        Ok(true)
    }

    /// 轮询导入结果：3+5+8+10+15+20 ≈ 61s 窗口；超时返回 `Pending`（草稿保持 importing）。
    /// 同时带回最后一条原始响应，供反馈表按 offer 留痕（零额外 API 调用）。
    pub(crate) async fn wait_import_result_full(
        port: &OzonApiAdapter,
        task_id: &str,
    ) -> (ImportOutcome, Value) {
        let tid: i64 = task_id.trim().parse().unwrap_or(0);
        if tid <= 0 {
            return (ImportOutcome::Pending, json!({}));
        }
        for secs in [3u64, 5, 8, 10, 15, 20] {
            tokio::time::sleep(std::time::Duration::from_secs(secs)).await;
            match port.import_info(tid).await {
                Ok(info) => {
                    let outcome = aggregate_import_result(&info);
                    if !matches!(outcome, ImportOutcome::Pending) {
                        return (outcome, info);
                    }
                }
                Err(e) => log::warn!("[listing] /v1/product/import/info 查询失败: {}", e),
            }
        }
        log::warn!("[listing] task {} 轮询窗口内未出结果，保持「提交中」", tid);
        (ImportOutcome::Pending, json!({}))
    }

    /// 导入逐条结果落库：原始 `errors[]` / `product_id` / `status` 不再只拼成一句文案。
    /// 按 offer_id 反查草稿，避免改动 `import_chunk_and_settle` 的多处调用签名。
    async fn persist_import_feedback(raw: &Value) {
        let Some(items) = raw
            .get("result")
            .and_then(|r| r.get("items"))
            .and_then(|v| v.as_array())
        else {
            return;
        };
        for it in items {
            let offer = it.get("offer_id").and_then(|v| v.as_str()).unwrap_or("");
            if offer.is_empty() {
                continue;
            }
            let draft = blocking::get_one_vals(
                "SELECT id AS draft_id, shop_id FROM listing_drafts WHERE offer_id=? \
                 ORDER BY id DESC LIMIT 1"
                    .to_string(),
                vec![json!(offer)],
            )
            .await
            .ok()
            .flatten();
            let Some(d) = draft else { continue };
            let pid = match it.get("product_id") {
                Some(Value::Number(n)) => n.to_string(),
                Some(Value::String(s)) => s.clone(),
                _ => String::new(),
            };
            let row = json!({
                "shop_id": d.get("shop_id").cloned().unwrap_or(json!(0)),
                "draft_id": d.get("draft_id").cloned().unwrap_or(json!(0)),
                "offer_id": offer,
                "ozon_product_id": pid,
                "status_state": it.get("status").and_then(|v| v.as_str()).unwrap_or(""),
                "import_errors_json": it.get("errors").cloned().unwrap_or_else(|| json!([])),
                "raw_json": it.clone(),
                "last_error": "",
            });
            if let Err(e) = OzonFeedbackRepository::upsert_feedback(&row).await {
                log::warn!("[listing] {} 导入明细落库失败: {}", offer, e);
                continue;
            }
            let draft_id = d.get("draft_id").and_then(|v| v.as_i64()).unwrap_or(0);
            if draft_id > 0 {
                if !pid.is_empty() {
                    let _ = OzonFeedbackRepository::set_draft_ozon_ids(draft_id, &pid, "").await;
                }
                // ★ S1：把字段级导入错误回写草稿 extra_data，编辑页无需手动"同步反馈"
                // 即可看到上次发布被 Ozon 拒的原因（含 field/attribute_id/level/message）。
                // 保留 Ozon 原始错误对象，不做有损的字符串拼接。
                if let Some(summary) = Self::build_import_error_summary(it, offer) {
                    let _ =
                        Self::merge_extra_data(draft_id, &json!({ "last_import_errors": summary }))
                            .await;
                }
            }
        }
    }

    /// 从 Ozon import item 构造字段级错误摘要（回写草稿供编辑页展示）。
    /// 无错误或空错误返回 None。保留 Ozon 原始错误对象（含 field/attribute_id/level/message），不做有损拼接。
    pub(crate) fn build_import_error_summary(item: &Value, offer: &str) -> Option<Value> {
        let errors = item.get("errors").cloned().unwrap_or_else(|| json!([]));
        if errors.as_array().map(|a| a.is_empty()).unwrap_or(true) {
            return None;
        }
        Some(json!({
            "offer_id": offer,
            "status": item.get("status").cloned().unwrap_or(json!("")),
            "errors": errors,
            "checked_at": chrono::Local::now().to_rfc3339(),
        }))
    }

    /// 提交一批 items 并按导入逐条结果落地草稿状态。
    /// 返回 (imported, failed, pending, task_id, 错误文案)。
    pub(crate) async fn import_chunk_and_settle(
        port: &OzonApiAdapter,
        items: Vec<Value>,
        draft_ids: &[i64],
    ) -> (usize, usize, usize, String, String) {
        let resp = match port.import_products_v3(items.clone()).await {
            Ok(r) => r,
            Err(e) => {
                let err = e.to_string();
                for &id in draft_ids {
                    let _ =
                        RusqliteListingDraftRepository::update_status(id, "error", &err, "").await;
                }
                return (0, draft_ids.len(), 0, String::new(), err);
            }
        };
        let task_id = resp
            .get("task_id")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let (outcome, raw_info) = Self::wait_import_result_full(port, &task_id).await;
        Self::persist_import_feedback(&raw_info).await;
        match outcome {
            ImportOutcome::Imported => {
                for &id in draft_ids {
                    let _ =
                        RusqliteListingDraftRepository::update_status(id, "success", "", &task_id)
                            .await;
                }
                (draft_ids.len(), 0, 0, task_id, String::new())
            }
            ImportOutcome::Failed(err) => {
                for &id in draft_ids {
                    let _ =
                        RusqliteListingDraftRepository::update_status(id, "error", &err, &task_id)
                            .await;
                }
                (0, draft_ids.len(), 0, task_id, err)
            }
            ImportOutcome::Pending => (0, 0, draft_ids.len(), task_id, String::new()),
        }
    }

    pub async fn retry(id: i64) -> Value {
        let status = match RusqliteListingDraftRepository::get(id).await {
            Ok(Some(d)) => d
                .get("status")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string(),
            _ => return json!({"ok": false, "error": "not found"}),
        };
        if status == "error" || status == "partial" {
            Self::submit(id).await
        } else {
            json!({"ok": false, "error": "draft is not retryable"})
        }
    }
}
