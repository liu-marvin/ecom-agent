//! P3 · 并发闸与批量执行（设计 §4.2「并发」）。
//!
//! # 闸门在哪里
//!
//! P1 在 [`crate::ai::AiModule`] 里**建好了**三路 `Semaphore` 却没有任何
//! `acquire`——即「有闸无门」。P3 把闸门的**唯一真相源**下沉到本模块：
//!
//! - [`limit_for`]：进程级三路信号量（text / vision / image），首次取用时按配置定容；
//! - [`crate::ai::AiModule`] 的 `text_limit()` / `vision_limit()` / `image_limit()`
//!   现在都从本模块取，因此「AiModule 暴露的闸」与「provider 实际 acquire 的闸」
//!   是同一个对象（`Arc::ptr_eq` 成立），不会出现两套限流各限各的。
//!
//! # 为什么容量在首次取用时固定
//!
//! 运行期改 `max_concurrency` 不重建信号量：tokio 的 `Semaphore` 支持
//! `add_permits` 但不支持缩容，中途缩容会产生「已发出的 permit 超过新容量」的
//! 不一致状态。桌面端单进程场景下，配置变更走重启即可。
//!
//! # 批量
//!
//! [`run_batch`] 用 [`tokio::task::JoinSet`] 并发执行，**不引入 `futures` crate**
//! （P3 铁律：零新依赖）。返回逐项结果并按输入顺序排序，**允许部分成功**——
//! 一张图失败不该让另外九张的结果一起丢掉。

use std::collections::HashSet;
use std::future::Future;
use std::sync::{Arc, OnceLock};

use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tokio::task::JoinSet;

use crate::ai::config::{AiConfig, Capability};
use crate::ai::error::AiError;

/// 文本通道闸（首次取用时定容）。
static TEXT_LIMIT: OnceLock<Arc<Semaphore>> = OnceLock::new();
/// 视觉通道闸。
static VISION_LIMIT: OnceLock<Arc<Semaphore>> = OnceLock::new();
/// 图像通道闸。
static IMAGE_LIMIT: OnceLock<Arc<Semaphore>> = OnceLock::new();

fn cell_of(capability: Capability) -> &'static OnceLock<Arc<Semaphore>> {
    match capability {
        Capability::Text => &TEXT_LIMIT,
        Capability::Vision => &VISION_LIMIT,
        Capability::Image => &IMAGE_LIMIT,
    }
}

/// 取某通道的进程级并发闸；首次调用按 `max_concurrency` 定容（下限 1）。
///
/// 同一通道无论被调用多少次、由谁调用，返回的都是**同一个** `Arc<Semaphore>`。
pub fn limit_for(capability: Capability, max_concurrency: usize) -> Arc<Semaphore> {
    cell_of(capability)
        .get_or_init(|| {
            let permits = max_concurrency.max(1);
            log::debug!(
                "[AI][concurrency] {} 闸门定容 = {}",
                capability.as_str(),
                permits
            );
            Arc::new(Semaphore::new(permits))
        })
        .clone()
}

/// 按三路配置一次性建好全部闸门（`AiModule` 首次装配时调用）。
///
/// 幂等：已建过的通道保持原容量不变。
pub fn install_limits(config: &AiConfig) -> (Arc<Semaphore>, Arc<Semaphore>, Arc<Semaphore>) {
    (
        limit_for(Capability::Text, config.text.max_concurrency),
        limit_for(Capability::Vision, config.vision.max_concurrency),
        limit_for(Capability::Image, config.image.max_concurrency),
    )
}

/// 当前通道闸门的剩余许可数（诊断/测试用）。
pub fn available_permits(capability: Capability, max_concurrency: usize) -> usize {
    limit_for(capability, max_concurrency).available_permits()
}

/// 获取一个通道许可；持有期间该通道的在途请求数不超过闸门容量。
///
/// 返回 `None` 表示信号量已被关闭（本项目从不关闭，故正常情况恒为 `Some`）。
/// 拿不到许可时**不**阻断调用——限流的目的是削峰，不是丢请求。
pub async fn acquire(
    capability: Capability,
    max_concurrency: usize,
) -> Option<OwnedSemaphorePermit> {
    match limit_for(capability, max_concurrency).acquire_owned().await {
        Ok(permit) => Some(permit),
        Err(e) => {
            log::warn!(
                "[AI][concurrency] {} 闸门已关闭，本次调用不限流: {}",
                capability.as_str(),
                e
            );
            None
        }
    }
}

/// 批量执行中单个条目的结果。
///
/// 保留 `index` 是刻意的：调用方几乎总要把结果映射回原始输入
/// （比如「第 3 张图失败了」），只返回 `Vec<Result<_>>` 在部分失败时容易错位。
#[derive(Debug)]
pub struct BatchItemResult<T> {
    /// 在输入切片中的下标（从 0 开始）。
    pub index: usize,
    /// 该条目的执行结果。
    pub result: Result<T, AiError>,
}

impl<T> BatchItemResult<T> {
    /// 是否成功。
    pub fn is_ok(&self) -> bool {
        self.result.is_ok()
    }
}

/// 统计批量结果中的成功 / 失败条数。
pub fn count_outcome<T>(results: &[BatchItemResult<T>]) -> (usize, usize) {
    let ok = results.iter().filter(|r| r.is_ok()).count();
    (ok, results.len() - ok)
}

/// 在给定闸门下并发执行 `items`，返回**与输入等长、按 index 升序**的逐项结果。
///
/// 特性：
/// - 并发度由 `sem` 控制（传 [`limit_for`] 的返回值即可与全局闸共享额度）；
/// - 允许部分成功：单项失败只影响该项的 `result`；
/// - 子任务 panic / 被取消也不会丢条目：缺失的下标会被补成
///   [`AiError::Config`]（内部错误），保证返回长度 == 输入长度。
///
/// # 示例
///
/// ```ignore
/// let sem = limit_for(Capability::Image, 2);
/// let results = run_batch(sem, prompts, |_, p| async move { provider.generate(p).await }).await;
/// ```
pub async fn run_batch<I, T, F, Fut>(
    sem: Arc<Semaphore>,
    items: Vec<I>,
    f: F,
) -> Vec<BatchItemResult<T>>
where
    I: Send + 'static,
    T: Send + 'static,
    F: Fn(usize, I) -> Fut + Send + Sync + Clone + 'static,
    Fut: Future<Output = Result<T, AiError>> + Send + 'static,
{
    let total = items.len();
    if total == 0 {
        return Vec::new();
    }

    let mut set: JoinSet<BatchItemResult<T>> = JoinSet::new();
    for (index, item) in items.into_iter().enumerate() {
        let sem = sem.clone();
        let task = f.clone();
        set.spawn(async move {
            // permit 在本 async 块结束时释放；拿不到（闸门关闭）则不限流执行。
            let _permit = sem.acquire_owned().await.ok();
            BatchItemResult {
                index,
                result: task(index, item).await,
            }
        });
    }

    let mut out: Vec<BatchItemResult<T>> = Vec::with_capacity(total);
    while let Some(joined) = set.join_next().await {
        match joined {
            Ok(item) => out.push(item),
            Err(e) => log::error!("[AI][concurrency] 批量子任务异常终止: {}", e),
        }
    }

    // 补齐因 panic / 取消而缺失的下标，保证「返回长度 == 输入长度」这一契约。
    if out.len() < total {
        let present: HashSet<usize> = out.iter().map(|r| r.index).collect();
        for index in 0..total {
            if !present.contains(&index) {
                out.push(BatchItemResult {
                    index,
                    result: Err(AiError::Config(
                        "批量子任务异常终止（panic 或被取消），该条目无结果".to_string(),
                    )),
                });
            }
        }
    }

    out.sort_by_key(|r| r.index);
    let (ok, failed) = count_outcome(&out);
    log::info!(
        "[AI][concurrency] 批量完成 | 总数={} 成功={} 失败={}",
        total,
        ok,
        failed
    );
    out
}

#[cfg(test)]
#[path = "tests_concurrency.rs"]
mod tests_concurrency;
