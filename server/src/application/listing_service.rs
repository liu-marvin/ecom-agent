//! 上架用例服务：将采集箱商品一键上架到 Ozon 店铺。
//! 原 `lib.rs` 的 `list_product`/`batch_list`。
use super::sourcing_service::unit_quote::check_listing;
use crate::adapter_port::factory;
use crate::application::pricing_service::PricingService;
use crate::persistence::repositories::{
    ProductRepository, RusqliteProductRepository, RusqliteShopRepository, ShopRepository,
};
use serde_json::{json, Value};

pub struct ListingService;

impl ListingService {
    /// 只读验收：复用正式跟卖检查，绝不读取店铺凭据或调用刊登接口。
    pub async fn preflight(ctx: &platform_spi::ExecutionContext, pid: i64) -> Value {
        if ctx.tenant_id != "local" || ctx.workspace_id != "default" || ctx.user_id != "owner" {
            return json!({"ok":false,"error":"仅允许本地工作区预检"});
        }
        let Some(p) = PricingService::get_one(pid).await else {
            return json!({"ok":false,"error":"商品不存在"});
        };
        if let Err(error) = check_listing(pid, &p).await {
            return json!({"ok":false,"error":error});
        }
        json!({"ok":true,"published":false,"product_id":pid,"sku":p["sku"],
            "scope":"本地跟卖报价与货源校验","audit":p["follow_audit"]})
    }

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
        if let Err(error) = check_listing(pid, &prod).await {
            return json!({"ok":false, "error":error});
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
        let mut rejected = Vec::new();
        for pid in ids {
            let product = match PricingService::get_one(pid).await {
                Some(p) => p,
                None => continue,
            };
            // 一键上架：通过 SKU 复制 Ozon 商品卡片（/v1/product/import-by-sku）
            if let Err(error) = check_listing(pid, &product).await {
                rejected.push(json!({"id":pid,"error":error}));
                continue;
            }
            let res = factory::build_ozon().quick_list(&product, &shop).await;
            if res["success"].as_bool() == Some(true) {
                let _ = RusqliteProductRepository::mark_listed(pid).await;
                done += 1;
            }
        }
        json!({ "ok": true, "listed": done, "rejected": rejected })
    }
}
