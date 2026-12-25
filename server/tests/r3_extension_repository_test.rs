//! R3 多 SKU / 详情扩展 Repository 集成测试。
//! 验证 `product_skus` 与 `listing_details` 两张新表的读写语义，作为后续填充 SKU / 补全详情的护栏。
use ai_tool_core::domain::{ListingDetail, Sku};
use ai_tool_core::persistence::blocking;
use ai_tool_core::persistence::repositories::{
    ListingDetailRepository, ProductSkuRepository, RusqliteListingDetailRepository,
    RusqliteProductSkuRepository,
};
use serde_json::json;
use std::time::{SystemTime, UNIX_EPOCH};

fn setup_test_data_dir() -> String {
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("ai-product-tool-test-r3-{}", ts));
    std::fs::create_dir_all(&dir).unwrap();
    std::env::set_var("DATA_DIR", &dir);
    dir.to_string_lossy().to_string()
}

#[tokio::test]
async fn test_product_skus_replace_and_list() {
    let _dir = setup_test_data_dir();
    // 先插入父商品行：product_skus 有 FK 约束（映射真实入库顺序——先父商品、后 SKU）。
    blocking::execute_vals_result(
        "INSERT INTO collected_products (id, task_id) VALUES (?,?)".to_string(),
        vec![json!(1), json!(0)],
    )
    .await
    .unwrap();
    let skus = vec![
        Sku {
            sku_id: "A".into(),
            sku_name: "红".into(),
            price: 10.0,
            stock: 5,
            ..Default::default()
        },
        Sku {
            sku_id: "B".into(),
            sku_name: "蓝".into(),
            price: 20.0,
            stock: 3,
            ..Default::default()
        },
    ];
    RusqliteProductSkuRepository::replace_for_product(1, &skus)
        .await
        .unwrap();
    let got = RusqliteProductSkuRepository::list_for_product(1)
        .await
        .unwrap();
    assert_eq!(got.len(), 2);
    assert_eq!(got[0].sku_id, "A");
    assert_eq!(got[0].stock, 5);

    // replace 语义：重新写入 1 条，旧记录应被清空，不留 2 条。
    RusqliteProductSkuRepository::replace_for_product(1, &skus[..1])
        .await
        .unwrap();
    let got2 = RusqliteProductSkuRepository::list_for_product(1)
        .await
        .unwrap();
    assert_eq!(got2.len(), 1);
    assert_eq!(got2[0].sku_id, "A");
}

#[tokio::test]
async fn test_listing_detail_upsert_and_get() {
    let _dir = setup_test_data_dir();
    let d = ListingDetail {
        product_id: 7,
        platform: "ozon".into(),
        data: serde_json::json!({"brand": "Acme", "breadcrumbs": ["A", "B"]}),
        raw: serde_json::json!({"extra": 1}),
    };
    RusqliteListingDetailRepository::upsert(&d).await.unwrap();
    let got = RusqliteListingDetailRepository::get(7, "ozon")
        .await
        .unwrap();
    assert!(got.is_some());
    let got = got.unwrap();
    assert_eq!(got.platform, "ozon");
    assert_eq!(got.data.get("brand").and_then(|x| x.as_str()), Some("Acme"));

    // 同 (product_id, platform) 再次 upsert 应覆盖而非新增。
    let d2 = ListingDetail {
        data: serde_json::json!({"brand": "New"}),
        ..d.clone()
    };
    RusqliteListingDetailRepository::upsert(&d2).await.unwrap();
    let all = RusqliteListingDetailRepository::list_for_product(7)
        .await
        .unwrap();
    assert_eq!(all.len(), 1);
    assert_eq!(
        all[0].data.get("brand").and_then(|x| x.as_str()),
        Some("New")
    );
}
