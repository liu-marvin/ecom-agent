//! 内容生成：富媒体详情、搜索词。
//!
//! 承载 `fill_rich_content` / `generate_keywords` 两个 best-effort 生成入口。
//! 方法均为 `impl AttributeFillService`，复用 `super::helpers` 的纯函数做字符截断与
//! JSON 稳健解析。属性参数推断见同级 `params_gen.rs`。

use std::collections::HashMap;

use serde_json::{json, Value};

use crate::adapter_port::ai_port::TextOptimizeRequest;
use crate::ai::prompt::{registry, ID_ATTRIBUTE_RICH_CONTENT, ID_KEYWORDS_GEN};

use super::AttributeFillService;
use super::helpers::{parse_json_robust, truncate_chars};

impl AttributeFillService {
    /// best-effort 生成 `rich_content`（俄文富媒体详情）。失败返回 None（不阻断主链路）。
    ///
    /// `pub(crate)`：除 ③ 属性段内部调用外，`ListingOptimizeService` ⑤ 补全段在草稿
    /// rich_content 为空时也会调用（用图片 + 描述 + 已生成属性生成结构化详情）。
    pub(crate) async fn fill_rich_content(
        &self,
        product_info: &Value,
        attributes: &[Value],
        _complex_attributes: &[Value],
    ) -> Option<Value> {
        let name = product_info
            .get("name")
            .or_else(|| product_info.get("title"))
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim();
        let description = truncate_chars(
            &product_info
                .get("description")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string(),
            500,
        );
        let category_name = product_info
            .get("category_name")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        let bullets = product_info
            .get("bullets")
            .and_then(|v| v.as_array())
            .map(|a| {
                a.iter()
                    .filter_map(|x| x.as_str())
                    .collect::<Vec<_>>()
                    .join("; ")
            })
            .unwrap_or_default();
        let images = product_info
            .get("images")
            .and_then(|v| v.as_array())
            .map(|a| {
                a.iter()
                    .filter_map(|x| x.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            })
            .unwrap_or_default();
        // 已生成属性可读摘要：id=value
        let attribute_blocks: String = attributes
            .iter()
            .filter_map(|a| {
                let id = a.get("id").and_then(|v| v.as_i64())?;
                let val = a
                    .get("values")
                    .and_then(|v| v.as_array())
                    .and_then(|arr| arr.first())
                    .and_then(|x| x.get("value"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                if val.is_empty() {
                    return None;
                }
                Some(format!("{}: {}", id, val))
            })
            .collect::<Vec<_>>()
            .join("\n");

        if name.is_empty() {
            return None;
        }
        let mut user_vars: HashMap<&str, &str> = HashMap::new();
        user_vars.insert("name", name);
        user_vars.insert("description", &description);
        user_vars.insert("category_name", category_name);
        user_vars.insert("bullets", &bullets);
        user_vars.insert("images", &images);
        user_vars.insert("attribute_blocks", &attribute_blocks);
        let user_content = registry()
            .render(ID_ATTRIBUTE_RICH_CONTENT, &user_vars)
            .ok()?;
        let system = registry()
            .get(ID_ATTRIBUTE_RICH_CONTENT)
            .map(|p| p.system.clone())?;
        let req = TextOptimizeRequest {
            original: user_content,
            field: "attribute_rich_content".to_string(),
            context: json!({}),
            system: Some(system),
        };
        match self.ai.optimize_text(req).await {
            Ok(text) => {
                let mut parsed = parse_json_robust(&text).ok()?;
                if !parsed.is_array() {
                    return None;
                }
                // ★ 2026-11-08 生成侧净化：LLM 常「幻觉」出不存在的说明书/文档链接与
                //   站外图片 URL，写进富内容后会被 Ozon 判「文件可能含病毒」而封锁。
                //   生成即净化，避免脏数据先落库再靠发布层兜底。
                let report = crate::application::pre_publish_guard::scrub(&mut parsed);
                if report.changed() {
                    log::warn!(
                        "[发布护栏] AI 富内容已净化：{:?}",
                        report.to_value()
                    );
                }
                // 图片字段被清空后留下的空 image 块一并丢弃。
                if let Some(arr) = parsed.as_array_mut() {
                    arr.retain(|block| {
                        let is_image = block.get("type").and_then(|v| v.as_str()) == Some("image");
                        let empty = block
                            .get("image")
                            .and_then(|v| v.as_str())
                            .map(|s| s.trim().is_empty())
                            .unwrap_or(false);
                        !(is_image && empty)
                    });
                }
                let non_empty = parsed
                    .as_array()
                    .map(|a| !a.is_empty())
                    .unwrap_or(false);
                non_empty.then_some(parsed)
            }
            Err(_) => None,
        }
    }

    /// best-effort 生成俄文搜索词 `keywords`。失败返回 None（不阻断主链路）。
    ///
    /// 标记为 `pub(crate)` 以便 `listing_optimize_service` 的 ⑤ 补全段复用（优先复用
    /// ③ 段已产出的 keywords，缺失时再发起一次 LLM 调用）。
    pub(crate) async fn generate_keywords(&self, product_info: &Value) -> Option<Value> {
        let name = product_info
            .get("name")
            .or_else(|| product_info.get("title"))
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim();
        let description = truncate_chars(
            &product_info
                .get("description")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string(),
            500,
        );
        let category_name = product_info
            .get("category_name")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        let bullets = product_info
            .get("bullets")
            .and_then(|v| v.as_array())
            .map(|a| {
                a.iter()
                    .filter_map(|x| x.as_str())
                    .collect::<Vec<_>>()
                    .join("; ")
            })
            .unwrap_or_default();
        let images = product_info
            .get("images")
            .and_then(|v| v.as_array())
            .map(|a| {
                a.iter()
                    .filter_map(|x| x.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            })
            .unwrap_or_default();
        if name.is_empty() {
            return None;
        }
        let mut user_vars: HashMap<&str, &str> = HashMap::new();
        user_vars.insert("name", name);
        user_vars.insert("description", &description);
        user_vars.insert("category_name", category_name);
        user_vars.insert("bullets", &bullets);
        user_vars.insert("images", &images);
        let user_content = registry().render(ID_KEYWORDS_GEN, &user_vars).ok()?;
        let system = registry().get(ID_KEYWORDS_GEN).map(|p| p.system.clone())?;
        let req = TextOptimizeRequest {
            original: user_content,
            field: "keywords_gen".to_string(),
            context: json!({}),
            system: Some(system),
        };
        match self.ai.optimize_text(req).await {
            Ok(text) => {
                let parsed = parse_json_robust(&text).ok()?;
                if parsed.is_array() {
                    Some(parsed)
                } else {
                    None
                }
            }
            Err(_) => None,
        }
    }
}
