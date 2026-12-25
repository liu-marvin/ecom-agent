//! 卖点图草稿的内存实现（单测用，不触库）。

use std::collections::HashMap;
use std::sync::Mutex;

use async_trait::async_trait;
use serde_json::Value;

use super::draft_store::DraftStore;
use super::selling_point_models::SellingPointDraft;

/// 内存实现：单测用（不触库，因此三段链可在纯同步环境下端到端跑通）。
#[derive(Default)]
pub struct MemoryDraftStore {
    pub(crate) rows: Mutex<HashMap<String, SellingPointDraft>>,
}

impl MemoryDraftStore {
    pub fn new() -> Self {
        Self::default()
    }

    /// 当前存了几份草稿。
    pub fn len(&self) -> usize {
        self.rows.lock().map(|g| g.len()).unwrap_or(0)
    }

    /// 是否为空。
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// 同步读（测试断言用）。
    pub fn peek(&self, trace_id: &str) -> Option<SellingPointDraft> {
        self.rows.lock().ok()?.get(trace_id).cloned()
    }

    /// 就地改一份草稿；不存在则忽略。
    fn mutate<F: FnOnce(&mut SellingPointDraft)>(
        &self,
        trace_id: &str,
        f: F,
    ) -> Result<(), String> {
        let mut guard = self
            .rows
            .lock()
            .map_err(|_| "MemoryDraftStore 锁已中毒".to_string())?;
        match guard.get_mut(trace_id) {
            Some(d) => {
                f(d);
                Ok(())
            }
            None => Err(format!("草稿不存在: {}", trace_id)),
        }
    }
}

#[async_trait]
impl DraftStore for MemoryDraftStore {
    async fn create(&self, draft: &SellingPointDraft) -> Result<(), String> {
        let mut guard = self
            .rows
            .lock()
            .map_err(|_| "MemoryDraftStore 锁已中毒".to_string())?;
        guard.insert(draft.trace_id.clone(), draft.clone());
        Ok(())
    }

    async fn save_vision(
        &self,
        trace_id: &str,
        status: &str,
        payload: &Value,
        error: &str,
    ) -> Result<(), String> {
        self.mutate(trace_id, |d| {
            d.vision_status = status.to_string();
            d.vision_json = payload.clone();
            d.vision_error = error.to_string();
        })
    }

    async fn save_reason(
        &self,
        trace_id: &str,
        status: &str,
        payload: &Value,
        error: &str,
    ) -> Result<(), String> {
        self.mutate(trace_id, |d| {
            d.reason_status = status.to_string();
            d.reason_json = payload.clone();
            d.reason_error = error.to_string();
        })
    }

    async fn save_image(
        &self,
        trace_id: &str,
        status: &str,
        urls: &[String],
        error: &str,
    ) -> Result<(), String> {
        self.mutate(trace_id, |d| {
            d.image_status = status.to_string();
            d.image_urls = urls.to_vec();
            d.image_error = error.to_string();
        })
    }

    async fn load(&self, trace_id: &str) -> Result<Option<SellingPointDraft>, String> {
        Ok(self.peek(trace_id))
    }
}
