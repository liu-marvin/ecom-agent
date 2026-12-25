//! 货源平台标识、通道终态与补齐筛选的回归测试。
//!
//! 核心不变量：`source_status=complete` 的商品仍可被补采（旧链路被
//! `list_for_task` 的 pending/partial 过滤挡住，导致先跑的平台独占）。

use super::attempts::summarize;
use super::persistence::resolve_platform;
use super::SourcingService;
use crate::db;
use crate::persistence::repositories::{RusqliteSourceAttemptRepository, SourceAttemptRow};
use crate::source_collector::{SourceFindResult, SourceProduct};
use crate::tests_support::CONFIG_DB_LOCK;
use serde_json::json;

fn source(link: &str, platform: &str) -> SourceProduct {
    SourceProduct {
        link: link.to_string(),
        platform: platform.to_string(),
        ..Default::default()
    }
}

#[test]
fn test_resolve_platform_prefers_link_domain() {
    assert_eq!(
        resolve_platform(&source("https://detail.1688.com/offer/1.html", "pdd")),
        "1688",
        "链接域名是硬证据，应覆盖采集器写入的字段"
    );
    assert_eq!(
        resolve_platform(&source(
            "https://mobile.yangkeduo.com/goods.html?gid=2",
            "1688"
        )),
        "pdd"
    );
    assert_eq!(
        resolve_platform(&source("", "pdd")),
        "pdd",
        "无链接时回退字段"
    );
    assert_eq!(resolve_platform(&source("https://example.com/x", "")), "");
}

#[test]
fn test_summarize_distinguishes_failed_from_no_result() {
    let found = summarize("pdd", &[SourceFindResult::Found(source("", "pdd"))]);
    assert_eq!(found.status, "found");
    assert_eq!(found.found_count, 1);

    let no_result = summarize("1688", &[SourceFindResult::ImageSearchNoResult]);
    assert_eq!(
        no_result.status, "no_result",
        "图搜无同款是合法的无货源，不该反复重采"
    );

    let failed = summarize(
        "pdd",
        &[SourceFindResult::PageError(
            "拼多多弹出滑块验证".to_string(),
        )],
    );
    assert_eq!(failed.status, "failed");
    assert!(failed.reason.contains("滑块"));

    let not_logged_in = summarize("1688", &[SourceFindResult::Ali1688NotLoggedIn]);
    assert_eq!(not_logged_in.status, "failed");

    let empty = summarize("pdd", &[]);
    assert_eq!(empty.status, "failed", "通道无任何返回说明会话不可用");
}

#[test]
fn test_mark_written_downgrades_found_when_nothing_was_stored() {
    let mut o = summarize("pdd", &[SourceFindResult::Found(source("", "pdd"))]);
    super::attempts::mark_written(&mut o, 0);
    assert_eq!(o.status, "no_result", "通道有返回但没入库，不应记成已采到");
    assert_eq!(o.found_count, 0);

    let mut o2 = summarize("pdd", &[SourceFindResult::Found(source("", "pdd"))]);
    super::attempts::mark_written(&mut o2, 2);
    assert_eq!(o2.status, "found");
    assert_eq!(o2.found_count, 2);

    let mut o3 = summarize(
        "pdd",
        &[SourceFindResult::PageError("滑块验证".to_string())],
    );
    super::attempts::mark_written(&mut o3, 0);
    assert_eq!(o3.status, "failed", "通道失败不能被入库条数改写");
}

#[test]
fn test_resolve_platforms_single_and_both() {
    assert_eq!(
        SourcingService::resolve_platforms("1688", true, false).unwrap(),
        vec!["1688"]
    );
    assert_eq!(
        SourcingService::resolve_platforms("pdd", false, false).unwrap(),
        vec!["pdd"],
        "单平台显式指定时尊重用户选择"
    );
    assert_eq!(
        SourcingService::resolve_platforms("both", true, true).unwrap(),
        vec!["1688", "pdd"]
    );
    assert_eq!(
        SourcingService::resolve_platforms("both", true, false).unwrap(),
        vec!["1688"],
        "拼多多开关关闭时 both 退化为只跑 1688，不报错"
    );
    assert!(SourcingService::resolve_platforms("1688", false, true).is_err());
    assert!(SourcingService::resolve_platforms("both", false, false).is_err());
    assert!(SourcingService::resolve_platforms("jd", true, true).is_err());
}

/// 复现旧 bug：complete 商品因 source_status 过滤永远等不到另一平台的补采。
#[tokio::test]
async fn test_complete_product_still_needs_missing_platform() {
    let _guard = CONFIG_DB_LOCK.lock().unwrap();
    // 独立目录：不与其它 DB 测试共用临时库，避免互相删文件导致 readonly database。
    let prev_dir = std::env::var("DATA_DIR").ok();
    let dir = std::env::temp_dir().join(format!("ai_tool_attempts_test_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::env::set_var("DATA_DIR", &dir);
    db::reset_for_test();
    {
        let conn = db::db().lock().unwrap();
        conn.execute(
            "INSERT INTO collected_products (id, task_id, title, source_status) \
             VALUES (901, 77, '家电', 'complete')",
            [],
        )
        .unwrap();
    }

    let needs = |platform: &'static str| async move {
        RusqliteSourceAttemptRepository::product_ids_needing_platform(77, platform)
            .await
            .unwrap()
    };
    assert!(
        needs("pdd").await.contains(&901),
        "complete 商品缺少拼多多终态时仍应可补采"
    );

    let upsert = |status: &'static str, found: i64, platform: &'static str| async move {
        RusqliteSourceAttemptRepository::upsert(&SourceAttemptRow {
            product_id: 901,
            task_id: 77,
            platform: platform.to_string(),
            status: status.to_string(),
            found_count: found,
            reason: String::new(),
        })
        .await
        .unwrap();
    };

    upsert("no_result", 0, "pdd").await;
    assert!(!needs("pdd").await.contains(&901), "合法无同款不重采");
    assert!(needs("1688").await.contains(&901), "两个平台终态互不干扰");

    upsert("failed", 0, "pdd").await;
    assert!(needs("pdd").await.contains(&901), "通道失败要重新补采");

    upsert("found", 2, "pdd").await;
    assert!(!needs("pdd").await.contains(&901), "已采到不重采");

    match prev_dir {
        Some(v) => std::env::set_var("DATA_DIR", v),
        None => std::env::remove_var("DATA_DIR"),
    }
}

// =====================================================================
// 第 2 层：让「同一商品同时有 1688 + 拼多多」成为稳定结果
// =====================================================================

/// 补齐链路不能因任务级 cookie 为空就剔除 1688：全局 ozon.a1688_cookie 是合法来源，
/// 即时链路（worker_setup）早已这么回退，两条链路口径必须一致。
#[test]
fn test_resolve_source_cookie_prefers_task_then_global() {
    let global = json!({ "a1688_cookie": "global-token" });
    assert_eq!(
        SourcingService::resolve_source_cookie(&json!({ "cookie": "task-token" }), &global),
        "task-token",
        "任务级 cookie 优先"
    );
    assert_eq!(
        SourcingService::resolve_source_cookie(&json!({ "cookie": "" }), &global),
        "global-token",
        "任务级为空应回退全局"
    );
    assert_eq!(
        SourcingService::resolve_source_cookie(&json!({}), &global),
        "global-token",
        "任务级缺字段应回退全局"
    );
    assert_eq!(
        SourcingService::resolve_source_cookie(&json!({}), &json!({})),
        "",
        "两处都没有时应为空，交由 resolve_platforms 判定通道不可用"
    );
}

/// both 在「任务级 cookie 空 + 全局有值」时必须保留 1688，否则整批只落拼多多。
#[test]
fn test_both_keeps_1688_when_global_cookie_exists() {
    let cookie = SourcingService::resolve_source_cookie(
        &json!({}),
        &json!({ "a1688_cookie": "global-token" }),
    );
    let platforms = SourcingService::resolve_platforms("both", !cookie.is_empty(), true).unwrap();
    assert_eq!(
        platforms,
        vec!["1688", "pdd"],
        "全局 cookie 生效时两通道都要跑"
    );
}

/// 去重键必须带 platform：不同平台的同一 link 不应互相吞掉；
/// link 为空时退化为按 (product_id, platform) 去重，防止无链接货源被反复补写。
#[test]
fn test_source_dedup_query_is_scoped_by_platform() {
    use crate::persistence::repositories::source_repository::source_dedup_query;
    let (sql, params) = source_dedup_query(7, "pdd", "https://pifa.pinduoduo.com/x");
    assert!(sql.contains("platform=?"), "SQL 必须按平台约束: {}", sql);
    assert!(
        sql.contains("platform='' OR platform IS NULL"),
        "历史行 platform 为空（不回填）也应被去重命中: {}",
        sql
    );
    assert_eq!(params.len(), 3);
    assert_eq!(params[1], json!("pdd"));

    let (sql_empty, params_empty) = source_dedup_query(7, "1688", "");
    assert!(
        sql_empty.contains("link='' OR link IS NULL"),
        "空 link 应按平台去重: {}",
        sql_empty
    );
    assert_eq!(params_empty.len(), 2);
    assert_eq!(params_empty[1], json!("1688"));
}

/// 补齐链路按平台各跑一次 process_product_sources，第二个平台不得再置 selected=1，
/// 否则同一商品出现多条「被选货源」且主表定价被后跑的平台覆盖。
#[test]
fn test_should_select_source_only_for_first_platform() {
    use super::process::should_select_source;
    assert_eq!(should_select_source(0, false), 1);
    assert_eq!(
        should_select_source(0, true),
        0,
        "已有被选货源时，另一平台的首条不得再置 1"
    );
    assert_eq!(should_select_source(1, false), 0);
}

/// 全部不达标时的诊断必须能看出两个通道各自产出了多少条，
/// 否则日志只有一句「整体丢弃」，无法判断是某个平台没采到还是都没利润。
#[test]
fn test_platform_breakdown_counts_both_channels() {
    use super::find::platform_breakdown;
    let found = |p: &str| {
        SourceFindResult::Found(SourceProduct {
            platform: p.to_string(),
            ..Default::default()
        })
    };
    let s = vec![
        found("1688"),
        found("1688"),
        found("pdd"),
        SourceFindResult::ImageSearchNoResult,
    ];
    let text = platform_breakdown(&s);
    assert!(text.contains("1688=2"), "实际: {}", text);
    assert!(text.contains("pdd=1"), "实际: {}", text);
}
