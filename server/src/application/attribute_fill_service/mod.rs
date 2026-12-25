//! AI 商品属性智能填充服务。
//!
//! 根据 Ozon 类目属性 schema + LLM 提取，生成符合 /v3/product/import 要求的
//! `attributes` 数组，并就地写入草稿。
//!
//! 流程：
//! 1. 识别/确认类目（`description_category_id` / `type_id`）
//! 2. 拉取类目属性 schema（必填 + 重要可选）
//! 3. 拉取字典值（`dictionary_id != 0` 的属性）
//! 4. LLM 从商品文本中提取各属性值，映射到 Ozon 属性 schema
//! 5. 校验输出（id 在 schema、dictionary_value_id 在字典值列表中）
//! 6. 返回结构化 `attributes` + `complex_attributes`
//!
//! 设计对齐 `category_mapping_service.rs`：复用 `AiPort::optimize_text` 作为 LLM 调用入口，
//! 通过 `field` + `context` 构造提取指令，让模型返回 JSON。
//!
//! 本文件仅承载服务入口、核心编排与类型定义；具体职责按「Ozon HTTP / 类目解析 /
//! schema 降级 / LLM 提取 / 内容生成 / 降级 prompt / 校验归一 / 纯工具」拆分为
//! 同级子模块（见各 `pub mod`）。所有拆分均为行为不变的搬移。

// ── 生产代码也复用的符号：`pub(crate) use` 一并重导出，供子模块测试经 `use super::*` 取用 ──
pub(crate) use crate::adapter_port::ai_port::AiPort;
pub(crate) use serde_json::{json, Value};
pub(crate) use std::sync::Arc;

pub mod api_client;
pub mod category_resolver;
pub mod content_gen;
pub mod entry;
pub mod extraction;
pub mod fallback;
pub mod helpers;
pub mod local_catalog;
pub mod normalization;
pub mod params_gen;
pub mod schema_fallback;

/// Clone：`ai` 为 Arc 共享（P3 编排需在 spawn 中 clone）。
#[derive(Clone)]
pub struct AttributeFillService {
    /// `pub(crate)`：跨文件 `impl AttributeFillService` 的方法需直接读取该字段。
    pub(crate) ai: Arc<dyn AiPort>,
}

impl AttributeFillService {
    pub fn new(ai: Arc<dyn AiPort>) -> Self {
        Self { ai }
    }

    /// 暴露内部 AI 端口（`pub(crate)`）：供 `ListingOptimizeService` ⑤ 补全段
    /// 装配 `MetaFillService` 复用同一连接池/日志通道，避免重复建连。
    pub(crate) fn ai_port(&self) -> Arc<dyn AiPort> {
        self.ai.clone()
    }

    /// 核心流程：根据商品信息与店铺配置，生成 attributes 数组。
    /// 判定是否为「Seller API 权限被关闭」：HTTP 403 + Ozon `code 7`。
    ///
    /// 必须与凭证错误区分开：
    /// - **401 + code 16** = Client-Id / Api-Key 填错或失效 → 改配置即可。
    /// - **403 + code 7** = 凭证有效，但 Ozon 关闭了该卖家账户的 Seller API 权限 →
    ///   **账户侧问题**。换类目、重试、改代码全都无效，只能去 seller.ozon.ru 开工单。
    ///
    /// 不区分的后果：把 403 当成「类目无效」处理 → 触发 AI 重推荐类目 → 白跑一次 AI
    /// 调用后仍然失败，且给用户一条误导性的「请手动选择正确类目」提示。
    pub async fn fill_attributes(&self, product_info: &Value, shop_config: &Value) -> Value {
        // 第一步：确认类目
        let (cat_id, type_id) = self.resolve_category(product_info).await;
        if cat_id <= 0 {
            return json!({
                "ok": false,
                "error": "无法识别 Ozon 类目（description_category_id 缺失且 AI 推荐失败），请先在草稿中指定类目或补充类目名。"
            });
        }

        // 第二步：拉取属性 schema（含 AI 重推荐类目 + 无 schema 降级）
        let (cat_id, type_id, schema) = match self
            .resolve_schema_with_fallback(product_info, shop_config, cat_id, type_id)
            .await
        {
            Ok(v) => v,
            // 降级路径已构造好可直接回给前端的响应
            Err(resp) => return resp,
        };

        let attributes_schema: Vec<Value> = schema
            .get("attributes")
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default();

        if attributes_schema.is_empty() {
            return json!({
                "ok": true,
                "description_category_id": cat_id,
                "type_id": type_id,
                "attributes": [],
                "complex_attributes": [],
                "rich_content": [],
                "keywords": [],
                "confidence": 0.0,
                "warning": "该类目无可用属性 schema"
            });
        }

        // 第三～五步：拉字典 → LLM 提取 → 校验 → 必填默认值 → 复合属性分组
        let (validated, complex_attributes) = match self
            .extract_and_validate(
                product_info,
                shop_config,
                cat_id,
                type_id,
                &attributes_schema,
            )
            .await
        {
            Ok(v) => v,
            Err(resp) => return resp,
        };

        // 第六步：best-effort 生成富媒体详情与搜索词（失败不影响主链路，属性已就绪）
        let rich_content = self
            .fill_rich_content(product_info, &validated, &complex_attributes)
            .await
            .unwrap_or_default();
        let keywords = self
            .generate_keywords(product_info)
            .await
            .unwrap_or_default();

        json!({
            "ok": true,
            "description_category_id": cat_id,
            "type_id": type_id,
            "attributes": validated,
            "complex_attributes": complex_attributes,
            "rich_content": rich_content,
            "keywords": keywords,
            "confidence": 0.85
        })
    }

    /// 第三～五步：拉字典 → LLM 提取 → 校验 → 注入必填默认值 → 复合属性分组。
    ///
    /// `Ok((validated, complex_attributes))` 表示可继续；`Err(resp)` 可直接回给前端。
    async fn extract_and_validate(
        &self,
        product_info: &Value,
        shop_config: &Value,
        cat_id: i64,
        type_id: i64,
        attributes_schema: &[Value],
    ) -> Result<(Vec<Value>, Vec<Value>), Value> {
        let dictionaries = self
            .fetch_dictionaries(cat_id, type_id, attributes_schema, shop_config)
            .await;

        let extracted = match self
            .extract_via_llm(
                product_info,
                cat_id,
                type_id,
                attributes_schema,
                &dictionaries,
            )
            .await
        {
            Ok(v) => v,
            Err(e) => {
                return Err(json!({
                    "ok": false,
                    "error": format!("LLM 提取失败：{}", e),
                    "description_category_id": cat_id,
                    "type_id": type_id,
                }))
            }
        };

        let extracted_array = helpers::normalize_extracted(&extracted);
        let mut validated =
            self.validate_output(&extracted_array, attributes_schema, &dictionaries);

        // ★ 根因#3 修复：注入 brand / country_of_origin 必填默认值（若 LLM 未产出）。
        //   Ozon 常把 brand(85/31)、country_of_origin(23487/4389) 列为必填，而 LLM 推断
        //   不稳定，且草稿顶层 brand/country 文本不会自动映射进 attributes[]。注入确定
        //   性默认值，保证提交至少有这两个必填字段，避免被 Ozon 以「必填缺失」拒绝。
        Self::inject_mandatory_defaults(&Value::Array(attributes_schema.to_vec()), &mut validated);

        // ★ 全字段补全：把复杂 id（complex_id>0）的属性按父 complex_id 分组为
        //   complex_attributes（Ozon 要求复合属性走独立数组，禁止硬编码 complex_id）。
        let complex_attributes = Self::group_complex_attributes(&validated);
        Ok((validated, complex_attributes))
    }

    /// 拉取并返回类目属性 schema 的 `attributes` 数组（供 `publish_validator` 比对必填/重要）。
    ///
    /// 包装 [`Self::fetch_attribute_schema`]，失败（无凭证 / 404 / 超时）时返回空数组，
    /// 调用方据此退化为仅做 item 级校验。
    pub async fn attribute_schema(&self, cat_id: i64, type_id: i64, shop: &Value) -> Vec<Value> {
        let schema = self.fetch_attribute_schema(cat_id, type_id, shop).await;
        schema
            .get("attributes")
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default()
    }
}

// ── 测试通道：子模块测试经 `use super::*` 取用的符号 ──
#[cfg(test)]
#[allow(unused_imports)]
pub(crate) use crate::adapter_port::ai_port::{AiError, TextOptimizeRequest};
#[cfg(test)]
#[allow(unused_imports)]
pub(crate) use std::collections::{HashMap, HashSet};

#[cfg(test)]
#[allow(unused_imports)]
pub(crate) use fallback::build_fallback_prompt;
#[cfg(test)]
#[allow(unused_imports)]
pub(crate) use fallback::parse_fallback_attributes;
#[cfg(test)]
#[allow(unused_imports)]
pub(crate) use helpers::coerce_number;
#[cfg(test)]
#[allow(unused_imports)]
pub(crate) use helpers::normalize_extracted;
#[cfg(test)]
#[allow(unused_imports)]
pub(crate) use helpers::normalize_target_audience;
#[cfg(test)]
#[allow(unused_imports)]
pub(crate) use helpers::parse_json_robust;
#[cfg(test)]
#[allow(unused_imports)]
pub(crate) use helpers::truncate_chars;
#[cfg(test)]
#[allow(unused_imports)]
pub(crate) use helpers::FALLBACK_MAX_ATTRIBUTES;

#[cfg(test)]
#[path = "tests_attribute_fill_service.rs"]
mod tests_attribute_fill_service;

#[cfg(test)]
#[path = "tests_attribute_fill_service_seller_api_disabled.rs"]
mod tests_attribute_fill_service_seller_api_disabled;
