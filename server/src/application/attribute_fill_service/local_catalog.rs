//! 本地类目属性库回退：当 Ozon Seller API 拉不到 schema 时，
//! 优先尝试读取已同步的 `ozon_category_catalog` 表，避免直接降级成 AI 臆测属性（-1 ~ -6 占位）。
//!
//! 这能让用户在 API 权限被关、类目 404、网络抖动等场景下，
//! 仍能拿到带真实 Ozon 属性 ID / dictionary_id / 字典值的属性 schema，
//! 后续 LLM 提取能直接映射 ID，前端无需人工「采用/映射」即可提交。

use serde_json::{json, Value};

use crate::persistence::repositories::ozon_category_catalog_repository::OzonCategoryCatalogRepository;

use super::AttributeFillService;

impl AttributeFillService {
    /// 尝试从本地 `ozon_category_catalog` 读取该 (cid, type_id) 的属性 schema。
    ///
    /// 返回：
    /// - `Some(Vec<Value>)` = 找到且 attributes_json 非空，已解析为数组
    /// - `None` = 本地无该行、或 attributes_json 为空、或解析失败
    ///
    /// 注：不做任何网络调用，纯本地 SQLite 读取，极快。
    pub(crate) async fn fetch_local_catalog_schema(
        &self,
        cat_id: i64,
        type_id: i64,
    ) -> Option<Vec<Value>> {
        let repo = OzonCategoryCatalogRepository::from_global();
        // 在阻塞线程池中执行 SQLite 查询，避免阻塞 async 运行时
        let attrs_json = tokio::task::spawn_blocking(move || {
            repo.find(cat_id, type_id).ok().flatten().and_then(|row| {
                if row.attributes_json.trim().is_empty() || row.attributes_json == "[]" {
                    return None;
                }
                serde_json::from_str::<Vec<Value>>(&row.attributes_json).ok()
            })
        })
        .await
        .ok()
        .flatten();

        attrs_json
    }

    /// 将本地 catalog 的属性数组转换为 `fetch_attribute_schema` 兼容的返回格式。
    ///
    /// 只保留 `is_required` 或 `is_important` 为 true 的属性（与 Seller API 路径一致），
    /// 并包裹成 `{ "ok": true, "attributes": [...] }` 供上层统一处理。
    pub(crate) fn local_schema_to_response(local_attrs: Vec<Value>) -> Value {
        let mut selected = Vec::new();
        for a in local_attrs {
            let is_required = a
                .get("is_required")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let is_important = a
                .get("is_important")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            if is_required || is_important {
                selected.push(a);
            }
        }
        json!({ "ok": true, "attributes": selected })
    }
}
