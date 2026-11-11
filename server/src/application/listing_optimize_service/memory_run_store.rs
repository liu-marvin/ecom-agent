//! 内存实现：单测用（不触库，4 段编排可在纯同步环境端到端跑通）。

use std::collections::HashMap;
use std::sync::Mutex;

use async_trait::async_trait;
use serde_json::Value;

use crate::application::now_str;

use super::model::ListingOptimizeRun;
use super::run_store::OptimizeRunStore;

/// 内存实现：单测用（不触库，4 段编排可在纯同步环境端到端跑通）。
#[derive(Default)]
pub struct MemoryOptimizeRunStore {
    rows: Mutex<HashMap<String, ListingOptimizeRun>>,
}

impl MemoryOptimizeRunStore {
    pub fn new() -> Self {
        Self::default()
    }

    /// 同步读（测试断言用）。
    pub fn peek(&self, run_id: &str) -> Option<ListingOptimizeRun> {
        self.rows.lock().ok()?.get(run_id).cloned()
    }
}

#[async_trait]
impl OptimizeRunStore for MemoryOptimizeRunStore {
    async fn create(&self, run: &ListingOptimizeRun) -> Result<(), String> {
        let mut guard = self
            .rows
            .lock()
            .map_err(|_| "MemoryOptimizeRunStore 锁已中毒".to_string())?;
        guard.insert(run.run_id.clone(), run.clone());
        Ok(())
    }

    async fn save_stage(
        &self,
        run_id: &str,
        stage: &str,
        status: &str,
        output: &Value,
        error: &str,
    ) -> Result<(), String> {
        let mut guard = self
            .rows
            .lock()
            .map_err(|_| "MemoryOptimizeRunStore 锁已中毒".to_string())?;
        let run = guard
            .get_mut(run_id)
            .ok_or_else(|| format!("run 不存在: {}", run_id))?;
        match stage {
            "vision" => {
                run.vision_status = status.to_string();
                run.vision_json = output.clone();
                run.vision_error = error.to_string();
            }
            "category" => {
                run.category_status = status.to_string();
                run.category_output = output.clone();
                run.category_error = error.to_string();
            }
            "attributes" => {
                run.attributes_status = status.to_string();
                run.attributes_output = output.clone();
                run.attributes_error = error.to_string();
            }
            "params" => {
                run.params_status = status.to_string();
                run.params_output = output.clone();
                run.params_error = error.to_string();
            }
            "complete" => {
                run.complete_status = status.to_string();
                run.complete_output = output.clone();
                run.complete_error = error.to_string();
            }
            "validate" => {
                run.validate_status = status.to_string();
                run.validate_output = output.clone();
                run.validate_error = error.to_string();
            }
            other => return Err(format!("未知段: {}", other)),
        }
        run.updated_at = now_str();
        Ok(())
    }

    async fn save_finished(&self, run_id: &str, finished_at: &str) -> Result<(), String> {
        let mut guard = self
            .rows
            .lock()
            .map_err(|_| "MemoryOptimizeRunStore 锁已中毒".to_string())?;
        let run = guard
            .get_mut(run_id)
            .ok_or_else(|| format!("run 不存在: {}", run_id))?;
        run.finished_at = finished_at.to_string();
        run.updated_at = now_str();
        Ok(())
    }

    async fn load(&self, run_id: &str) -> Result<Option<ListingOptimizeRun>, String> {
        Ok(self.peek(run_id))
    }

    async fn load_by_draft(&self, draft_id: i64) -> Result<Option<ListingOptimizeRun>, String> {
        let guard = self
            .rows
            .lock()
            .map_err(|_| "MemoryOptimizeRunStore 锁已中毒".to_string())?;
        Ok(guard
            .values()
            .filter(|r| r.draft_id == draft_id)
            .max_by_key(|r| r.created_at.clone())
            .cloned())
    }
}
