//! 选品策略包应用服务：CRUD、导入导出、内置模板补种。
//!
//! 所有底层 SQLite 阻塞操作均通过 `tokio::task::spawn_blocking` 隔离；
//! 所有接口均显式透传 `&ExecutionContext`（ADR-0003 / 多租户边界）。

use platform_spi::{ExecutionContext, PlatformId};
use selection_core::{PolicyFilter, SelectionPolicy, SelectionPolicyRecord, StoreError};
use std::sync::Arc;

/// 选品策略应用服务（内部持有可线程安全共享的仓储引用）。
pub struct SelectionPolicyService {
    repo: Arc<selection_store::SqliteSelectionPolicyRepository>,
}

impl SelectionPolicyService {
    /// 基于全局 DB 连接构造服务实例。
    pub fn instance() -> Result<Self, StoreError> {
        use crate::db;
        let repo =
            selection_store::SqliteSelectionPolicyRepository::from_static_connection(db::db());
        Ok(Self {
            repo: Arc::new(repo),
        })
    }

    /// 基于外部仓储构造服务实例（供单元测试使用独立临时库）。
    #[must_use]
    pub fn with_repo(repo: selection_store::SqliteSelectionPolicyRepository) -> Self {
        Self {
            repo: Arc::new(repo),
        }
    }

    /// 解析平台标识字符串为 `PlatformId`。
    fn parse_platform(s: &str) -> PlatformId {
        match s.to_lowercase().as_str() {
            "ozon" => PlatformId::Ozon,
            "wildberries" => PlatformId::Wildberries,
            "yandex_market" => PlatformId::YandexMarket,
            "tiktok_shop" => PlatformId::TikTokShop,
            "noon" => PlatformId::Noon,
            other => PlatformId::Custom(other.to_string()),
        }
    }

    /// 幂等补种官方内置策略模板。
    pub async fn seed_builtins(
        &self,
        ctx: &ExecutionContext,
        builtins: &[SelectionPolicy],
    ) -> Result<usize, StoreError> {
        let repo = Arc::clone(&self.repo);
        let ctx = ctx.clone();
        let builtins = builtins.to_vec();
        tokio::task::spawn_blocking(move || repo.seed_builtins_sync(&ctx, &builtins))
            .await
            .map_err(|e| StoreError::Backend(format!("执行策略补种任务失败：{e}")))?
    }

    /// 应用启动时幂等补种内置 Ozon 策略模板。
    pub async fn seed_builtin_ozon_policies() -> Result<usize, StoreError> {
        let builtins = crate::adapters::ozon_russia::builtin_policies()
            .map_err(|e| StoreError::Serialization(e.to_string()))?;
        let service = Self::instance()?;
        let ctx = ExecutionContext::local_default();
        service.seed_builtins(&ctx, &builtins).await
    }

    /// 列出策略包（内置 + 自定义）。
    pub async fn list(
        &self,
        ctx: &ExecutionContext,
        platform: Option<&str>,
    ) -> Result<Vec<SelectionPolicyRecord>, StoreError> {
        let repo = Arc::clone(&self.repo);
        let ctx = ctx.clone();
        let filter = PolicyFilter {
            platform: platform.map(Self::parse_platform),
            include_builtin: true,
        };
        tokio::task::spawn_blocking(move || repo.list_sync(&ctx, &filter))
            .await
            .map_err(|e| StoreError::Backend(format!("执行策略列表查询失败：{e}")))?
    }

    /// 新建/克隆自定义策略包（禁止伪造 `builtin`，禁止覆盖已有策略 ID）。
    pub async fn create(
        &self,
        ctx: &ExecutionContext,
        policy: SelectionPolicy,
    ) -> Result<SelectionPolicyRecord, StoreError> {
        if policy.builtin {
            return Err(StoreError::Serialization(
                "用户策略不得伪造 builtin 标记，请将其设为 false".to_string(),
            ));
        }
        let repo = Arc::clone(&self.repo);
        let ctx = ctx.clone();
        tokio::task::spawn_blocking(move || {
            if repo.get_by_id_sync(&ctx, &policy.policy_id)?.is_some() {
                return Err(StoreError::Conflict(format!(
                    "策略 {} 已存在，请更换 ID 或使用更新接口",
                    policy.policy_id
                )));
            }
            repo.upsert_sync(&ctx, &policy)
        })
        .await
        .map_err(|e| StoreError::Backend(format!("执行创建策略任务失败：{e}")))?
    }

    /// 更新自定义策略包（拦截对内置策略的更新）。
    pub async fn update(
        &self,
        ctx: &ExecutionContext,
        policy: SelectionPolicy,
    ) -> Result<SelectionPolicyRecord, StoreError> {
        if policy.builtin {
            return Err(StoreError::Conflict(
                "官方预置策略禁止直接修改，请先克隆自定义副本".to_string(),
            ));
        }
        let repo = Arc::clone(&self.repo);
        let ctx = ctx.clone();
        tokio::task::spawn_blocking(move || {
            let existing = repo.get_by_id_sync(&ctx, &policy.policy_id)?;
            match existing {
                None => Err(StoreError::NotFound(policy.policy_id.clone())),
                Some(rec) if rec.policy.builtin => Err(StoreError::Conflict(
                    "官方预置策略禁止直接修改，请先克隆自定义副本".to_string(),
                )),
                Some(_) => repo.upsert_sync(&ctx, &policy),
            }
        })
        .await
        .map_err(|e| StoreError::Backend(format!("执行更新策略任务失败：{e}")))?
    }

    /// 删除自定义策略包（拦截对内置策略的删除）。
    pub async fn delete(&self, ctx: &ExecutionContext, policy_id: &str) -> Result<(), StoreError> {
        let repo = Arc::clone(&self.repo);
        let ctx = ctx.clone();
        let policy_id = policy_id.to_string();
        tokio::task::spawn_blocking(move || {
            let existing = repo.get_by_id_sync(&ctx, &policy_id)?;
            match existing {
                None => Err(StoreError::NotFound(policy_id)),
                Some(rec) if rec.policy.builtin => Err(StoreError::Conflict(format!(
                    "官方预置策略 {policy_id} 禁止删除"
                ))),
                Some(_) => repo.delete_custom_sync(&ctx, &policy_id),
            }
        })
        .await
        .map_err(|e| StoreError::Backend(format!("执行删除策略任务失败：{e}")))?
    }

    /// 获取或导出单条策略包（NotFound 携带真实 `policy_id`）。
    pub async fn export(
        &self,
        ctx: &ExecutionContext,
        policy_id: &str,
    ) -> Result<SelectionPolicy, StoreError> {
        self.get_or_export(ctx, policy_id).await
    }

    /// 按字符串读取单条策略（NotFound 携带真实 `policy_id`）。
    pub async fn get_or_export(
        &self,
        ctx: &ExecutionContext,
        policy_id: &str,
    ) -> Result<SelectionPolicy, StoreError> {
        let repo = Arc::clone(&self.repo);
        let ctx = ctx.clone();
        let id_owned = policy_id.to_string();
        let rec = tokio::task::spawn_blocking(move || repo.get_by_id_sync(&ctx, &id_owned))
            .await
            .map_err(|e| StoreError::Backend(format!("执行读取策略任务失败：{e}")))??;
        rec.map(|r| r.policy)
            .ok_or_else(|| StoreError::NotFound(policy_id.to_string()))
    }

    /// 导入结构化策略包：强制 `builtin=false`，校验后覆盖自定义策略（阻止覆盖内置策略）。
    pub async fn import_policy(
        &self,
        ctx: &ExecutionContext,
        mut policy: SelectionPolicy,
        known_plugins: &[&str],
    ) -> Result<SelectionPolicyRecord, StoreError> {
        policy.builtin = false;
        let errors = policy.validation_errors(known_plugins);
        if !errors.is_empty() {
            return Err(StoreError::Validation(errors));
        }
        let repo = Arc::clone(&self.repo);
        let ctx = ctx.clone();
        tokio::task::spawn_blocking(move || repo.upsert_sync(&ctx, &policy))
            .await
            .map_err(|e| StoreError::Backend(format!("执行导入策略任务失败：{e}")))?
    }

    /// 导入策略包（JSON 字符串），解析并委托给 `import_policy`。
    pub async fn import(
        &self,
        ctx: &ExecutionContext,
        raw_json: &str,
        known_plugins: &[&str],
    ) -> Result<SelectionPolicyRecord, StoreError> {
        let policy: SelectionPolicy = serde_json::from_str(raw_json)
            .map_err(|e| StoreError::Serialization(format!("策略 JSON 解析失败：{e}")))?;
        self.import_policy(ctx, policy, known_plugins).await
    }
}

#[cfg(test)]
#[path = "tests_selection_policy_service.rs"]
mod tests_selection_policy_service;
