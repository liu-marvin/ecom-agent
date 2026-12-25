//! 第 ①-④ 段执行：Vision / Category / Attributes / Params。
//! `run_*_stage` 负责落中间态与终态；真正的模型调用在 `stages_call` 子模块。

use super::model::{
    ListingOptimizeRun, StageStatus, STATUS_FAILED, STATUS_PARTIAL, STATUS_SUCCESS,
};
use super::ListingOptimizeService;

impl ListingOptimizeService {
    /// ① Vision 段：跑模型识别 → 写回 run 字段 → 落库。
    pub(crate) async fn run_vision_stage(
        &self,
        run: &mut ListingOptimizeRun,
        suffix: &str,
    ) -> StageStatus {
        self.mark_stage_started(&run.run_id, "vision").await;
        match self.stage_vision(run, &run.trace_id).await {
            Ok(v) => {
                run.vision_status = STATUS_SUCCESS.to_string();
                run.vision_json = v.clone();
                run.vision_error = String::new();
                self.mark_stage_finished(&run.run_id, "vision", STATUS_SUCCESS, &v, "")
                    .await;
                StageStatus::Success
            }
            Err(e) => {
                let msg = self
                    .mark_stage_failed(&run.run_id, "vision", suffix, &e)
                    .await;
                run.vision_status = STATUS_FAILED.to_string();
                run.vision_error = msg;
                StageStatus::Failed
            }
        }
    }

    /// ② Category 段：依赖 ① 的 vision_json。
    pub(crate) async fn run_category_stage(
        &self,
        run: &mut ListingOptimizeRun,
        suffix: &str,
    ) -> StageStatus {
        self.mark_stage_started(&run.run_id, "category").await;
        match self
            .stage_category(run, &run.vision_json, &run.trace_id)
            .await
        {
            Ok(v) => {
                run.category_status = STATUS_SUCCESS.to_string();
                run.category_output = v.clone();
                run.category_error = String::new();
                self.mark_stage_finished(&run.run_id, "category", STATUS_SUCCESS, &v, "")
                    .await;
                StageStatus::Success
            }
            Err(e) => {
                let msg = self
                    .mark_stage_failed(&run.run_id, "category", suffix, &e)
                    .await;
                run.category_status = STATUS_FAILED.to_string();
                run.category_error = msg;
                StageStatus::Failed
            }
        }
    }

    /// ③ Attributes 段：输出带 `ok` 字段，ok=false 记为 partial 而非失败。
    pub(crate) async fn run_attributes_stage(
        &self,
        run: &mut ListingOptimizeRun,
        suffix: &str,
    ) -> StageStatus {
        self.mark_stage_started(&run.run_id, "attributes").await;
        match self
            .stage_attributes(run, &run.category_output, &run.trace_id)
            .await
        {
            Ok(v) => {
                let status = if v.get("ok").and_then(|x| x.as_bool()).unwrap_or(false) {
                    STATUS_SUCCESS
                } else {
                    STATUS_PARTIAL
                };
                run.attributes_status = status.to_string();
                run.attributes_output = v.clone();
                let err = v
                    .get("error")
                    .and_then(|x| x.as_str())
                    .unwrap_or("")
                    .to_string();
                run.attributes_error = err.clone();
                self.mark_stage_finished(&run.run_id, "attributes", status, &v, &err)
                    .await;
                if status == STATUS_SUCCESS {
                    StageStatus::Success
                } else {
                    StageStatus::Partial
                }
            }
            Err(e) => {
                let msg = self
                    .mark_stage_failed(&run.run_id, "attributes", suffix, &e)
                    .await;
                run.attributes_status = STATUS_FAILED.to_string();
                run.attributes_error = msg;
                StageStatus::Failed
            }
        }
    }

    /// ④ Params 段：依赖 ③ 的属性结果。
    pub(crate) async fn run_params_stage(
        &self,
        run: &mut ListingOptimizeRun,
        suffix: &str,
    ) -> StageStatus {
        self.mark_stage_started(&run.run_id, "params").await;
        match self.stage_params(run, &run.trace_id).await {
            Ok(v) => {
                run.params_status = STATUS_SUCCESS.to_string();
                run.params_output = v.clone();
                run.params_error = String::new();
                self.mark_stage_finished(&run.run_id, "params", STATUS_SUCCESS, &v, "")
                    .await;
                StageStatus::Success
            }
            Err(e) => {
                let msg = self
                    .mark_stage_failed(&run.run_id, "params", suffix, &e)
                    .await;
                run.params_status = STATUS_FAILED.to_string();
                run.params_error = msg;
                StageStatus::Failed
            }
        }
    }

    /// ⑤ Complete 段：`stage_complete_commercial` 需要 `&mut run`，先克隆 trace_id 避开借用冲突。
    pub(crate) async fn run_complete_stage(
        &self,
        run: &mut ListingOptimizeRun,
        suffix: &str,
    ) -> StageStatus {
        self.mark_stage_started(&run.run_id, "complete").await;
        let trace_id = run.trace_id.clone();
        match self.stage_complete_commercial(run, &trace_id).await {
            Ok(v) => {
                run.complete_status = STATUS_SUCCESS.to_string();
                run.complete_output = v.clone();
                run.complete_error = String::new();
                self.mark_stage_finished(&run.run_id, "complete", STATUS_SUCCESS, &v, "")
                    .await;
                StageStatus::Success
            }
            Err(e) => {
                let msg = self
                    .mark_stage_failed(&run.run_id, "complete", suffix, &e)
                    .await;
                run.complete_status = STATUS_FAILED.to_string();
                run.complete_error = msg;
                StageStatus::Failed
            }
        }
    }

    /// ⑥ Validate 段：`stage_validate_for_publish` 需要 `&mut run`，先克隆 trace_id。
    pub(crate) async fn run_validate_stage(
        &self,
        run: &mut ListingOptimizeRun,
        suffix: &str,
    ) -> StageStatus {
        self.mark_stage_started(&run.run_id, "validate").await;
        let trace_id = run.trace_id.clone();
        match self.stage_validate_for_publish(run, &trace_id).await {
            Ok(v) => {
                run.validate_status = STATUS_SUCCESS.to_string();
                run.validate_output = v.clone();
                run.validate_error = String::new();
                self.mark_stage_finished(&run.run_id, "validate", STATUS_SUCCESS, &v, "")
                    .await;
                StageStatus::Success
            }
            Err(e) => {
                let msg = self
                    .mark_stage_failed(&run.run_id, "validate", suffix, &e)
                    .await;
                run.validate_status = STATUS_FAILED.to_string();
                run.validate_error = msg;
                StageStatus::Failed
            }
        }
    }
}
