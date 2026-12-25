//! 上架用例服务：将采集箱商品一键上架到 Ozon 店铺。
//! 原 `lib.rs` 的 `list_product`/`batch_list`。
use crate::adapter_port::factory;
use crate::application::pricing_service::PricingService;
use crate::persistence::repositories::{
    ProductRepository, RusqliteProductRepository, RusqliteShopRepository, ShopRepository,
};
use serde_json::{json, Value};

pub struct ListingService;

impl ListingService {
    pub async fn list_product(pid: i64, shop_id: i64, overrides: &Value) -> Value {
        let product = match PricingService::get_one(pid).await {
            Some(p) => p,
            None => return json!({ "ok": false, "error": "product not found" }),
        };
        let shop = match RusqliteShopRepository::get(shop_id).await {
            Ok(Some(s)) => s.to_value(),
            _ => return json!({ "ok": false, "error": "shop not found" }),
        };
        let mut prod = product.clone();
        if let Some(v) = overrides.get("my_price").and_then(|v| v.as_f64()) {
            prod["my_price"] = json!(v);
        }
        if let Some(v) = overrides.get("override_title").and_then(|v| v.as_str()) {
            prod["title"] = json!(v);
        }
        // 一键上架：通过 SKU 复制 Ozon 商品卡片（/v1/product/import-by-sku）
        let res = factory::build_ozon().quick_list(&prod, &shop).await;
        if res["success"].as_bool() == Some(true) {
            let _ = RusqliteProductRepository::mark_listed(pid).await;
        }
        res
    }

    pub async fn batch_list(ids: Vec<i64>, shop_id: i64) -> Value {
        let shop = match RusqliteShopRepository::get(shop_id).await {
            Ok(Some(s)) => s.to_value(),
            _ => return json!({ "ok": false, "error": "shop not found" }),
        };
        let mut done = 0;
        for pid in ids {
            let product = match PricingService::get_one(pid).await {
                Some(p) => p,
                None => continue,
            };
            // 一键上架：通过 SKU 复制 Ozon 商品卡片（/v1/product/import-by-sku）
            let res = factory::build_ozon().quick_list(&product, &shop).await;
            if res["success"].as_bool() == Some(true) {
                let _ = RusqliteProductRepository::mark_listed(pid).await;
                done += 1;
            }
        }
        json!({ "ok": true, "listed": done })
    }
}
