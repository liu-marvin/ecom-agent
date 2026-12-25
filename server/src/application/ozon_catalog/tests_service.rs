//! [`super::service`] 的单元测试：同步选项校验与写库编排。

use super::*;
use crate::application::ozon_catalog::model::CatalogAttribute;

fn repo() -> OzonCategoryCatalogRepository {
    OzonCategoryCatalogRepository::in_memory()
}

#[test]
fn sync_options_validate_rejects_unknown_source() {
    let mut o = SyncOptions::default();
    assert!(o.validate().is_ok());

    o.source = "seller_api".into();
    assert!(o.validate().is_ok());

    o.source = "seller_cookie".into();
    assert!(o.validate().is_ok());

    o.source = "bogus".into();
    let err = o.validate().unwrap_err();
    assert!(err.contains("未知数据源"), "错误文案应指明问题: {err}");
}

/// 默认配置必须是全量（修复旧 `start=20, count=3138` 只覆盖部分类目）。
#[test]
fn default_options_are_full_range() {
    let o = SyncOptions::default();
    assert_eq!(o.start, 0, "默认不应跳过前 N 个类目");
    assert_eq!(o.count, 0, "count=0 表示全量");
    assert!(o.with_attributes);
    assert!(!o.reset, "默认增量 upsert，不清空");
    assert_eq!(o.source, SOURCE_SELLER_API);
}

/// `reset` 必须先清空目录，否则旧行（尤其 type_id 已被覆盖 bug 清空的暂存行）
/// 会与新拉取的树结构混在一起。
#[tokio::test]
async fn reset_clears_catalog_before_resync() {
    let svc = CatalogSyncService::new(repo(), None);
    // 预置旧数据：一条正常行 + 一条 (cid, 0) 暂存行。
    svc.repo
        .upsert_tree_fields(&[
            CatalogNode {
                description_category_id: 1,
                type_id: 100,
                is_leaf: true,
                name_ru: "旧类目".into(),
                source: SOURCE_SELLER_API.into(),
                ..Default::default()
            },
            CatalogNode {
                description_category_id: 2,
                type_id: 0,
                is_leaf: false,
                name_ru: String::new(),
                source: "legacy_migration".into(),
                ..Default::default()
            },
        ])
        .unwrap();
    svc.repo
        .upsert_attribute_fields(&[(2, 0, r#"[{"id":85}]"#.to_string(), 1)])
        .unwrap();
    assert_eq!(svc.repo.stats().unwrap().0, 2);

    let cleared = svc.clear_catalog().await.unwrap();
    assert_eq!(cleared, 2, "应清空全部旧行");
    let (rows, leaves, covered, attrs) = svc.repo.stats().unwrap();
    assert_eq!(rows, 0);
    assert_eq!(leaves, 0);
    assert_eq!(covered, 0);
    assert_eq!(attrs, 0);

    // 清空后重新同步的数据不会与旧行混合。
    svc.write_tree(vec![CatalogNode {
        description_category_id: 3,
        type_id: 300,
        is_leaf: true,
        name_ru: "新类目".into(),
        source: SOURCE_SELLER_API.into(),
        ..Default::default()
    }])
    .await
    .unwrap();
    assert!(svc.repo.find(1, 100).unwrap().is_none(), "旧行应已消失");
    assert!(svc.repo.find(2, 0).unwrap().is_none(), "暂存行应已消失");
    assert!(svc.repo.find(3, 300).unwrap().is_some(), "新行应存在");
}

#[test]
fn build_attr_payload_serializes_attributes() {
    let svc = CatalogSyncService::new(repo(), None);
    let attrs = vec![
        CatalogAttribute::from_seller_api(&json!({ "id": 85, "name": "Бренд" })),
        CatalogAttribute::from_seller_api(&json!({ "id": 4389, "name": "Страна" })),
    ];
    let (cid, tid, json_str, count) = svc.build_attr_payload(1, 100, &attrs);
    assert_eq!(cid, 1);
    assert_eq!(tid, 100);
    assert_eq!(count, 2);

    let parsed: Value = serde_json::from_str(&json_str).unwrap();
    assert_eq!(parsed.as_array().unwrap().len(), 2);
    assert_eq!(parsed[0]["id"], json!(85));
    // 兼容旧读方的别名必须存在。
    assert!(parsed[0].get("attribute_complex_id").is_some());
}

#[test]
fn status_reports_stats_and_state() {
    let svc = CatalogSyncService::new(repo(), None);
    let nodes = vec![CatalogNode {
        description_category_id: 1,
        type_id: 100,
        is_leaf: true,
        name_ru: "A".into(),
        source: SOURCE_SELLER_API.into(),
        ..Default::default()
    }];
    svc.repo.upsert_tree_fields(&nodes).unwrap();
    svc.repo
        .upsert_attribute_fields(&[(1, 100, r#"[{"id":85}]"#.to_string(), 1)])
        .unwrap();

    let s = svc.status();
    assert_eq!(s["ok"], true);
    assert_eq!(s["stats"]["rows"], json!(1));
    assert_eq!(s["stats"]["leaves"], json!(1));
    assert_eq!(s["stats"]["covered"], json!(1));
    assert_eq!(s["stats"]["attributes"], json!(1));
    assert_eq!(
        s["stats"]["by_source"][0]["source"],
        json!(SOURCE_SELLER_API)
    );
    assert!(s["state"].get("status").is_some());
}

/// 树字段与属性字段分列写：两次写入互不覆盖。
#[test]
fn tree_and_attr_writes_are_independent() {
    let svc = CatalogSyncService::new(repo(), None);
    let node = CatalogNode {
        description_category_id: 75971892,
        type_id: 971010854,
        parent_category_id: 15621031,
        depth: 2,
        is_leaf: true,
        name_ru: "Одежда для велоспорта".into(),
        name_zh: "骑行服".into(),
        path_ru: "Одежда > Спортивная одежда".into(),
        source: SOURCE_SELLER_API.into(),
        ..Default::default()
    };

    // 先写树，再写属性。
    let rt = tokio::runtime::Runtime::new().unwrap();
    rt.block_on(async {
        svc.write_tree(vec![node.clone()]).await.unwrap();
        let attrs = vec![CatalogAttribute::from_seller_api(&json!({ "id": 85 }))];
        svc.write_attrs(vec![svc.build_attr_payload(75971892, 971010854, &attrs)])
            .await
            .unwrap();
        // 再写一次树（模拟重新同步）。
        svc.write_tree(vec![node]).await.unwrap();
    });

    let row = svc
        .repo
        .find(75971892, 971010854)
        .unwrap()
        .expect("行应存在");
    assert_eq!(row.name_ru, "Одежда для велоспорта", "类目名被覆盖");
    assert_eq!(row.name_zh, "骑行服");
    assert_eq!(row.parent_category_id, 15621031);
    assert_eq!(row.attribute_count, 1, "属性被树同步抹掉");
}

/// 属性为空时 `write_attrs` 不写库（不覆盖已有属性）。
#[test]
fn write_attrs_skips_empty_payload() {
    let svc = CatalogSyncService::new(repo(), None);
    let rt = tokio::runtime::Runtime::new().unwrap();
    let written = rt
        .block_on(async { svc.write_attrs(vec![(1, 100, "[]".to_string(), 0)]).await })
        .unwrap();
    assert_eq!(written, 0);
}
