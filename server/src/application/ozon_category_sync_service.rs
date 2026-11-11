//! Ozon 类目树后台同步服务（P1）。
//!
//! 设计依据：AI 模块一键优化设计 §3.2 / §7.8。
//!
//! # 职责
//!
//! 1. 全量拉取 `POST /v1/description-category/tree`（递归树，官方契约
//!    https://docs.ozon.ru/api/seller/zh/#operation/DescriptionCategoryAPI_GetTree）
//! 2. 递归遍历，每节点 upsert 到 `ozon_description_categories` 表
//! 3. 拉两次（`language: "DEFAULT"` → name_ru，`language: "ZH_HANS"` → name_zh），
//!    按 `description_category_id` 合并后一次写入
//! 4. 后台定时任务：首次启动后立即同步一次，之后每 24h 全量刷新
//!
//! # 官方树结构（区别于初版假设）
//!
//! - 节点字段：`description_category_id` / `category_name` / `disabled` / `children`
//! - 层级完全靠 `children` 嵌套表达，**无 `parent_id` 字段**（递归遍历时用参数传递 parent）
//! - 末级叶子：`{type_name, type_id, disabled, children: []}` —— `type_id` 只在叶子节点存在
//!
//! # 容错模式（仿 `spawn_overrides_load`）
//!
//! - `AtomicBool` CAS 标志位防重入（进程内只 spawn 一次后台任务）
//! - 无 tokio 运行时时静默跳过（同步单测 / CLI 工具）
//! - 同步失败只记一条 `log::warn`，不阻塞服务启动，保留本地类目缓存
//! - 凭证/权限类失败不再重复刷日志，改为每 6h 静默重试；每轮重新读取当前配置，
//!   用户修好密钥后无需重启即可自动恢复（也可在设置页手动同步立即生效）

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use serde_json::Value;

use crate::adapter_port::ozon_port::{is_credential_error_text, OzonPort};
use crate::persistence::repositories::ozon_description_category_repository::{
    OzonDescriptionCategoryRepository, OzonDescriptionCategoryRow,
};

/// 同步间隔：24 小时全量刷新（Ozon 类目树变更频率低）。
const SYNC_INTERVAL_SECS: u64 = 24 * 3600;
/// 凭证/权限不可用时的静默重试间隔：比正常刷新短，便于修好密钥后自动恢复。
const CREDENTIAL_RETRY_SECS: u64 = 6 * 3600;

/// 语言：俄文（官方 DEFAULT）。
const LANG_RU: &str = "DEFAULT";
/// 语言：简体中文（官方 ZH_HANS）。
const LANG_ZH: &str = "ZH_HANS";

/// 后台同步是否已发起（进程内只真正执行一次）。
static SYNC_STARTED: AtomicBool = AtomicBool::new(false);

pub struct OzonCategorySyncService {
    ozon_port: Arc<dyn OzonPort>,
    repo: OzonDescriptionCategoryRepository,
    shop_config: Value,
    /// 每轮同步前重新读取凭证的函数；`None` 时退化为构造时传入的 `shop_config`。
    /// 生产环境由 `spawn_background` 注入 `category_sync_shop_config`，让改密钥后无需重启。
    config_loader: Option<fn() -> Option<Value>>,
}

impl OzonCategorySyncService {
    pub fn new(
        ozon_port: Arc<dyn OzonPort>,
        repo: OzonDescriptionCategoryRepository,
        shop_config: Value,
    ) -> Self {
        Self {
            ozon_port,
            repo,
            shop_config,
            config_loader: None,
        }
    }

    /// 带凭证热加载构造：后台任务每轮同步都会重新读取当前 `app_config` / `shops`。
    pub fn with_config_loader(
        ozon_port: Arc<dyn OzonPort>,
        repo: OzonDescriptionCategoryRepository,
        shop_config: Value,
        config_loader: fn() -> Option<Value>,
    ) -> Self {
        let mut service = Self::new(ozon_port, repo, shop_config);
        service.config_loader = Some(config_loader);
        service
    }

    /// 取本轮生效的凭证：优先热加载，失败/未配置时回退到构造时的快照。
    fn current_shop_config(&self) -> Result<Value, String> {
        let cfg = self
            .config_loader
            .and_then(|loader| loader())
            .unwrap_or_else(|| self.shop_config.clone());
        let client_id = cfg
            .get("client_id")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim();
        let api_key = cfg
            .get("api_key")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim();
        if client_id.is_empty() || api_key.is_empty() {
            return Err("未配置 Ozon Seller API 凭证".to_string());
        }
        Ok(cfg)
    }

    /// 全量同步：拉两次 Ozon `/v1/description-category/tree`（DEFAULT 俄文 + ZH_HANS 中文），
    /// 按 `description_category_id` 合并后递归遍历 upsert。
    ///
    /// 返回 upsert 行数。
    pub async fn sync_full(&self) -> Result<usize, String> {
        let shop_config = self.current_shop_config()?;
        let ru_tree = self
            .ozon_port
            .description_category_tree(&shop_config, LANG_RU)
            .await
            .map_err(|e| format!("description_category_tree(DEFAULT): {}", e))?;
        let zh_tree = self
            .ozon_port
            .description_category_tree(&shop_config, LANG_ZH)
            .await
            .map_err(|e| format!("description_category_tree(ZH_HANS): {}", e))?;

        // 以俄文树为主，按 id 合并中文名。
        let mut ru_rows = flatten_tree(&ru_tree, LANG_RU);
        let zh_rows = flatten_tree(&zh_tree, LANG_ZH);
        let zh_map: HashMap<i64, String> = zh_rows.into_iter().map(|r| (r.id, r.name_zh)).collect();
        for r in &mut ru_rows {
            if let Some(zh) = zh_map.get(&r.id) {
                r.name_zh = zh.clone();
            }
        }

        let db = self.repo.db_handle();
        let count = tokio::task::spawn_blocking(move || {
            let repo = OzonDescriptionCategoryRepository::new(db);
            repo.upsert_batch(&ru_rows)
        })
        .await
        .map_err(|e| format!("spawn_blocking: {}", e))??;
        log::info!("[ozon_category_sync] sync_full 完成 | upsert {} 行", count);
        Ok(count)
    }

    /// 增量同步（本期简化为调 sync_full）。
    pub async fn sync_incremental(&self) -> Result<usize, String> {
        self.sync_full().await
    }

    /// 启动后台同步任务（幂等 CAS + 容错模式）。
    ///
    /// - `AtomicBool` CAS 保证进程内只 spawn 一次
    /// - 无 tokio 运行时时静默跳过（不 panic）
    /// - 首次启动后立即同步一次，之后每 24h 全量刷新
    /// - 凭证/权限失败只记一条 warn，保留本地缓存；每 6h 静默重试并热加载新凭证
    pub fn spawn_background(
        ozon_port: Arc<dyn OzonPort>,
        repo: OzonDescriptionCategoryRepository,
        shop_config: Value,
    ) {
        let _ = Self::spawn_background_with_config_loader(
            &SYNC_STARTED,
            ozon_port,
            repo,
            shop_config,
            Some(crate::category_sync_shop_config),
        );
    }

    /// `spawn_background` 的可测实现体：标志位由调用方注入，凭证固定为传入快照。
    ///
    /// 返回 `true` 表示本次真正发起了后台任务；`false` 表示已发起过或无运行时。
    pub fn spawn_background_with(
        started: &AtomicBool,
        ozon_port: Arc<dyn OzonPort>,
        repo: OzonDescriptionCategoryRepository,
        shop_config: Value,
    ) -> bool {
        Self::spawn_background_with_config_loader(started, ozon_port, repo, shop_config, None)
    }

    /// 后台任务实现体：`config_loader` 为 `Some` 时每轮重新读取凭证。
    pub fn spawn_background_with_config_loader(
        started: &AtomicBool,
        ozon_port: Arc<dyn OzonPort>,
        repo: OzonDescriptionCategoryRepository,
        shop_config: Value,
        config_loader: Option<fn() -> Option<Value>>,
    ) -> bool {
        // CAS 防重入。
        if started
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return false;
        }

        match tokio::runtime::Handle::try_current() {
            Ok(handle) => {
                handle.spawn(async move {
                    let service = match config_loader {
                        Some(loader) => OzonCategorySyncService::with_config_loader(
                            ozon_port,
                            repo,
                            shop_config,
                            loader,
                        ),
                        None => OzonCategorySyncService::new(ozon_port, repo, shop_config),
                    };

                    // 凭证/权限阻断态：只打一次完整诊断，之后静默重试。
                    let mut credential_blocked = false;
                    let mut round = 0usize;
                    loop {
                        if round > 0 {
                            let delay = sync_delay_secs(credential_blocked);
                            tokio::time::sleep(std::time::Duration::from_secs(delay)).await;
                        }
                        let phase = if round == 0 { "首次同步" } else { "定时同步" };

                        match service.sync_full().await {
                            Ok(n) => {
                                log::info!("[ozon_category_sync] {}完成 | {} 行", phase, n);
                                if credential_blocked {
                                    log::info!(
                                        "[ozon_category_sync] Ozon 凭证/权限已恢复，恢复 24h 定时同步"
                                    );
                                    credential_blocked = false;
                                }
                            }
                            Err(e) => {
                                if is_permanent_sync_failure(&e) {
                                    if !credential_blocked {
                                        log::warn!(
                                            "[ozon_category_sync] {}失败：Ozon 凭证/权限不可用，继续使用本地类目缓存（服务已正常启动）；每 6h 自动重试，修正密钥/账户权限后也可在设置页手动同步，无需重启: {}",
                                            phase,
                                            e
                                        );
                                        credential_blocked = true;
                                    }
                                    // 已处于阻断态：不再重复刷同一条长诊断。
                                } else {
                                    log::warn!(
                                        "[ozon_category_sync] {}失败（保留旧缓存）: {}",
                                        phase,
                                        e
                                    );
                                    credential_blocked = false;
                                }
                            }
                        }
                        round += 1;
                    }
                });
                true
            }
            Err(_) => {
                // 复位标志：当前无运行时，后续在 tokio 上下文里应能补上。
                started.store(false, Ordering::SeqCst);
                log::debug!("[ozon_category_sync] 当前无 tokio 运行时，跳过后台同步");
                false
            }
        }
    }
}

/// 凭证/权限/未配置类失败：重试本身不会改善，应进入低频静默重试态。
fn is_permanent_sync_failure(e: &str) -> bool {
    is_credential_error_text(e) || e.contains("未配置 Ozon Seller API 凭证")
}

/// 下一轮同步的等待秒数。测试可用 `OZON_CATEGORY_SYNC_DELAY_SECS` 缩短间隔，
/// 避免为了验证「只记一次日志」真的等 6 小时。
fn sync_delay_secs(credential_blocked: bool) -> u64 {
    let default = if credential_blocked {
        CREDENTIAL_RETRY_SECS
    } else {
        SYNC_INTERVAL_SECS
    };
    std::env::var("OZON_CATEGORY_SYNC_DELAY_SECS")
        .ok()
        .and_then(|v| v.parse::<u64>().ok())
        .filter(|secs| *secs > 0)
        .unwrap_or(default)
}

// ─────────────────────────── 递归树扁平化 ───────────────────────────

/// 递归遍历 Ozon `/v1/description-category/tree` 的返回 JSON，扁平化为 `Vec<OzonDescriptionCategoryRow>`。
///
/// 官方返回格式：`{result: [{description_category_id, category_name, disabled, children: [...]}]}`
/// - description_category 节点：`description_category_id` / `category_name` / `disabled` / `children`
/// - 末级叶子是 type 节点：`{type_name, type_id, disabled, children: []}`，**没有 description_category_id**
/// - 层级靠 `children` 嵌套表达，无 `parent_id` 字段（递归时用参数传递 parent）
///
/// # 叶子归并策略
///
/// type 节点无 `description_category_id`，无法作为表主键 `id` 独立成行，因此**归并到父
/// description_category 行**：叶子行 `id` = 父 desc_cat id、`type_id` = type 的 type_id、
/// `name_*` = type 的 type_name（与设计 §3.5 reverse_lookup 示例一致：
/// `{id: 17027813, type_id: 94024, name_zh: "保温杯"}`）。一个 desc_cat 下有多个 type 时取第一个。
///
/// `is_leaf` 判断：children 中含 description_category 节点 → 非叶子（0）；children 全是
/// type 节点（或为空）→ 叶子（1，可挂商品）。
fn flatten_tree(tree_json: &Value, lang: &str) -> Vec<OzonDescriptionCategoryRow> {
    let mut rows = Vec::new();
    let empty: Vec<Value> = Vec::new();
    let result = tree_json
        .get("result")
        .and_then(|v| v.as_array())
        .unwrap_or(&empty);
    for node in result {
        flatten_node(node, 0, lang, &mut rows);
    }
    rows
}

/// 按语言填 name_zh / name_ru（DEFAULT → name_ru；ZH_HANS → name_zh）。
fn name_for_lang(name: String, lang: &str) -> (String, String) {
    if lang == LANG_ZH {
        (name, String::new())
    } else {
        (String::new(), name)
    }
}

/// 递归处理单个 description_category 节点。`parent_id` 由递归调用方传入（根节点为 0）。
/// type 节点（无 `description_category_id`）不单独成行，由本函数归并处理。
fn flatten_node(
    node: &Value,
    parent_id: i64,
    lang: &str,
    rows: &mut Vec<OzonDescriptionCategoryRow>,
) {
    let id = node
        .get("description_category_id")
        .and_then(|v| v.as_i64())
        .unwrap_or(0);
    if id == 0 {
        return; // type 节点无 desc_cat_id，不单独成行（父节点已归并）
    }
    let category_name = node
        .get("category_name")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let children = node.get("children").and_then(|v| v.as_array());

    // children 中是否含 description_category 节点（即还有子类目）？
    let has_desc_children = children
        .map(|arr| {
            arr.iter()
                .any(|c| c.get("description_category_id").is_some())
        })
        .unwrap_or(false);

    if has_desc_children {
        // 非末级 desc_cat：is_leaf=0，type_id=0，name=category_name。
        let (name_zh, name_ru) = name_for_lang(category_name, lang);
        rows.push(OzonDescriptionCategoryRow {
            id,
            type_id: 0,
            parent_id,
            name_zh,
            name_ru,
            path_zh: String::new(),
            path_ru: String::new(),
            is_leaf: 0,
        });
        if let Some(arr) = children {
            for child in arr {
                flatten_node(child, id, lang, rows);
            }
        }
    } else {
        // 末级 desc_cat：children 为 type 节点数组（或空）。
        // 取第一个 type 归并：name=type_name（无 type 时回退 category_name），type_id=type 的 type_id。
        let first_type = children.and_then(|arr| arr.first());
        let type_name = first_type
            .and_then(|c| c.get("type_name").and_then(|v| v.as_str()))
            .unwrap_or("")
            .to_string();
        let type_id = first_type
            .and_then(|c| c.get("type_id").and_then(|v| v.as_i64()))
            .unwrap_or(0);
        let display_name = if type_name.is_empty() {
            category_name
        } else {
            type_name
        };
        let (name_zh, name_ru) = name_for_lang(display_name, lang);
        rows.push(OzonDescriptionCategoryRow {
            id,
            type_id,
            parent_id,
            name_zh,
            name_ru,
            path_zh: String::new(),
            path_ru: String::new(),
            is_leaf: 1,
        });
    }
}

// ─────────────────────────── 单元测试 ───────────────────────────

#[cfg(test)]
#[path = "tests_ozon_category_sync_service.rs"]
mod tests_ozon_category_sync_service;
