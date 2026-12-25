//! 佣金用例服务：Ozon 类目佣金率查询与类目 ID 提取。
//! 原 `lib.rs` 的 `ozon_commission_rate`/`extract_category_id_from_url`。
use crate::adapter_port::factory;
use crate::tariff;
use serde_json::{json, Value};

pub struct CommissionService;

impl CommissionService {
    pub async fn ozon_commission_rate(category_id: i64) -> Value {
        // Ozon 无公开佣金率接口，这里改用用户提供的 Excel 费率表（默认 rFBS）。
        if category_id <= 0 {
            return json!({ "ok": false, "error": "类目 ID 无效。" });
        }
        let name = tariff::category_name_from_id(category_id).await;
        match name {
            Some(n) => match tariff::rate_for_category(&n, "rfbs", 0.0) {
                Some(r) => {
                    json!({ "ok": true, "category_name": n, "rate": r, "rate_percent": r * 100.0 })
                }
                None => {
                    json!({ "ok": false, "category_name": n, "error": "该类目未在费率表中匹配" })
                }
            },
            None => {
                json!({ "ok": false, "error": "未能解析该类目 ID 对应的类目名称（需配置 Ozon 密钥以拉取描述类目树）。" })
            }
        }
    }

    pub fn extract_category_id_from_url(url: &str) -> Option<i64> {
        factory::build_ozon().extract_category_id_from_url(url)
    }
}
