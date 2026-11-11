//! 类目识别与店铺凭证解析。
//!
//! 承载「第一步：识别/确认类目」与店铺凭证容错逻辑。所有方法均为
//! `impl AttributeFillService` 的同步/异步方法，跨文件实现依赖 `pub(crate) ai` 字段
//! 与 `super::helpers` 的纯函数。

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use rusqlite::Connection;
use serde_json::{json, Value};

use crate::ai::prompt::{registry, ID_CATEGORY_RECOMMEND};
use crate::db;
use crate::persistence::repositories::ozon_description_category_repository::{
    OzonDescriptionCategoryRepository, CREATE_TABLE_SQL,
};
use crate::persistence::repositories::{RusqliteShopRepository, ShopRepository};

use super::AttributeFillService;
use super::helpers::parse_json_robust;

impl AttributeFillService {
    /// 判断店铺是否已配置调用 Ozon API 所需的 `Client-Id` / `Api-Key`。
    pub(crate) fn shop_has_credentials(shop: &Value) -> bool {
        let non_empty = |key: &str| -> bool {
            shop.get(key)
                .and_then(|v| v.as_str())
                .map(|s| !s.trim().is_empty())
                .unwrap_or(false)
        };
        non_empty("client_id") && non_empty("api_key")
    }

    /// 解析可用的店铺配置。
    ///
    /// 策略：
    /// 1. `shop_id > 0` 时精确查找；命中且凭证完整则直接返回；
    /// 2. `shop_id` 非法（<=0）或记录不存在时，回退到第一个凭证完整的店铺；
    /// 3. 完全没有可用店铺时返回**可操作**的错误文案（而非笼统的「店铺不存在」）。
    ///
    /// 该容错是本次 Bug 修复的核心：避免 `shop_id` 缺失把整条 AI 填充链路掐死在第一步。
    pub(crate) async fn resolve_shop_config(shop_id: i64) -> Result<Value, String> {
        if shop_id > 0 {
            match RusqliteShopRepository::get(shop_id).await {
                Ok(Some(shop)) => {
                    let cfg = shop.to_value();
                    if Self::shop_has_credentials(&cfg) {
                        return Ok(cfg);
                    }
                    return Err(format!(
                        "店铺「{}」(id={}) 未配置 Client-Id / Api-Key，请先在「店铺管理」中补全密钥。",
                        shop.name, shop_id
                    ));
                }
                Ok(None) => {
                    log::warn!(
                        "[AI属性填充] shop_id={} 未找到对应店铺，尝试回退到默认店铺",
                        shop_id
                    );
                }
                Err(e) => return Err(format!("读取店铺失败：{}", e)),
            }
        } else {
            log::warn!(
                "[AI属性填充] 请求未携带有效 shop_id（解析值={}），尝试回退到默认店铺",
                shop_id
            );
        }

        let shops = RusqliteShopRepository::list()
            .await
            .map_err(|e| format!("读取店铺列表失败：{}", e))?;

        if shops.is_empty() {
            return Err(
                "尚未配置任何 Ozon 店铺，请先在「店铺管理」中新建店铺并填写 Client-Id / Api-Key。"
                    .to_string(),
            );
        }

        for shop in &shops {
            let cfg = shop.to_value();
            if Self::shop_has_credentials(&cfg) {
                log::info!("[AI属性填充] 回退使用店铺「{}」(id={})", shop.name, shop.id);
                return Ok(cfg);
            }
        }

        Err("已有店铺均未配置 Client-Id / Api-Key，请先在「店铺管理」中补全密钥。".to_string())
    }

    /// 第一步：识别/确认类目。
    pub(crate) async fn resolve_category(&self, product_info: &Value) -> (i64, i64) {
        let cat_id = product_info
            .get("description_category_id")
            .and_then(|v| v.as_i64())
            .unwrap_or(0);
        let type_id = product_info
            .get("type_id")
            .and_then(|v| v.as_i64())
            .unwrap_or(0);

        if cat_id > 0 {
            // ★ 根因#1 修复：type_id == 0 时禁止兜底成 cat_id（旧实现会把类目 ID 当作
            //   类型 ID 传给 Ozon，导致 schema 返回 404 / 空、最终 attributes 全空）。
            //   改为在本地类目树中解析真实的叶子 type_id；解析不到则保持 0，
            //   交由上游进入 AI 重推荐 / 降级流程（不再错误地用 cat_id 充当 type_id）。
            let resolved_type_id = if type_id > 0 {
                type_id
            } else {
                self.resolve_leaf_type_id(cat_id)
            };
            return (cat_id, resolved_type_id);
        }

        // AI 推荐类目
        let category_name = product_info
            .get("category_name")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        let name = product_info
            .get("name")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        if category_name.is_empty() && name.is_empty() {
            return (0, 0);
        }

        // P2：类目推荐 prompt 统一收敛到内置 prompt（删除了此前 886/927 复制粘贴的重复字面量）。
        let mut vars: HashMap<&str, &str> = HashMap::new();
        vars.insert("category_name", category_name);
        vars.insert("name", name);
        let user_content = registry()
            .render(ID_CATEGORY_RECOMMEND, &vars)
            .expect("内置 prompt ozon.category.recommend.v1 模板变量缺失");
        let system_prompt = registry()
            .get(ID_CATEGORY_RECOMMEND)
            .map(|p| p.system.clone())
            .expect("内置 prompt ozon.category.recommend.v1 缺失（启动自检应已拦截）");

        let req = crate::adapter_port::ai_port::TextOptimizeRequest {
            original: user_content,
            field: "category_mapping".to_string(),
            context: json!({}),
            system: Some(system_prompt),
        };

        match self.ai.optimize_text(req).await {
            Ok(text) => {
                let parsed: Value = parse_json_robust(&text).unwrap_or(Value::Null);
                let cid = parsed
                    .get("description_category_id")
                    .and_then(|v| v.as_i64())
                    .unwrap_or(0);
                let tid = parsed.get("type_id").and_then(|v| v.as_i64()).unwrap_or(0);
                // ★ 根因#1 修复：type_id == 0 时用本地类目树解析真实叶子 type_id，
                //   而非兜底成 cid（cid == 0 时 resolve_leaf_type_id 安全返回 0）。
                (
                    cid,
                    if tid > 0 {
                        tid
                    } else {
                        self.resolve_leaf_type_id(cid)
                    },
                )
            }
            Err(e) => {
                log::warn!("[AI属性填充] 类目推荐失败: {}", e);
                (0, 0)
            }
        }
    }

    /// 强制走 AI 推荐获取类目（忽略草稿已有的 `description_category_id`）。
    ///
    /// 用于草稿存了无效旧值（例如 `3`）导致 Ozon API 返回 404 时的降级重试。
    /// 逻辑与 [`Self::resolve_category`] 的 AI 分支一致，只是去掉了草稿值短路。
    pub(crate) async fn resolve_category_force_ai(&self, product_info: &Value) -> (i64, i64) {
        let category_name = product_info
            .get("category_name")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        let name = product_info
            .get("name")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        if category_name.is_empty() && name.is_empty() {
            return (0, 0);
        }

        // P2：类目推荐 prompt 统一收敛到内置 prompt（删除了此前 886/927 复制粘贴的重复字面量）。
        let mut vars: HashMap<&str, &str> = HashMap::new();
        vars.insert("category_name", category_name);
        vars.insert("name", name);
        let user_content = registry()
            .render(ID_CATEGORY_RECOMMEND, &vars)
            .expect("内置 prompt ozon.category.recommend.v1 模板变量缺失");
        let system_prompt = registry()
            .get(ID_CATEGORY_RECOMMEND)
            .map(|p| p.system.clone())
            .expect("内置 prompt ozon.category.recommend.v1 缺失（启动自检应已拦截）");

        let req = crate::adapter_port::ai_port::TextOptimizeRequest {
            original: user_content,
            field: "category_mapping".to_string(),
            context: json!({}),
            system: Some(system_prompt),
        };

        match self.ai.optimize_text(req).await {
            Ok(text) => {
                let parsed: Value = parse_json_robust(&text).unwrap_or(Value::Null);
                let cid = parsed
                    .get("description_category_id")
                    .and_then(|v| v.as_i64())
                    .unwrap_or(0);
                let tid = parsed.get("type_id").and_then(|v| v.as_i64()).unwrap_or(0);
                // ★ 根因#1 修复：type_id == 0 时用本地类目树解析真实叶子 type_id，
                //   而非兜底成 cid（cid == 0 时 resolve_leaf_type_id 安全返回 0）。
                (
                    cid,
                    if tid > 0 {
                        tid
                    } else {
                        self.resolve_leaf_type_id(cid)
                    },
                )
            }
            Err(e) => {
                log::warn!("[AI属性填充] 强制 AI 类目推荐失败: {}", e);
                (0, 0)
            }
        }
    }

    /// 在本地 Ozon 类目树（sqlite）中解析某 `description_category_id` 下的真实叶子 `type_id`。
    ///
    /// Ozon 的 `type_id` 标识商品类型（如「保温杯」「手机壳」），必须与 `description_category_id`
    /// 区分开——把类目 ID 当类型 ID 传给 `fetch_attribute_schema` 必然拿到空 / 404 schema。
    ///
    /// 解析策略（性能优先，最多递归 2 层）：
    /// 1. 取 `get_children(cat_id)`，优先返回 `type_id > 0` 的**叶子**节点；
    /// 2. 否则返回第一个 `type_id > 0` 的直接子节点；
    /// 3. 若直接子节点都没有 `type_id`，再向下一层（孙节点）查找，最多深入 1 层。
    ///
    /// 任何失败（DB 不可达、无数据、类目树未同步）都安全返回 `0`，由上游
    /// `fetch_attribute_schema` 的 4xx 重试 / Plan B 降级兜底，避免把整条链路掐死。
    fn resolve_leaf_type_id(&self, cat_id: i64) -> i64 {
        if cat_id <= 0 {
            return 0;
        }
        // 打开指向全局 app.db 的独立连接（与 OzonDescriptionCategoryRepository::from_global 同路径）。
        // 用非 panic 方式构造，确保 DB 不可用时安全降级而非让整个请求崩溃。
        let db_path = db::data_dir().join("app.db");
        let conn = match Connection::open(&db_path) {
            Ok(c) => c,
            Err(_) => return 0,
        };
        // 兜底建表（旧库可能从没执行过该 schema）。
        let _ = conn.execute_batch(CREATE_TABLE_SQL);
        let repo = OzonDescriptionCategoryRepository::new(Arc::new(Mutex::new(conn)));

        // 第一层：直接子节点。
        let children = repo.get_children(cat_id).unwrap_or_default();
        // 优先叶子节点且已绑定 type_id。
        if let Some(leaf) = children.iter().find(|c| c.type_id > 0 && c.is_leaf > 0) {
            return leaf.type_id;
        }
        // 否则返回第一个有 type_id 的子节点（可能是中间节点，Ozon 仍接受）。
        if let Some(child) = children.iter().find(|c| c.type_id > 0) {
            return child.type_id;
        }

        // 第二层：孙节点（最多再深入 1 层，控制性能）。
        for child in &children {
            if let Ok(grand) = repo.get_children(child.id) {
                if let Some(g) = grand.iter().find(|g| g.type_id > 0) {
                    return g.type_id;
                }
            }
        }
        0
    }
}
