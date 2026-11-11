//! 一键补全并发布入口（D3：前端「提交到 Ozon」）：⑤→⑥→submit，以及批量变体。

use serde_json::{json, Value};

use crate::ai::capability::new_trace_id;
use crate::ai::error::AiResult;
use crate::application::listing_draft_service::ListingDraftService;
use crate::persistence::blocking::get_one_vals;

use super::model::{ListingOptimizeRequest, ListingOptimizeRun};
use super::ListingOptimizeService;

impl ListingOptimizeService {
    /// 一键补全并发布：编排 ⑤ → ⑥ → `build_ozon_items` → `import_products_v3`。
    ///
    /// 流程（§2.7）：
    /// 1. 跑 ⑤ 补全商业默认值（幂等、best-effort，写回草稿 extra_data）；
    /// 2. 跑 ⑥ 本地全字段合规校验，得到 `publish_readiness`；
    /// 3. 若 `publish_readiness.ok == false` → **阻断发布**，返回就绪度报告（E3 本地优先）；
    /// 4. 否则调用既有 [`ListingDraftService::submit`]（build_ozon_items + import_products_v3），
    ///    返回 `task_id` + `publish_readiness`。
    ///
    /// 与 `run_optimization` 的区别：本方法**等待** ⑤⑥ + 提交完成（同步返回结果），
    /// 适合「点击提交即出 task_id」的交互；⑤⑥ 复用草稿/商品数据，不触发后台 spawn。
    pub async fn complete_and_publish(&self, draft_id: i64, shop_id: i64) -> AiResult<Value> {
        if draft_id <= 0 {
            return Ok(json!({ "ok": false, "error": "draft_id 无效" }));
        }

        // ⑤⑥ 补全 + 校验（复用 complete_and_validate，避免重复编排）。
        let validate_out = self.complete_and_validate(draft_id, shop_id).await?;
        let readiness = validate_out
            .get("publish_readiness")
            .cloned()
            .unwrap_or(json!({ "ok": false }));

        if !readiness
            .get("ok")
            .and_then(|v| v.as_bool())
            .unwrap_or(false)
        {
            // 本地校验未通过：阻断发布，返回就绪度报告（E3 本地优先）。
            return Ok(json!({
                "ok": false,
                "blocked": true,
                "publish_readiness": readiness,
            }));
        }

        // 通过：调用既有 submit（build_ozon_items + import_products_v3）。
        let submit = ListingDraftService::submit(draft_id).await;
        let submit_ok = submit.get("ok").and_then(|v| v.as_bool()).unwrap_or(false);
        Ok(json!({
            "ok": submit_ok,
            "blocked": false,
            "task_id": submit.get("task_id").cloned().unwrap_or(json!("")),
            "publish_readiness": readiness,
            "submit": submit,
        }))
    }

    /// 仅跑 ⑤→⑥（补全商业默认值 + 本地全字段合规校验），返回
    /// `{ ok, publish_readiness }`，**不发布**。供单条「提交到 Ozon」与批量
    /// 「一键补全并发布」共用：批量时对每个草稿调用本方法收集就绪度，再统一上报。
    pub async fn complete_and_validate(&self, draft_id: i64, shop_id: i64) -> AiResult<Value> {
        if draft_id <= 0 {
            return Ok(json!({ "ok": false, "error": "draft_id 无效" }));
        }
        let req = ListingOptimizeRequest {
            product_id: 0,
            draft_id,
            shop_id,
            force_rerun: false,
        };
        let trace_id = new_trace_id();
        let mut run =
            ListingOptimizeRun::new("complete-validate".to_string(), &req, trace_id.clone());
        // ⑤ 补全商业默认值（幂等，best-effort）。
        let _ = self.stage_complete_commercial(&mut run, &trace_id).await;
        // ⑥ 校验发布就绪度。
        self.stage_validate_for_publish(&mut run, &trace_id).await
    }

    /// 批量「一键补全并发布」：对每个草稿跑 ⑤⑥ 校验，聚合就绪度，仅把通过校验
    /// （`publish_readiness.ok == true`）的草稿构建为 Ozon items 并**单次**
    /// `import_products_v3`（按店铺分组，每 100 个一批）上报。返回聚合结果：
    /// `{ ok, blocked, success, fail, task_ids, total, passed, blocked_count, blocked[], results[] }`。
    pub async fn batch_complete_and_publish(
        &self,
        ids: Vec<i64>,
        shop_id: i64,
    ) -> AiResult<Value> {
        if ids.is_empty() {
            return Ok(json!({ "ok": false, "error": "未选择草稿" }));
        }
        // 1) 逐草稿跑 ⑤⑥，收集就绪度（best-effort，单条失败不阻断其余）。
        let mut results: Vec<Value> = Vec::with_capacity(ids.len());
        let mut passing: Vec<i64> = Vec::new();
        for &id in &ids {
            // 取草稿自身店铺（批量可能跨店铺，但本页通常已按店铺筛选）。
            let draft_shop = get_one_vals(
                "SELECT * FROM listing_drafts WHERE id=?".to_string(),
                vec![json!(id)],
            )
            .await
            .ok()
            .flatten()
            .and_then(|d| d.get("shop_id").and_then(|v| v.as_i64()))
            .unwrap_or(shop_id);

            let readiness_out = match self.complete_and_validate(id, draft_shop).await {
                Ok(v) => v,
                Err(e) => json!({ "ok": false, "draft_id": id, "error": e.message() }),
            };
            let readiness = readiness_out
                .get("publish_readiness")
                .cloned()
                .unwrap_or(json!({ "ok": false }));
            let ok = readiness
                .get("ok")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            if ok {
                passing.push(id);
            }
            results.push(json!({
                "draft_id": id,
                "ok": ok,
                "publish_readiness": readiness,
            }));
        }

        // 2) 仅发布通过校验的草稿（单批 import_products_v3）。
        let submit = if passing.is_empty() {
            json!({ "ok": true, "success": 0, "fail": 0, "task_ids": [] })
        } else {
            ListingDraftService::import_ids(passing.clone()).await
        };

        let blocked: Vec<Value> = results
            .iter()
            .filter(|r| !r.get("ok").and_then(|v| v.as_bool()).unwrap_or(false))
            .cloned()
            .collect();

        Ok(json!({
            "ok": submit.get("ok").and_then(|v| v.as_bool()).unwrap_or(false),
            "blocked": !blocked.is_empty(),
            "success": submit.get("success").cloned().unwrap_or(json!(0)),
            "fail": submit.get("fail").cloned().unwrap_or(json!(0)),
            "task_ids": submit.get("task_ids").cloned().unwrap_or(json!([])),
            "total": ids.len(),
            "passed": passing.len(),
            "blocked_count": blocked.len(),
            "blocked": blocked,
            "results": results,
        }))
    }
}
