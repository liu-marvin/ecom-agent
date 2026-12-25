//! HTTP 入口：从请求 body 解析参数并装配服务后调用核心流程。
//!
//! 承载 `fill` / `fill_params_entry` 两个对外的 HTTP 入口方法。二者均为 `impl
//! AttributeFillService` 的关联函数，构造 AI 端口后委派给 `mod.rs` 的核心流程或
//! `params_gen.rs` 的参数推断。

use serde_json::{json, Value};

use crate::ai::AiModule;
use crate::application::app_config_service::AppConfigService;

use super::AttributeFillService;

impl AttributeFillService {
    /// 入口：从 HTTP body 解析参数，构造 AI 端口与店铺配置，调用 `fill_attributes`。
    ///
    /// body: `{ product_info: {...}, shop_id?: number }`
    pub async fn fill(body: &Value) -> Value {
        let product_info = body.get("product_info").cloned().unwrap_or(Value::Null);
        let shop_id = body.get("shop_id").and_then(|v| v.as_i64()).unwrap_or(0);

        if product_info.is_null() {
            return json!({ "ok": false, "error": "缺少 product_info" });
        }

        // 读取店铺凭证（client_id / api_key）用于调用 Ozon 属性 API。
        //
        // 注意：这里必须容错。前端「编辑模式」下 shopId 可能仍为 null（草稿未带 shop_id
        // 且用户没手动选店铺），序列化后 shop_id 为 JSON null → 解析成 0 →
        // 旧实现直接 `RusqliteShopRepository::get(0)` 拿到 None 并 return，
        // 导致整条链路在「读店铺」这一步就短路，连一次 LLM 都不会触发。
        // 现在改为：查不到就回退到首个凭证完整的店铺，并给出可操作的错误文案。
        let shop_config = match Self::resolve_shop_config(shop_id).await {
            Ok(cfg) => cfg,
            Err(e) => return json!({ "ok": false, "error": e }),
        };

        // 构建 AI 端口（与 lib.rs 既有 shim 一致：从 app_config 的 llm 段）
        let cfg = AppConfigService::get("llm").await;

        // 仅当「使用云端厂商默认地址且没填 api_key」时提前拦截并给出可操作提示。
        // 自建 / 本地推理服务（自定义 base_url）通常无需 api_key，这里不误伤。
        let api_key_missing = cfg
            .get("api_key")
            .and_then(|v| v.as_str())
            .map(|s| s.trim().is_empty())
            .unwrap_or(true);
        let base_url = cfg
            .get("base_url")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .to_string();
        let uses_cloud_default = base_url.is_empty()
            || base_url.contains("api.openai.com")
            || base_url.contains("api.deepseek.com");
        if api_key_missing && uses_cloud_default {
            return json!({
                "ok": false,
                "error": "尚未配置 LLM api_key，请先在「设置 → AI 模型」中填写密钥后再使用 AI 智能填充。"
            });
        }

        // P1：统一从 AiModule 取共享单例 client（原 `factory::build_ai` 每次新建连接池）。
        let ai = AiModule::port_from_legacy(&cfg);
        let svc = Self::new(ai);
        svc.fill_attributes(&product_info, &shop_config).await
    }

    /// HTTP 入口：从 body 解析 `product_info`，构造 AI 端口后调用 [`Self::fill_params`]。
    ///
    /// body: `{ product_info: {...}, product_id?: number, shop_id?: number }`
    ///
    /// 与 [`Self::fill`] 不同，本接口纯粹依赖 LLM 推断，不调用 Ozon API，
    /// 因此无需店铺凭证，`shop_id` 仅作透传/日志用途。
    pub async fn fill_params_entry(body: &Value) -> Value {
        let product_info = body.get("product_info").cloned().unwrap_or(Value::Null);
        if product_info.is_null() {
            return json!({ "ok": false, "error": "缺少 product_info" });
        }

        let cfg = AppConfigService::get("llm").await;
        let ai = AiModule::port_from_legacy(&cfg);
        let svc = Self::new(ai);

        match svc.fill_params(&product_info).await {
            Ok(params) => {
                let filled = params.as_object().map(|o| o.len()).unwrap_or(0);
                json!({ "ok": true, "params": params, "filled_count": filled })
            }
            Err(e) => json!({ "ok": false, "error": e.to_string() }),
        }
    }
}
