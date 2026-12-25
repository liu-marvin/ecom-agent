//! 类目目录同步服务：两个数据源 → 同一张 `ozon_category_catalog`。
//!
//! # 只保留手动同步
//!
//! 旧实现有三条自动路径，全部移除：
//! - `spawn_category_sync()`：启动即同步 + 24h 定时（Seller API）
//! - `spawn_ozon_attribute_sync()`：启动即同步 + 24h 定时（Cookie）
//! - `category_seed_service::seed_categories_if_empty()`：随包补种
//!
//! 现在只有 [`CatalogSyncService::sync`] 一个入口，由设置页手动触发。
//! 原因：旧自动同步在 Seller API 被封时反复失败，且属性抓取的覆盖 bug
//! 在无人值守下持续破坏数据（实测 3158 行被清掉 3138 行）。
//!
//! # 分列 upsert
//!
//! 树字段与属性字段分两次写，各自只写自己负责的列（见
//! [`OzonCategoryCatalogRepository::upsert_tree_fields`] /
//! [`OzonCategoryCatalogRepository::upsert_attribute_fields`]），
//! 从根上杜绝「抓属性把类目名清空」。

use std::sync::Arc;

use serde_json::{json, Value};

use crate::application::ozon_catalog::model::{
    CatalogNode, SOURCE_SELLER_API, SOURCE_SELLER_COOKIE,
};
use crate::application::ozon_catalog::{seller_api, seller_cookie};
use crate::persistence::repositories::ozon_category_catalog_repository::OzonCategoryCatalogRepository;

/// 同步选项。
#[derive(Debug, Clone)]
pub struct SyncOptions {
    /// 数据源：`seller_api` | `seller_cookie`。
    pub source: String,
    /// 是否抓属性（只同步类目树时置 false，用于快速修复类目名）。
    pub with_attributes: bool,
    /// **先清空本地目录再全量重抓**（从 0 开始，不复用任何已有数据）。
    ///
    /// 用于「类目与属性数据不同步」时的彻底重建。默认 false（增量 upsert）。
    pub reset: bool,
    /// 属性抓取起始下标（断点续传）。默认 0 = 从头开始。
    pub start: usize,
    /// 属性抓取数量上限（0 = 全部）。默认 0 = 全量。
    pub count: usize,
    /// 每批 cid 数量。
    pub batch_size: usize,
    /// Cookie 源：卖家后台 company_id。
    pub company_id: String,
    /// Cookie 源：卖家后台「添加商品」页 URL。
    pub seller_url: String,
}

impl Default for SyncOptions {
    fn default() -> Self {
        Self {
            source: SOURCE_SELLER_API.to_string(),
            with_attributes: true,
            reset: false,
            // 从 0 开始、全量抓取。
            // 旧实现默认 `start=20, count=3138` 会跳过前 20 个类目且只覆盖部分，
            // 导致「目标类目不在候选集」——实测 3018 个叶子里找不到采集到的类目。
            start: 0,
            count: 0,
            batch_size: 20,
            company_id: "6191197".to_string(),
            seller_url: "https://seller.lotmi-market.com/app/products/add/general-info".to_string(),
        }
    }
}

impl SyncOptions {
    /// 从 `app_config["ozon_catalog_sync"]` 读取配置，缺省回退 [`Self::default`]。
    ///
    /// **不读 `start` / `count`**：同步必须始终从 0 开始、覆盖全部类目。
    /// 旧实现默认 `start=20, count=3138` 跳过前 20 个类目且只覆盖部分，
    /// 导致「采集到的类目在候选集里找不到」。断点续传由 `SyncOptions` 显式传入
    /// （仅供程序化调用，设置页不暴露），配置层面不允许缩小范围。
    pub fn from_runtime(source: &str) -> Self {
        let cfg = crate::config::load();
        let section = cfg.get("ozon_catalog_sync").cloned().unwrap_or(Value::Null);
        let mut out = Self {
            source: source.to_string(),
            ..Self::default()
        };
        if let Some(v) = section.get("batch_size").and_then(|x| x.as_u64()) {
            out.batch_size = (v as usize).max(1);
        }
        if let Some(v) = section.get("company_id").and_then(|x| x.as_str()) {
            if !v.trim().is_empty() {
                out.company_id = v.trim().to_string();
            }
        }
        if let Some(v) = section.get("seller_url").and_then(|x| x.as_str()) {
            if !v.trim().is_empty() {
                out.seller_url = v.trim().to_string();
            }
        }
        // start / count 恒为默认（0 / 0 = 从 0 开始、全量）。
        out
    }

    /// 校验数据源标识。
    pub fn validate(&self) -> Result<(), String> {
        match self.source.as_str() {
            SOURCE_SELLER_API | SOURCE_SELLER_COOKIE => Ok(()),
            other => Err(format!(
                "未知数据源 '{other}'，只支持 {SOURCE_SELLER_API} / {SOURCE_SELLER_COOKIE}"
            )),
        }
    }
}

/// 类目目录同步服务。
#[derive(Clone)]
pub struct CatalogSyncService {
    repo: OzonCategoryCatalogRepository,
    /// Seller API 端口（Cookie 源时为 None）。
    ozon_port: Option<Arc<dyn crate::adapter_port::ozon_port::OzonPort>>,
}

impl CatalogSyncService {
    /// 生产构造。
    pub fn new(
        repo: OzonCategoryCatalogRepository,
        ozon_port: Option<Arc<dyn crate::adapter_port::ozon_port::OzonPort>>,
    ) -> Self {
        Self { repo, ozon_port }
    }

    /// 生产构造（从全局连接 + 现有凭证装配）。
    pub fn from_global() -> Self {
        use crate::adapter_port::adapters::ozon_api::OzonApiAdapter;
        let repo = OzonCategoryCatalogRepository::from_global();
        let port: Arc<dyn crate::adapter_port::ozon_port::OzonPort> = Arc::new(
            OzonApiAdapter::new(crate::ozon_api_base(), String::new(), String::new()),
        );
        Self::new(repo, Some(port))
    }

    fn now() -> String {
        crate::application::now_str()
    }

    /// 手动触发一次同步。
    ///
    /// 流程：拉树 → 写树字段 → 拉属性 → 写属性字段 → 更新状态。
    /// `opts.reset` 为 true 时先清空本地目录，实现「从 0 开始全量重抓」。
    /// 失败时把原因写进 `ozon_catalog_sync_state.last_error` 并返回 `{ok:false, error}`。
    pub async fn sync(&self, opts: &SyncOptions) -> Value {
        if let Err(e) = opts.validate() {
            return json!({ "ok": false, "error": e });
        }
        let started = Self::now();
        let _ = self.repo.state_update(&json!({
            "status": "running",
            "source": opts.source,
            "phase": "tree",
            "total": 0,
            "processed": 0,
            "tree_nodes": 0,
            "attrs_ok": 0,
            "attrs_fail": 0,
            "last_error": "",
            "started_at": started,
        }));

        // reset：清空本地目录，确保从 0 开始、不复用任何历史数据。
        // 必须先于拉树，否则旧行会与新行混在一起（尤其 type_id 已被覆盖 bug 清空的暂存行）。
        let mut cleared = 0usize;
        if opts.reset {
            match self.clear_catalog().await {
                Ok(n) => {
                    cleared = n;
                    log::info!(
                        "[catalog_sync] reset：已清空本地目录 {} 行，从 0 开始全量重抓",
                        n
                    );
                }
                Err(e) => {
                    let _ = self.repo.state_update(&json!({
                        "status": "failed", "last_error": format!("清空目录失败: {e}"),
                    }));
                    return json!({ "ok": false, "error": format!("清空目录失败: {e}") });
                }
            }
        }

        let result = match opts.source.as_str() {
            SOURCE_SELLER_API => self.sync_seller_api(opts).await,
            SOURCE_SELLER_COOKIE => self.sync_seller_cookie(opts).await,
            _ => Err("未知数据源".to_string()),
        };

        match result {
            Ok(mut v) => {
                let _ = self.repo.state_update(&json!({
                    "status": "idle",
                    "phase": "done",
                    "last_error": "",
                }));
                // 把 reset 清空的行数回传给前端，便于确认「确实从 0 开始」。
                if let Some(obj) = v.as_object_mut() {
                    obj.insert("reset".to_string(), json!(opts.reset));
                    obj.insert("cleared_rows".to_string(), json!(cleared));
                }
                v
            }
            Err(e) => {
                let _ = self.repo.state_update(&json!({
                    "status": "failed",
                    "last_error": e,
                }));
                json!({ "ok": false, "error": e, "reset": opts.reset, "cleared_rows": cleared })
            }
        }
    }

    // ─────────────────────── Seller API 源 ───────────────────────

    async fn sync_seller_api(&self, opts: &SyncOptions) -> Result<Value, String> {
        let port = self
            .ozon_port
            .as_ref()
            .ok_or_else(|| "Seller API 端口未装配".to_string())?;
        let shop_config = crate::category_sync_shop_config().ok_or_else(|| {
            "未配置 Ozon Seller API 凭证：请先在系统配置或店铺配置里填写 Client-Id 与 Api-Key"
                .to_string()
        })?;

        // ① 拉树（俄文 + 中文）。
        let ru_tree = port
            .description_category_tree(&shop_config, seller_api::LANG_RU)
            .await
            .map_err(|e| format!("拉取类目树(DEFAULT)失败: {e}"))?;
        // 中文树失败不致命：降级为只有俄文名。
        let zh_tree = port
            .description_category_tree(&shop_config, seller_api::LANG_ZH)
            .await
            .ok();

        let nodes = seller_api::flatten_tree(&ru_tree, zh_tree.as_ref());
        if nodes.is_empty() {
            return Err("类目树为空：Ozon 未返回任何节点".to_string());
        }

        // ② 写树字段（不碰属性）。
        let tree_nodes = self.write_tree(nodes.clone()).await?;
        // ②b 把迁移暂存行的属性回填到真实 type_id 行（见 backfill_staged_attributes）。
        let backfilled = self.backfill_staged_attributes(&nodes).await?;
        let _ = self.repo.state_update(&json!({
            "phase": "attrs",
            "tree_nodes": tree_nodes,
        }));

        if !opts.with_attributes {
            return Ok(json!({
                "ok": true, "source": opts.source, "tree_nodes": tree_nodes,
                "attrs_ok": 0, "attrs_fail": 0, "skipped_attrs": true,
                "attrs_backfilled": backfilled,
            }));
        }

        // ③ 拉属性：Seller API 按 (cid, type_id) 精确拉取。
        let leaves: Vec<&CatalogNode> = nodes.iter().filter(|n| n.is_selectable()).collect();
        let total = leaves.len();
        let _ = self.repo.state_update(&json!({ "total": total }));

        let mut ok = 0usize;
        let mut fail = 0usize;
        let mut last_err = String::new();
        for (idx, leaf) in leaves.iter().enumerate() {
            match port
                .category_attributes(leaf.description_category_id, leaf.type_id)
                .await
            {
                Ok(resp) => {
                    let attrs = seller_api::parse_attributes(&resp);
                    if attrs.is_empty() {
                        fail += 1;
                    } else {
                        let payload = self.build_attr_payload(
                            leaf.description_category_id,
                            leaf.type_id,
                            &attrs,
                        );
                        match self.write_attrs(vec![payload]).await {
                            Ok(n) => ok += n,
                            Err(e) => {
                                fail += 1;
                                last_err = e;
                            }
                        }
                    }
                }
                Err(e) => {
                    fail += 1;
                    last_err = format!(
                        "cid={} type_id={}: {e}",
                        leaf.description_category_id, leaf.type_id
                    );
                    // 凭证/权限错误：继续跑只会刷同样错误，直接中止。
                    if e.is_credential() {
                        let _ = self.repo.state_update(&json!({
                            "processed": idx + 1, "attrs_ok": ok, "attrs_fail": fail,
                        }));
                        return Err(format!("Seller API 凭证/权限不可用，已中止: {last_err}"));
                    }
                }
            }
            if (idx + 1) % 20 == 0 {
                let _ = self.repo.state_update(&json!({
                    "processed": idx + 1, "attrs_ok": ok, "attrs_fail": fail,
                }));
            }
        }

        let _ = self.repo.state_update(&json!({
            "processed": total, "attrs_ok": ok, "attrs_fail": fail,
        }));
        Ok(json!({
            "ok": true, "source": opts.source, "tree_nodes": tree_nodes,
            "attrs_ok": ok, "attrs_fail": fail,
            "last_error": last_err,
        }))
    }

    // ─────────────────────── Cookie 源 ───────────────────────

    async fn sync_seller_cookie(&self, opts: &SyncOptions) -> Result<Value, String> {
        use crate::browser_driver::{BrowserDriverFactory, BrowserDriverKind};

        // 必须用 EgoLite：复用用户浏览器 Profile 登录态，Electron 无登录态。
        let mut dcfg = crate::config::browser_driver_config();
        dcfg.kind = BrowserDriverKind::EgoLite;
        let driver = BrowserDriverFactory::launch(BrowserDriverKind::EgoLite, &dcfg)
            .await
            .map_err(|e| format!("启动 EgoLite 驱动失败: {e}"))?;

        let result = self.sync_cookie_with_driver(&*driver, opts).await;
        let _ = driver.kill().await;
        result
    }

    /// Cookie 源同步实现体（driver 由调用方注入，便于测试）。
    async fn sync_cookie_with_driver(
        &self,
        driver: &dyn crate::browser_driver::BrowserDriver,
        opts: &SyncOptions,
    ) -> Result<Value, String> {
        // ① 拉树。
        driver
            .open(&opts.seller_url, "")
            .await
            .map_err(|e| format!("打开卖家后台失败: {e}"))?;
        let script = crate::enrichment_probes::FETCH_SELLER_TREE_JS
            .replace("__COMPANY_ID__", &opts.company_id);
        let resp = driver
            .evaluate(&script)
            .await
            .map_err(|e| format!("执行类目树探针失败: {e}"))?;
        if !resp.get("ok").and_then(|v| v.as_bool()).unwrap_or(false) {
            return Err(format!(
                "类目树抓取失败（未登录/403）: {}",
                resp.get("err").and_then(|v| v.as_str()).unwrap_or("未知")
            ));
        }
        let body = resp.get("body").and_then(|v| v.as_str()).unwrap_or("");
        let tree: Value = serde_json::from_str(body).map_err(|e| format!("解析类目树失败: {e}"))?;

        // 中文树：探针硬编码 x-o3-language: ru，能否取中文未经实测，
        // 这里不强行请求，name_zh 留空由 display_name 回退俄文。
        let nodes = seller_cookie::flatten_tree(&tree, None);
        if nodes.is_empty() {
            return Err("类目树无节点".to_string());
        }

        // ② 写树字段（不碰属性）。
        let tree_nodes = self.write_tree(nodes.clone()).await?;
        // ②b 把迁移暂存行的属性回填到真实 type_id 行。
        let backfilled = self.backfill_staged_attributes(&nodes).await?;
        let _ = self.repo.state_update(&json!({
            "phase": "attrs", "tree_nodes": tree_nodes,
        }));

        if !opts.with_attributes {
            return Ok(json!({
                "ok": true, "source": opts.source, "tree_nodes": tree_nodes,
                "attrs_ok": 0, "attrs_fail": 0, "skipped_attrs": true,
                "attrs_backfilled": backfilled,
            }));
        }

        // ③ 拉属性：Cookie 接口只接受 cid（无 type_id），
        //    落库时写到该 cid 的每个 type_id 行（读路径统一，无回退分支）。
        let mut cids = seller_cookie::collect_cids(&nodes);
        if opts.count > 0 {
            let start = opts.start.min(cids.len());
            let end = (start + opts.count).min(cids.len());
            cids = cids[start..end].to_vec();
        }
        let total = cids.len();
        let _ = self.repo.state_update(&json!({ "total": total }));

        // cid → 该 cid 下的全部 type_id（属性要写到每一行）。
        let mut cid_types: std::collections::HashMap<i64, Vec<i64>> =
            std::collections::HashMap::new();
        for n in &nodes {
            if n.is_selectable() {
                cid_types
                    .entry(n.description_category_id)
                    .or_default()
                    .push(n.type_id);
            }
        }

        let batch = opts.batch_size.max(1);
        let mut ok = 0usize;
        let mut fail = 0usize;
        let mut processed = 0usize;
        let mut last_err = String::new();

        for chunk in cids.chunks(batch) {
            match self.fetch_cookie_attrs(driver, opts, chunk).await {
                Ok(items) => {
                    for (cid, attrs) in items {
                        let Some(type_ids) = cid_types.get(&cid) else {
                            continue;
                        };
                        let mut payload = Vec::new();
                        for tid in type_ids {
                            payload.push(self.build_attr_payload(cid, *tid, &attrs));
                        }
                        match self.write_attrs(payload).await {
                            Ok(n) => ok += n,
                            Err(e) => {
                                fail += 1;
                                last_err = e;
                            }
                        }
                    }
                }
                Err(e) => {
                    fail += chunk.len();
                    last_err = e;
                }
            }
            processed += chunk.len();
            let _ = self.repo.state_update(&json!({
                "processed": processed, "attrs_ok": ok, "attrs_fail": fail,
            }));
        }

        Ok(json!({
            "ok": true, "source": opts.source, "tree_nodes": tree_nodes,
            "attrs_ok": ok, "attrs_fail": fail, "last_error": last_err,
        }))
    }

    /// 单批抓属性：导航到卖家后台 → evaluate 探针 → 归一化。
    async fn fetch_cookie_attrs(
        &self,
        driver: &dyn crate::browser_driver::BrowserDriver,
        opts: &SyncOptions,
        cids: &[i64],
    ) -> Result<
        Vec<(
            i64,
            Vec<crate::application::ozon_catalog::model::CatalogAttribute>,
        )>,
        String,
    > {
        driver
            .open(&opts.seller_url, "")
            .await
            .map_err(|e| format!("打开卖家后台失败: {e}"))?;
        let batch_json = serde_json::to_string(cids).map_err(|e| format!("批次序列化: {e}"))?;
        let script = crate::enrichment_probes::FETCH_OZON_ATTRS_JS
            .replace("__BATCH__", &batch_json)
            .replace("__COMPANY_ID__", &opts.company_id)
            .replace("__DICT_LIMIT__", "\"100\"");
        let resp = driver
            .evaluate(&script)
            .await
            .map_err(|e| format!("执行属性探针失败: {e}"))?;
        let arr = resp
            .as_array()
            .ok_or_else(|| format!("属性探针返回非数组: {resp}"))?;

        let mut out = Vec::new();
        for item in arr {
            let cid = item.get("cid").and_then(|v| v.as_i64()).unwrap_or(0);
            let ok = item.get("ok").and_then(|v| v.as_bool()).unwrap_or(false);
            if !ok || cid == 0 {
                continue;
            }
            let body_str = item.get("body").and_then(|v| v.as_str()).unwrap_or("");
            let Ok(body) = serde_json::from_str::<Value>(body_str) else {
                continue;
            };
            let attrs = seller_cookie::parse_attributes(&body);
            if attrs.is_empty() {
                continue;
            }
            out.push((cid, attrs));
        }
        Ok(out)
    }

    // ─────────────────────── 写库 ───────────────────────

    /// 清空本地类目目录（`reset` 模式），返回删除行数。
    ///
    /// 用于「类目与属性数据不同步」时从 0 彻底重建：旧行（尤其 type_id 已被
    /// 覆盖 bug 清空的暂存行）会与新拉取的树结构混在一起，必须先清干净。
    async fn clear_catalog(&self) -> Result<usize, String> {
        let repo = self.repo.clone();
        tokio::task::spawn_blocking(move || repo.truncate())
            .await
            .map_err(|e| format!("spawn_blocking(truncate): {e}"))?
    }

    /// 写树字段（spawn_blocking）。
    async fn write_tree(&self, nodes: Vec<CatalogNode>) -> Result<usize, String> {
        let repo = self.repo.clone();
        tokio::task::spawn_blocking(move || repo.upsert_tree_fields(&nodes))
            .await
            .map_err(|e| format!("spawn_blocking(tree): {e}"))?
    }

    /// 写属性字段（spawn_blocking）。
    async fn write_attrs(&self, payload: Vec<(i64, i64, String, i64)>) -> Result<usize, String> {
        let repo = self.repo.clone();
        tokio::task::spawn_blocking(move || repo.upsert_attribute_fields(&payload))
            .await
            .map_err(|e| format!("spawn_blocking(attrs): {e}"))?
    }

    /// 把迁移暂存行 `(cid, 0)` 的属性回填到该 cid 的每个真实 type_id 行。
    ///
    /// # 背景
    ///
    /// 旧表 `ozon_categories` 的 3138 行属性（285MB）在覆盖 bug 中丢了 type_id，
    /// 迁移 bin 只能先落到 `(cid, 0)` 暂存行（`source='legacy_migration'`）。
    /// 树同步拉回真实结构后，本方法把暂存属性复制到各 type_id 行，
    /// 避免重抓 3138 个类目的属性（每批 20 个，非常慢）。
    ///
    /// 只回填「尚无属性」的行，不覆盖同步刚抓到的新属性。
    async fn backfill_staged_attributes(&self, nodes: &[CatalogNode]) -> Result<usize, String> {
        // 找出有暂存行的 cid。
        let staged: Vec<i64> = {
            let repo = self.repo.clone();
            tokio::task::spawn_blocking(move || repo.staged_cids())
                .await
                .map_err(|e| format!("spawn_blocking(staged): {e}"))??
        };
        if staged.is_empty() {
            return Ok(0);
        }

        let mut payload = Vec::new();
        for cid in staged {
            let staged_row = {
                let repo = self.repo.clone();
                tokio::task::spawn_blocking(move || repo.find(cid, 0))
                    .await
                    .map_err(|e| format!("spawn_blocking(find staged): {e}"))??
            };
            let Some(staged_row) = staged_row else {
                continue;
            };
            if staged_row.attribute_count <= 0 {
                continue;
            }
            // 该 cid 在本次树同步里的全部 type_id。
            let type_ids: Vec<i64> = nodes
                .iter()
                .filter(|n| n.description_category_id == cid && n.type_id > 0)
                .map(|n| n.type_id)
                .collect();
            for tid in type_ids {
                // 已有属性的行不覆盖（同步刚抓到的更准）。
                let existing = {
                    let repo = self.repo.clone();
                    tokio::task::spawn_blocking(move || repo.find(cid, tid))
                        .await
                        .map_err(|e| format!("spawn_blocking(find): {e}"))??
                };
                if existing.map(|r| r.attribute_count > 0).unwrap_or(false) {
                    continue;
                }
                payload.push((
                    cid,
                    tid,
                    staged_row.attributes_json.clone(),
                    staged_row.attribute_count,
                ));
            }
        }
        if payload.is_empty() {
            return Ok(0);
        }
        let n = self.write_attrs(payload).await?;
        log::info!("[catalog_sync] 回填迁移暂存属性 {} 行", n);
        Ok(n)
    }

    /// 构造属性写库载荷。
    fn build_attr_payload(
        &self,
        cid: i64,
        type_id: i64,
        attrs: &[crate::application::ozon_catalog::model::CatalogAttribute],
    ) -> (i64, i64, String, i64) {
        let values: Vec<Value> = attrs.iter().map(|a| a.to_value()).collect();
        let json_str = serde_json::to_string(&values).unwrap_or_else(|_| "[]".to_string());
        (cid, type_id, json_str, values.len() as i64)
    }

    /// 同步状态（设置页轮询）。
    pub fn status(&self) -> Value {
        let state = self
            .repo
            .state_get()
            .unwrap_or_else(|e| json!({ "error": e }));
        let (rows, leaves, covered, attrs) = self.repo.stats().unwrap_or((0, 0, 0, 0));
        let by_source = self.repo.stats_by_source().unwrap_or_default();
        json!({
            "ok": true,
            "state": state,
            "stats": {
                "rows": rows,
                "leaves": leaves,
                "covered": covered,
                "attributes": attrs,
                "by_source": by_source
                    .into_iter()
                    .map(|(s, n)| json!({ "source": s, "rows": n }))
                    .collect::<Vec<_>>(),
            },
        })
    }
}

#[cfg(test)]
#[path = "tests_service.rs"]
mod tests_service;
