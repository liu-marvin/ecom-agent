//! `concurrency.rs` 中 `mod tests` 的测试代码。
//!
//! 从生产文件抽出，避免实现与测试混排；模块内 `use super::*;` 指向原生产模块，
//! 语义与抽出前一致。

use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

#[test]
fn test_limit_for_is_process_wide_singleton() {
    let a = limit_for(Capability::Text, 8);
    let b = limit_for(Capability::Text, 99);
    assert!(Arc::ptr_eq(&a, &b), "同一通道必须复用同一个闸门");
    assert!(
        !Arc::ptr_eq(&a, &limit_for(Capability::Image, 2)),
        "不同通道必须是各自独立的闸门"
    );
}

#[test]
fn test_install_limits_is_idempotent() {
    let cfg = AiConfig::default();
    let (t1, v1, i1) = install_limits(&cfg);
    let (t2, v2, i2) = install_limits(&cfg);
    assert!(Arc::ptr_eq(&t1, &t2));
    assert!(Arc::ptr_eq(&v1, &v2));
    assert!(Arc::ptr_eq(&i1, &i2));
}

#[tokio::test]
async fn test_acquire_releases_permit_on_drop() {
    // 用局部信号量断言 permit 语义，避免与全局闸门的其他用例互相干扰。
    let sem = Arc::new(Semaphore::new(1));
    let permit = sem.clone().acquire_owned().await.expect("应能取到许可");
    assert_eq!(sem.available_permits(), 0);
    drop(permit);
    assert_eq!(sem.available_permits(), 1, "permit 释放后额度应回补");
}

#[tokio::test]
async fn test_run_batch_returns_indexed_results_in_order() {
    let sem = Arc::new(Semaphore::new(4));
    let results = run_batch(sem, vec![10usize, 20, 30], |i, v| async move {
        // 让完成顺序与输入顺序错开，验证排序确实生效。
        tokio::time::sleep(Duration::from_millis(((3 - i) * 5) as u64)).await;
        Ok::<_, AiError>(v * 2)
    })
    .await;

    assert_eq!(results.len(), 3);
    assert_eq!(results[0].index, 0);
    assert_eq!(results[1].index, 1);
    assert_eq!(results[2].index, 2);
    assert_eq!(*results[0].result.as_ref().expect("第 0 项应成功"), 20);
    assert_eq!(*results[2].result.as_ref().expect("第 2 项应成功"), 60);
}

#[tokio::test]
async fn test_run_batch_allows_partial_success() {
    let sem = Arc::new(Semaphore::new(2));
    let results = run_batch(sem, vec![1i32, 2, 3, 4], |_, v| async move {
        if v % 2 == 0 {
            Err(AiError::Config(format!("第 {} 项配置错误", v)))
        } else {
            Ok(v)
        }
    })
    .await;

    let (ok, failed) = count_outcome(&results);
    assert_eq!(ok, 2, "奇数项应成功");
    assert_eq!(failed, 2, "偶数项应失败但不影响其他项");
    assert!(results[1].result.is_err());
    assert_eq!(*results[2].result.as_ref().expect("第 3 项应成功"), 3);
}

#[tokio::test]
async fn test_run_batch_respects_semaphore_capacity() {
    let sem = Arc::new(Semaphore::new(2));
    let inflight = Arc::new(AtomicUsize::new(0));
    let peak = Arc::new(AtomicUsize::new(0));

    let inflight_c = inflight.clone();
    let peak_c = peak.clone();
    let results = run_batch(sem, (0..8).collect::<Vec<usize>>(), move |_, v| {
        let inflight = inflight_c.clone();
        let peak = peak_c.clone();
        async move {
            let now = inflight.fetch_add(1, Ordering::SeqCst) + 1;
            peak.fetch_max(now, Ordering::SeqCst);
            tokio::time::sleep(Duration::from_millis(10)).await;
            inflight.fetch_sub(1, Ordering::SeqCst);
            Ok::<_, AiError>(v)
        }
    })
    .await;

    assert_eq!(results.len(), 8);
    assert!(
        peak.load(Ordering::SeqCst) <= 2,
        "并发峰值 {} 超过闸门容量 2",
        peak.load(Ordering::SeqCst)
    );
}

#[tokio::test]
async fn test_run_batch_empty_input() {
    let sem = Arc::new(Semaphore::new(2));
    let results: Vec<BatchItemResult<usize>> =
        run_batch(sem, Vec::<usize>::new(), |_, v| async move { Ok(v) }).await;
    assert!(results.is_empty());
}

#[tokio::test]
async fn test_run_batch_backfills_panicked_items() {
    let sem = Arc::new(Semaphore::new(4));
    let results = run_batch(sem, vec![0usize, 1, 2], |i, v| async move {
        if i == 1 {
            panic!("模拟子任务 panic");
        }
        Ok::<_, AiError>(v)
    })
    .await;

    assert_eq!(results.len(), 3, "panic 的条目也必须占位，保证长度契约");
    assert!(results[1].result.is_err(), "panic 条目应落为错误而非丢失");
    assert!(results[0].result.is_ok());
    assert!(results[2].result.is_ok());
}
