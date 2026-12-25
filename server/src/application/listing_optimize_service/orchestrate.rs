//! 编排入口：一键优化主流程、6 段串行骨架、中间态落库、轮询与重跑。

use serde_json::{json, Value};

use crate::ai::capability::new_trace_id;
use crate::ai::error::{AiError, AiResult};
use crate::application::listing_draft_service::ListingDraftService;
use crate::application::now_str;

use super::db_util::{is_run_finished, new_run_id};
use super::model::{
    ListingOptimizeRequest, ListingOptimizeRun, StageStatus, STATUS_FAILED, STATUS_IN_PROGRESS,
    STATUS_SUCCESS, STRATEGY_TEXT_FALLBACK,
};
use super::ListingOptimizeService;

impl ListingOptimizeService {
    /// 一键优化入口：**快速返回 run_id，编排在后台任务里跑**（202 语义）。
    ///
    /// - `force_rerun=false` 且该 draft 已有未完成 run → 返回该 run_id（不新建）；
    /// - 否则创建新 run（4 段全 pending），`tokio::spawn` 后台跑完整编排。
    pub async fn run_optimization(&self, req: &ListingOptimizeRequest) -> AiResult<Value> {
        req.validate()?;
        if !self.flags.llm_enabled {
            return Err(AiError::Disabled(
                crate::ai::LLM_DISABLED_MESSAGE.to_string(),
            ));
        }

        // ★ 根因修复：前端在「创建模式」（尚未生成草稿）下点一键优化会传 `draft_id=0`。
        //   这会让 ③ 属性写回 / ⑤ 商业补全 / ⑥ 发布校验三段的 `if draft_id > 0` 全部判定为假：
        //   - AI 算出的属性一条都写不回草稿 → 草稿 `attributes` 永远为 []，提交时报 "attributes empty"；
        //   - ⑥ 段只能拿 product_info（1688 采集数据）去校验 → 误报 offer_id/price/vat/
        //     images/尺寸/原产国 一整套必填缺失（实际草稿里都有）。
        //   这里用 product_id 反查已存在的草稿并回填，让任何调用方都拿到正确的 draft_id。
        let draft_id = if req.draft_id > 0 {
            req.draft_id
        } else {
            self.resolve_draft_id(req.product_id, req.shop_id).await
        };

        // force_rerun 语义（§8 #5）：false 且存在未完成 run → 复用。
        if !req.force_rerun && draft_id > 0 {
            if let Some(existing) = self
                .store
                .load_by_draft(draft_id)
                .await
                .map_err(AiError::Config)?
            {
                if !is_run_finished(&existing) {
                    return Ok(json!({
                        "ok": true,
                        "run_id": existing.run_id,
                        "trace_id": existing.trace_id,
                    }));
                }
            }
        }

        let run_id = new_run_id();
        let trace_id = new_trace_id();
        let mut run = ListingOptimizeRun::new(run_id.clone(), req, trace_id.clone());
        run.draft_id = draft_id;
        if draft_id > 0 {
            log::info!(
                "[listing_optimize] run 绑定 draft | run={} product_id={} draft_id={}",
                run_id,
                req.product_id,
                draft_id
            );
        } else {
            log::warn!(
                "[listing_optimize] 未找到可绑定草稿，⑤⑥ 段将只产出不写回 | run={} product_id={}",
                run_id,
                req.product_id
            );
        }
        // 先确保 run 落库成功再 spawn：旧实现用 `self.persist(create)` 把错误静默吞掉，
        // 一旦 create 失败（如缺列），spawn 内 load 返回 None → 误导日志「run 不存在，无法编排」。
        // 改为失败即明确报错并返回，前端拿到 ok:false 直接提示，而不是轮询一个从未存在的 run_id。
        if let Err(e) = self.store.create(&run).await {
            log::error!(
                "[listing_optimize] run 创建失败，放弃编排: {} | {}",
                run_id,
                e
            );
            return Ok(json!({
                "ok": false,
                "error": format!("run 创建失败，请重试或检查数据库: {}", e),
            }));
        }

        // 后台编排：clone self 进 spawn，快速返回。
        let this = self.clone();
        let run_id_clone = run_id.clone();
        tokio::spawn(async move {
            // 从 store 读回（避免闭包持有未完成的 run 引用）。
            let mut run = match this.store.load(&run_id_clone).await {
                Ok(Some(r)) => r,
                _ => {
                    log::warn!("[listing_optimize] run 不存在，无法编排: {}", run_id_clone);
                    return;
                }
            };
            let statuses = this.run_stages(&mut run).await;
            let finished = !statuses.is_empty();
            // 写回 draft（只写 success/partial 段）。
            if finished {
                let _ = this.write_back_to_draft(&run).await;
                // ★ ★ 时序根因修复：write-back 后再次跑 ⑥，让发布就绪度反映真实草稿
                //   （含 AI 刚写入的 5+ 条带 Ozon 属性 ID 的 attributes）。
                //   原顺序 ⑥ 在 write-back 之前 → 看到的还是空草稿 → 误报
                //   "attributes" + 全部 schema-required 字段缺失。
                let revalidate_tid = run.trace_id.clone();
                match this
                    .stage_validate_for_publish(&mut run, &revalidate_tid)
                    .await
                {
                    Ok(v) => {
                        run.validate_output = v.clone();
                        run.validate_status = STATUS_SUCCESS.to_string();
                        run.validate_error = String::new();
                        this.persist(
                            this.store
                                .save_stage(&run.run_id, "validate", STATUS_SUCCESS, &v, "")
                                .await,
                        );
                    }
                    Err(e) => {
                        log::warn!(
                            "[listing_optimize] write-back 后复核 ⑥ 失败 | run={} err={}",
                            run.run_id,
                            e.message()
                        );
                    }
                }
            }
            run.finished_at = now_str();
            this.persist(
                this.store
                    .save_finished(&run.run_id, &run.finished_at)
                    .await,
            );
            log::info!(
                "[listing_optimize] run 编排完成 | run={} statuses={:?}",
                run.run_id,
                statuses.iter().map(|s| s.to_db_str()).collect::<Vec<_>>()
            );
        });

        Ok(json!({ "ok": true, "run_id": run_id, "trace_id": trace_id }))
    }

    /// 4 段严格串行编排（可被单测直接 await；run_optimization 在 spawn 中调用它）。
    ///
    /// 每段独立容错：失败落 `*_error` 不中断后续段。返回 4 段最终状态。
    /// 每段开始前先落 `in_progress` 中间态，让前端轮询能看到「执行中」。
    pub async fn run_stages(&self, run: &mut ListingOptimizeRun) -> Vec<StageStatus> {
        // 降级策略标记：vision_enabled=false → text_fallback（§7.5）。
        if !self.flags.vision_enabled {
            run.optimization_strategy = STRATEGY_TEXT_FALLBACK.to_string();
        }

        // ①–③ 段的失败不阻断下游（下游能拿到部分输入继续跑）；④–⑥ 无此豁免。
        const SOFT: &str = "失败（不中断后续段）";
        let mut statuses = Vec::with_capacity(6);
        statuses.push(self.run_vision_stage(run, SOFT).await);
        statuses.push(self.run_category_stage(run, SOFT).await);
        statuses.push(self.run_attributes_stage(run, SOFT).await);
        statuses.push(self.run_params_stage(run, "失败").await);
        statuses.push(self.run_complete_stage(run, "失败").await);
        statuses.push(self.run_validate_stage(run, "失败").await);
        statuses
    }

    // ── 段执行骨架：run_stages 与 rerun_stage 共用 ──

    /// 落 stage 的 in_progress 中间态，供前端轮询看到「执行中」。
    pub(crate) async fn mark_stage_started(&self, run_id: &str, stage: &str) {
        self.persist(
            self.store
                .save_stage(run_id, stage, STATUS_IN_PROGRESS, &json!({}), "")
                .await,
        );
    }

    /// 落 stage 的终态（成功 / 部分成功）。
    pub(crate) async fn mark_stage_finished(
        &self,
        run_id: &str,
        stage: &str,
        status: &str,
        output: &Value,
        error: &str,
    ) {
        self.persist(
            self.store
                .save_stage(run_id, stage, status, output, error)
                .await,
        );
    }

    /// 落 stage 的失败态并记日志，返回错误文案（调用方据此写回 run 字段）。
    ///
    /// `suffix` 只影响日志：`"失败（不中断后续段）"` / `"失败"` / `"重跑失败"`。
    pub(crate) async fn mark_stage_failed(
        &self,
        run_id: &str,
        stage: &str,
        suffix: &str,
        e: &AiError,
    ) -> String {
        let msg = e.message();
        self.persist(
            self.store
                .save_stage(run_id, stage, STATUS_FAILED, &json!({}), &msg)
                .await,
        );
        log::warn!(
            "[listing_optimize] {} 段{} | run={} err={}",
            stage,
            suffix,
            run_id,
            msg
        );
        msg
    }

    /// 查询 run 状态（前端轮询用）。
    pub async fn get_run(&self, run_id: &str) -> AiResult<Value> {
        let run = self
            .store
            .load(run_id)
            .await
            .map_err(AiError::Config)?
            .ok_or_else(|| AiError::Config(format!("run 不存在: {}", run_id)))?;
        Ok(json!({ "ok": true, "run": run.to_value() }))
    }

    /// 单段重跑：读回 run，只重跑指定段，其余段保留，写回 draft。
    pub async fn rerun_stage(&self, run_id: &str, stage: &str) -> AiResult<Value> {
        let mut run = self
            .store
            .load(run_id)
            .await
            .map_err(AiError::Config)?
            .ok_or_else(|| AiError::Config(format!("run 不存在: {}", run_id)))?;

        // 复用 run_stages 的段执行骨架，仅日志后缀不同（重跑语义）。
        match stage {
            "vision" => {
                self.run_vision_stage(&mut run, "重跑失败").await;
            }
            "category" => {
                self.run_category_stage(&mut run, "重跑失败").await;
            }
            "attributes" => {
                self.run_attributes_stage(&mut run, "重跑失败").await;
            }
            "params" => {
                self.run_params_stage(&mut run, "重跑失败").await;
            }
            "complete" => {
                self.run_complete_stage(&mut run, "重跑失败").await;
            }
            "validate" => {
                self.run_validate_stage(&mut run, "重跑失败").await;
            }
            other => return Err(AiError::Config(format!("未知段: {}", other))),
        }

        let _ = self.write_back_to_draft(&run).await;
        Ok(json!({
            "ok": true,
            "run_id": run.run_id,
            "rerun_stage": stage,
            "stages": run.to_value().get("stages").cloned().unwrap_or(json!({})),
        }))
    }

    /// 只写 status=success/partial 的段到 draft（委托 P3-T3）。
    async fn write_back_to_draft(&self, run: &ListingOptimizeRun) -> Result<(), String> {
        if run.draft_id <= 0 {
            return Ok(());
        }
        ListingDraftService::apply_optimization_result(run.draft_id, run).await
    }

    /// 落库失败只记日志，绝不影响主链路。
    fn persist(&self, r: Result<(), String>) {
        if let Err(e) = r {
            log::warn!(
                "[listing_optimize] run 中间态落库失败（不影响主链路）: {}",
                e
            );
        }
    }
}
