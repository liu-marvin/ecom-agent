//! 属性 schema 拉取失败后的处置：Seller API 关闭判定、AI 重推荐类目、本地属性库回退、无 schema 降级入口。
//!
//! 承载第二步及 Plan B 的编排分支。方法均为 `impl AttributeFillService`，通过 `self.` /
//! `Self::` 调用落在其它子模块的同类型方法（HTTP 调用、类目重推荐、本地库回退、降级生成）。
//!
//! 回退优先级：
//! 1. Seller API（正常路径）
//! 2. AI 重推荐类目后重试 Seller API（仅 4xx 且非 API 被关）
//! 3. **本地 `ozon_category_catalog` 属性库**（核心新增：API 权限被关、网络抖动、类目 404 时均可兜底）
//! 4. AI 无 schema 降级（纯文本臆测，生成 -1 ~ -6 占位属性，需人工映射）

use serde_json::{json, Value};

use super::AttributeFillService;

impl AttributeFillService {
    /// 判定是否为「Seller API 权限被关闭」：HTTP 403 + Ozon `code 7`。
    ///
    /// 必须与凭证错误区分开：
    /// - **401 + code 16** = Client-Id / Api-Key 填错或失效 → 改配置即可。
    /// - **403 + code 7** = 凭证有效，但 Ozon 关闭了该卖家账户的 Seller API 权限 →
    ///   **账户侧问题**。换类目、重试、改代码全都无效，只能去 seller.ozon.ru 开工单。
    ///
    /// 不区分的后果：把 403 当成「类目无效」处理 → 触发 AI 重推荐类目 → 白跑一次 AI
    /// 调用后仍然失败，且给用户一条误导性的「请手动选择正确类目」提示。
    pub(crate) fn is_seller_api_disabled(schema: &Value) -> bool {
        let forbidden = schema
            .get("error")
            .and_then(|v| v.as_str())
            .map(|s| s.contains("403"))
            .unwrap_or(false);
        let code7 = schema
            .get("ozon_response")
            .and_then(|r| r.get("code"))
            .and_then(|v| v.as_i64())
            == Some(7);
        forbidden && code7
    }

    /// 响应是否标记成功（Ozon 无属性时也返回 ok=true + 空 attributes）。
    pub(crate) fn schema_ok(resp: &Value) -> bool {
        resp.get("ok").and_then(|v| v.as_bool()).unwrap_or(false)
    }

    /// 第二步：拉属性 schema；4xx 时 AI 重推荐类目后重试；再失败则回退本地属性库；彻底失败时进入无 schema 降级。
    ///
    /// `Ok((cat_id, type_id, schema))` 表示可继续；`Err(resp)` 是可直接回给前端的响应。
    pub(crate) async fn resolve_schema_with_fallback(
        &self,
        product_info: &Value,
        shop_config: &Value,
        cat_id: i64,
        type_id: i64,
    ) -> Result<(i64, i64, Value), Value> {
        let mut cat_id = cat_id;
        let mut type_id = type_id;
        let mut schema = self
            .fetch_attribute_schema(cat_id, type_id, shop_config)
            .await;
        if Self::schema_ok(&schema) {
            return Ok((cat_id, type_id, schema));
        }

        let err_msg = schema
            .get("error")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();

        // 草稿里可能存了无效 cat_id，或该类目已被 Ozon 删除/下架/禁用导致 404。
        // 只要是 4xx（Ozon 已明确告知当前 cat_id 无效），无论 ID 大小都尝试 AI 重推荐。
        // 不能再用 `cat_id < 100000` 作守卫——Ozon 真实类目 ID 通常 >= 100000，
        // 一个已下架的大 ID 类目同样会返回 404，此前会被误判为「无需重试」而直接失败。
        // ★ API 权限被关闭时**不要**走 AI 重推荐：换类目也必然 403，
        //   只会白跑一次 AI 调用并给用户一条误导性的「请选正确类目」提示。
        if err_msg.contains("HTTP 4") && cat_id > 0 && !Self::is_seller_api_disabled(&schema) {
            log::warn!(
                "[AI属性填充] schema 获取失败 (cat_id={}, err={})，尝试 AI 重推荐类目...",
                cat_id,
                err_msg
            );
            if let Some((nc, nt, ns)) = self
                .retry_schema_via_ai_reresolve(product_info, shop_config, cat_id)
                .await
            {
                cat_id = nc;
                type_id = nt;
                schema = ns;
            }
        }

        // 重试后仍失败（或未触发重试）→ 尝试本地属性库回退（核心新增步骤）
        if !Self::schema_ok(&schema) {
            log::warn!(
                "[AI属性填充] Seller API 仍不可用 (cat_id={}, err={})，尝试读取本地属性库...",
                cat_id,
                err_msg
            );
            if let Some(local_attrs) = self.fetch_local_catalog_schema(cat_id, type_id).await {
                if !local_attrs.is_empty() {
                    log::info!(
                        "[AI属性填充] 本地属性库命中：cid={}, tid={}, 找到 {} 条属性",
                        cat_id,
                        type_id,
                        local_attrs.len()
                    );
                    schema = Self::local_schema_to_response(local_attrs);
                }
            }
        }

        // 本地库也无数据 → 无 schema 降级
        if Self::schema_ok(&schema) {
            return Ok((cat_id, type_id, schema));
        }
        Err(self
            .build_no_schema_fallback(product_info, cat_id, type_id, &schema)
            .await)
    }

    /// AI 重推荐类目后重试 schema。新类目与旧类目相同视为无进展，返回 `None`。
    async fn retry_schema_via_ai_reresolve(
        &self,
        product_info: &Value,
        shop_config: &Value,
        cat_id: i64,
    ) -> Option<(i64, i64, Value)> {
        let (new_cat_id, new_type_id) = self.resolve_category_force_ai(product_info).await;
        if new_cat_id <= 0 || new_cat_id == cat_id {
            return None;
        }
        log::info!(
            "[AI属性填充] AI 重推荐得到新 cat_id={} (原={})，重试 schema...",
            new_cat_id,
            cat_id
        );
        let schema = self
            .fetch_attribute_schema(new_cat_id, new_type_id, shop_config)
            .await;
        Some((new_cat_id, new_type_id, schema))
    }

    /// schema 彻底取不到时的最后一道兜底：让 LLM 直接归纳属性，至少给一份可编辑初稿。
    ///
    /// 返回值**总是**可直接回给前端：成功时带 `fallback_warning`，失败时带可操作错误。
    async fn build_no_schema_fallback(
        &self,
        product_info: &Value,
        cat_id: i64,
        type_id: i64,
        schema: &Value,
    ) -> Value {
        let final_err = schema
            .get("error")
            .and_then(|v| v.as_str())
            .unwrap_or("未知错误")
            .to_string();

        log::warn!(
            "[AI属性填充] schema 重试后仍失败 (cat_id={}, err={})，进入无 schema 降级模式",
            cat_id,
            final_err
        );
        let fallback_result = self.fill_attributes_fallback(product_info).await;
        if Self::schema_ok(&fallback_result) {
            let mut result = fallback_result;
            // ★ 根因区分：API 被关 ≠ 类目无效。两者处置方式完全不同，
            //   给错提示会让用户反复换类目却永远解决不了。
            result["fallback_warning"] = Value::String(if Self::is_seller_api_disabled(schema) {
                "⚠️ Ozon 卖家 API 权限已被关闭（403 / code 7：Api access disabled）。\
                 这是**账户侧**问题：凭证有效，但 Ozon 停用了该卖家账户的 Seller API。\
                 换类目、重试、改配置均无效，需到 seller.ozon.ru 联系客服开通权限。\
                 权限恢复前，属性只能由 AI 降级生成（未绑定 Ozon 属性 ID），提交会被 Ozon 拒绝。"
                    .to_string()
            } else {
                format!(
                    "⚠️ Ozon 属性 schema 获取失败（cat_id={}，{}），\
                     以下为 AI 降级生成的属性（未绑定 Ozon 属性 ID），请确认并手动校正后再提交。",
                    cat_id, final_err
                )
            });
            result["description_category_id"] = json!(cat_id);
            result["type_id"] = json!(type_id);
            return result;
        }
        log::warn!(
            "[AI属性填充] 降级模式同样失败：{}",
            fallback_result
                .get("error")
                .and_then(|v| v.as_str())
                .unwrap_or("未知错误")
        );

        // 降级也失败：返回原有的详细可操作错误
        let hint = if final_err.contains("HTTP 4") {
            format!(
                "获取 Ozon 属性 schema 失败：{}。\
                 当前使用的类目 description_category_id={}、type_id={} 已被 Ozon 拒绝（可能不存在、已下架或不允许该店铺使用），\
                 AI 自动重推荐类目后仍未成功。请在草稿中手动选择一个正确的类目，\
                 或到 Ozon Seller 后台「商品类目」中确认该类目是否仍然有效。",
                final_err, cat_id, type_id
            )
        } else {
            format!("获取 Ozon 属性 schema 失败：{}", final_err)
        };
        json!({
            "ok": false,
            "error": hint,
            "description_category_id": cat_id,
            "type_id": type_id,
        })
    }
}
