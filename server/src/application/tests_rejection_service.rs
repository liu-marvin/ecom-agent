//! `RejectionService` 单元测试（覆盖真实仓储、漏斗 JSON 对象解析、无 URL 防碰撞、捞回重算与 DTO 对齐）。

use std::sync::Arc;

use chrono::Utc;
use platform_spi::{Currency, Decimal, ExecutionContext, Money, PlatformId};
use selection_core::{GateStage, RejectionRecord, SelectionRejectionRepository};
use selection_store::{FunnelSnapshot, SqliteSelectionRejectionRepository};
use serde_json::json;

use crate::adapters::ozon_russia::default_balanced_policy;
use crate::application::sourcing_service::find_v2::PostGateRejection;
use crate::collectors::{MaoziPanelData, MaoziPanelState, RawOzonItem};
use crate::persistence::blocking;
use crate::source_collector::SourceProduct;

use super::{
    num_field, parse_funnel_snapshot, str_field, PreGateRejectionInfo, RejectionQuery,
    RejectionService,
};

fn isolated_repo(tag: &str) -> (Arc<SqliteSelectionRejectionRepository>, std::path::PathBuf) {
    let dir = std::env::temp_dir().join(format!("sel_rej_svc_{tag}_{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    let path = dir.join("test.db");
    let _ = std::fs::remove_file(&path);
    let repo = SqliteSelectionRejectionRepository::open_path(&path).expect("open test repo");
    (Arc::new(repo), dir)
}

fn make_record(task_id: i64, item_id: &str, stage: GateStage) -> RejectionRecord {
    RejectionRecord {
        id: 0,
        tenant_id: "local".to_string(),
        workspace_id: "default".to_string(),
        platform: PlatformId::Ozon,
        currency: "RUB".to_string(),
        task_id,
        task_name: "测试任务".to_string(),
        item_id: item_id.to_string(),
        title: format!("测试商品-{item_id}"),
        image: String::new(),
        item_url: String::new(), // 刻意留空，测试无 URL 防碰撞
        category_name: "家居".to_string(),
        stage,
        reject_code: "low_monthly_sales".to_string(),
        reject_reason: "月销量不足".to_string(),
        listing_price: Money::new(Decimal::from(500), Currency::Rub),
        deal_price: Some(Money::new(Decimal::from(420), Currency::Rub)),
        deal_price_cny: Some(Money::new(Decimal::from(35), Currency::Cny)),
        deal_price_source: "deal_price".to_string(),
        breakeven_price_cny: Some(Money::new(Decimal::from(28), Currency::Cny)),
        expected_margin_at_deal: Some(Decimal::new(15, 2)),
        hypothetical_margin: Some(Decimal::new(22, 2)),
        monthly_sales: 12,
        monthly_sales_amount: Money::new(Decimal::from(3600), Currency::Rub),
        competition_count: 8,
        return_cancel_rate: Some(Decimal::new(4, 2)),
        weight_g: Some(450),
        blue_ocean_score: Some(Decimal::new(785, 1)),
        blue_ocean_grade: "A".to_string(),
        blue_ocean_detail_json: r#"{"score":"78.5","grade":"A","dimensions":[],"estimated_dims":[]}"#
            .to_string(),
        snapshot_json: json!({ "sku": item_id.parse::<i64>().unwrap_or(0), "title": format!("快照-{item_id}"), "price": 500.0 }).to_string(),
        best_source_json: "[]".to_string(),
        overridden: false,
        override_reason: String::new(),
        overridden_by: String::new(),
        overridden_at: String::new(),
        rescued_product_id: 0,
        created_at: Utc::now(),
    }
}

#[test]
fn test_snapshot_field_helpers_and_funnel_parser() {
    let snapshot = json!({ "title": "新标题", "image": "", "monthly_sales": "120", "price": 9.9 });
    assert_eq!(str_field(&snapshot, "title", "旧标题"), "新标题");
    assert_eq!(str_field(&snapshot, "image", "旧图"), "旧图");
    assert_eq!(str_field(&snapshot, "missing", "兜底"), "兜底");
    assert_eq!(num_field(&snapshot, "monthly_sales"), 120.0);
    assert_eq!(num_field(&snapshot, "price"), 9.9);
    assert_eq!(num_field(&snapshot, "missing"), 0.0);

    // 必须同时兼容 Value::Object（db::to_json 自动解析结果）与 Value::String
    let obj = json!({ "seen": 42, "zero_sales": 7, "pre_rejected": 5, "post_rejected": 3, "inserted": 27, "overridden": 1, "by_code": {} });
    let s1 = parse_funnel_snapshot(&obj);
    assert_eq!(s1.seen, 42);
    assert_eq!(s1.zero_sales, 7);
    assert_eq!(s1.inserted, 27);

    let s2 = parse_funnel_snapshot(&json!(obj.to_string()));
    assert_eq!(
        s2,
        FunnelSnapshot {
            seen: 42,
            zero_sales: 7,
            pre_rejected: 5,
            post_rejected: 3,
            inserted: 27,
            overridden: 1,
            by_code: Default::default()
        }
    );
}

#[tokio::test]
async fn test_override_rejects_empty_reason_via_service() {
    let (repo, dir) = isolated_repo("empty_reason");
    let ctx = ExecutionContext::local_default();
    let res = RejectionService::override_with_repo(repo, &ctx, 1, "   ", false).await;
    assert_eq!(res["ok"].as_bool(), Some(false));
    assert!(res["error"].as_str().unwrap_or("").contains("必须填写理由"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn test_list_returns_aligned_dto_and_funnel_merges_object_snapshot() {
    let _guard = crate::tests_support::CONFIG_DB_LOCK.lock().unwrap();
    crate::tests_support::setup_test_db();
    let ctx = ExecutionContext::local_default();
    let task_id = blocking::execute_vals(
        "INSERT INTO tasks (name, target_urls, status, funnel_stats_json) VALUES (?, ?, ?, ?)"
            .to_string(),
        vec![
            json!("漏斗对齐任务"),
            json!("https://ozon.ru/category/1"),
            json!("done"),
            json!(r#"{"seen":30,"zero_sales":4,"inserted":20}"#),
        ],
    )
    .await
    .expect("insert task");

    let repo = RejectionService::repo();
    repo.upsert_rejection(&ctx, &make_record(task_id, "9001", GateStage::PreSource))
        .await
        .expect("insert pre");
    repo.upsert_rejection(&ctx, &make_record(task_id, "9002", GateStage::PostSource))
        .await
        .expect("insert post");

    let funnel = RejectionService::funnel(&ctx, task_id).await;
    assert_eq!(funnel["seen"].as_i64(), Some(30));
    assert_eq!(funnel["zero_sales"].as_i64(), Some(4));
    assert_eq!(funnel["inserted"].as_i64(), Some(20));
    assert_eq!(funnel["pre_rejected"].as_i64(), Some(1));
    assert_eq!(funnel["post_rejected"].as_i64(), Some(1));

    let page = RejectionService::list(
        &ctx,
        task_id,
        RejectionQuery {
            stage: Some("pre_source".to_string()),
            page: 1,
            page_size: 10,
            ..Default::default()
        },
    )
    .await;
    assert_eq!(page["total"].as_u64(), Some(1));
    let item = &page["items"][0];
    assert_eq!(item["stage"].as_str(), Some("pre_source"));
    assert_eq!(item["overridden"].as_bool(), Some(false));
    assert_eq!(item["listing_price_amount"].as_str(), Some("500"));
    assert_eq!(item["deal_price_cny"].as_str(), Some("35"));
    assert_eq!(item["blue_ocean_score"].as_str(), Some("78.5"));
}

#[tokio::test]
async fn test_override_two_records_without_url_do_not_collide_and_is_idempotent() {
    let _guard = crate::tests_support::CONFIG_DB_LOCK.lock().unwrap();
    crate::tests_support::setup_test_db();
    let ctx = ExecutionContext::local_default();
    let task_id = blocking::execute_vals(
        "INSERT INTO tasks (name, target_urls, status) VALUES (?, ?, ?)".to_string(),
        vec![
            json!("防碰撞任务"),
            json!("https://ozon.ru/cat"),
            json!("done"),
        ],
    )
    .await
    .expect("insert task");

    let repo = RejectionService::repo();
    let id1 = repo
        .upsert_rejection(&ctx, &make_record(task_id, "10001", GateStage::PreSource))
        .await
        .expect("rej 1");
    let id2 = repo
        .upsert_rejection(&ctx, &make_record(task_id, "10002", GateStage::PostSource))
        .await
        .expect("rej 2");

    let r1 = RejectionService::override_rejection(&ctx, id1, "核心款式人工保留", false).await;
    let r2 = RejectionService::override_rejection(&ctx, id2, "客单空间可调", false).await;
    assert_eq!(r1["ok"].as_bool(), Some(true), "r1: {r1}");
    assert_eq!(r2["ok"].as_bool(), Some(true), "r2: {r2}");
    let pid1 = r1["rescued_product_id"].as_i64().expect("pid1");
    let pid2 = r2["rescued_product_id"].as_i64().expect("pid2");
    assert_ne!(
        pid1, pid2,
        "两条无 URL 拦截记录捞回不得碰撞复用同一 product_id"
    );

    // 重复捞回同一拦截记录必须幂等返回原 ID
    let r1_again = RejectionService::override_rejection(&ctx, id1, "重复点击", false).await;
    assert_eq!(r1_again["rescued_product_id"].as_i64(), Some(pid1));

    // 验证写回 collected_products 的 numeric blue_ocean_score、is_manual_override 与真实 URL
    let rows = blocking::query_vals(
        "SELECT is_manual_override, manual_override_reason, blue_ocean_score, ozon_url FROM collected_products WHERE id = ?"
            .to_string(),
        vec![json!(pid1)],
    )
    .await
    .expect("query rescued product");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["is_manual_override"].as_i64(), Some(1));
    assert_eq!(
        rows[0]["manual_override_reason"].as_str(),
        Some("核心款式人工保留")
    );
    assert!((rows[0]["blue_ocean_score"].as_f64().unwrap_or(0.0) - 78.5).abs() < 0.01);
    assert_eq!(
        rows[0]["ozon_url"].as_str(),
        Some("https://www.ozon.ru/product/10001/")
    );
}

#[tokio::test]
async fn test_record_pre_and_post_gate_writes_compact_snapshot_and_sources() {
    let _guard = crate::tests_support::CONFIG_DB_LOCK.lock().unwrap();
    crate::tests_support::setup_test_db();
    let ctx = ExecutionContext::local_default();
    let policy = default_balanced_policy();
    let task = json!({ "id": 777, "name": "完整落库测试" });
    let item = RawOzonItem {
        sku: 555666,
        title: "超长测试商品".repeat(40),
        url: "https://www.ozon.ru/product/555666/".to_string(),
        image: "https://cdn.ozon.ru/img.jpg".to_string(),
        price: 1500.0,
        follow_sellers: 12,
        weight_kg: 0.4,
        maozi_panel_state: MaoziPanelState::Present,
        maozi: Some(MaoziPanelData {
            monthly_sales: 40,
            monthly_sales_rub: 48_000.0,
            ..Default::default()
        }),
        ..Default::default()
    };

    let info = PreGateRejectionInfo {
        task: &task,
        item: &item,
        policy: &policy,
        rate: 0.08,
        deal_price_rub: Some(1200.0),
        deal_price_cny: Some(96.0),
        deal_price_source: "deal_price",
        zero_be_cny: Some(45.0),
        intl_shipping_cny: Some(12.0),
        reject_code: "low_zero_be",
        reject_reason: "零采购已超保本",
    };
    let pre_id = RejectionService::record_pre_gate_rejection(&ctx, &info)
        .await
        .expect("pre record");
    assert!(pre_id > 0);
    let pre_rec = RejectionService::repo()
        .get_by_id_sync(&ctx, pre_id)
        .expect("query pre")
        .expect("pre exists");
    let pre_detail: serde_json::Value =
        serde_json::from_str(&pre_rec.blue_ocean_detail_json).expect("pre detail json");
    assert!(
        pre_detail["estimated_dims"]
            .as_array()
            .is_some_and(|arr| arr.iter().any(|v| v.as_str() == Some("price_space"))),
        "搜前拦截的 price_space 必须标记 estimated"
    );
    assert!(
        pre_rec.monthly_sales_amount.amount > Decimal::ZERO,
        "每月销售额不再写死为 0"
    );

    let post_rej = PostGateRejection {
        reject_code: "low_margin".to_string(),
        reject_reason: "利润率低于 25%".to_string(),
        deal_price_rub: Some(1200.0),
        deal_price_cny: Some(96.0),
        deal_price_source: "deal_price".to_string(),
        breakeven_price_cny: Some(88.0),
        expected_profit_cny: Some(11.5),
        expected_margin_at_deal: Some(0.12),
        hypothetical_margin: Some(0.28),
        intl_shipping_cny: Some(12.0),
        evaluated_count: 1,
        best_sources: vec![SourceProduct {
            platform: "1688".to_string(),
            price: 35.0,
            freight_price: 5.0,
            link: "https://detail.1688.com/offer/1.html".to_string(),
            ..Default::default()
        }],
    };
    let post_id =
        RejectionService::record_post_gate_rejection(&ctx, &task, &item, &policy, 0.08, &post_rej)
            .await
            .expect("post record");
    assert_eq!(pre_id, post_id, "同任务同 SKU 幂等覆盖同一拦截行");

    let rec = RejectionService::repo()
        .get_by_id_sync(&ctx, post_id)
        .expect("query")
        .expect("exists");
    assert!(rec.snapshot_json.len() < 2048, "快照体积必须小于 2KB");
    assert!(rec.best_source_json.contains("1688.com"));
    assert!(rec.blue_ocean_score.is_some());
    assert_eq!(rec.item_url, "https://www.ozon.ru/product/555666/");
}

#[tokio::test]
async fn test_override_tolerates_empty_best_source_json() {
    let _guard = crate::tests_support::CONFIG_DB_LOCK.lock().unwrap();
    crate::tests_support::setup_test_db();
    let ctx = ExecutionContext::local_default();
    let task_id = blocking::execute_vals(
        "INSERT INTO tasks (name, target_urls, status) VALUES (?, ?, ?)".to_string(),
        vec![
            json!("空货源串任务"),
            json!("https://ozon.ru/cat"),
            json!("done"),
        ],
    )
    .await
    .expect("insert task");
    let repo = RejectionService::repo();
    let mut rec = make_record(task_id, "20001", GateStage::PreSource);
    rec.best_source_json = String::new();
    let id = repo.upsert_rejection(&ctx, &rec).await.expect("insert rej");

    let res = RejectionService::override_rejection(&ctx, id, "空货源串容忍", false).await;
    assert_eq!(
        res["ok"].as_bool(),
        Some(true),
        "空 best_source_json 不应中断捞回: {res}"
    );
    assert!(res["rescued_product_id"].as_i64().unwrap_or(0) > 0);
}

#[tokio::test]
async fn test_delete_task_cascades_selection_rejections() {
    let _guard = crate::tests_support::CONFIG_DB_LOCK.lock().unwrap();
    crate::tests_support::setup_test_db();
    let ctx = ExecutionContext::local_default();
    let task_id = blocking::execute_vals(
        "INSERT INTO tasks (name, target_urls, status) VALUES (?, ?, ?)".to_string(),
        vec![
            json!("级联清理任务"),
            json!("https://ozon.ru/cat"),
            json!("done"),
        ],
    )
    .await
    .expect("insert task");
    let repo = RejectionService::repo();
    repo.upsert_rejection(&ctx, &make_record(task_id, "30001", GateStage::PreSource))
        .await
        .expect("insert rej");

    crate::application::task_service::TaskService::delete(task_id).await;

    let left = blocking::query_vals(
        "SELECT COUNT(1) AS cnt FROM selection_rejections WHERE task_id = ?".to_string(),
        vec![json!(task_id)],
    )
    .await
    .expect("count rejections");
    assert_eq!(
        left.first().and_then(|r| r["cnt"].as_i64()).unwrap_or(-1),
        0,
        "删除任务必须级联清理 selection_rejections"
    );
}

#[tokio::test]
async fn test_list_redesign_candidate_and_redesign_only_filter() {
    let _guard = crate::tests_support::CONFIG_DB_LOCK.lock().unwrap();
    crate::tests_support::setup_test_db();
    let ctx = ExecutionContext::local_default();
    let task_id = blocking::execute_vals(
        "INSERT INTO tasks (name, target_urls, status) VALUES (?, ?, ?)".to_string(),
        vec![
            json!("可改造池过滤任务"),
            json!("https://ozon.ru/cat"),
            json!("done"),
        ],
    )
    .await
    .expect("insert task");

    let repo = RejectionService::repo();
    let mut hit = make_record(task_id, "40001", GateStage::PostSource);
    hit.reject_code = "drop_stress_failed".to_string();
    hit.blue_ocean_score = Some(Decimal::new(765, 1));
    repo.upsert_rejection(&ctx, &hit).await.expect("insert hit");

    let mut non_hit = make_record(task_id, "40002", GateStage::PreSource);
    non_hit.reject_code = "red_ocean_sellers".to_string();
    non_hit.blue_ocean_score = Some(Decimal::new(820, 1));
    repo.upsert_rejection(&ctx, &non_hit)
        .await
        .expect("insert non-hit");

    let page = RejectionService::list(
        &ctx,
        task_id,
        RejectionQuery {
            redesign_only: Some(true),
            page: 1,
            page_size: 10,
            ..Default::default()
        },
    )
    .await;
    assert_eq!(page["total"].as_u64(), Some(1));
    assert_eq!(page["items"][0]["item_id"].as_str(), Some("40001"));
    assert_eq!(page["items"][0]["redesign_candidate"].as_bool(), Some(true));
}
