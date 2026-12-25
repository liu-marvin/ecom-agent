//! 选品策略包强类型 SQLite 仓储实现（无全局单例、强制租户过滤、ANSI 兼容 SQL）。

use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard};

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use platform_spi::ExecutionContext;
use rusqlite::{params, Connection, OptionalExtension, Row};
use selection_core::{
    PolicyFilter, SelectionPolicy, SelectionPolicyRecord, SelectionPolicyRepository, StoreError,
};

use crate::connection::ConnHandle;
use crate::migrator::{apply_migrations, ALL_MIGRATIONS};

/// `SelectionPolicyRepository` 的 SQLite 适配器（显式注入连接，可与未来 PostgreSQL 实现无损互换）。
pub struct SqliteSelectionPolicyRepository {
    conn: ConnHandle,
}

impl SqliteSelectionPolicyRepository {
    /// 基于外部管理的共享连接构造仓储实例。
    #[must_use]
    pub const fn from_connection(conn: Arc<Mutex<Connection>>) -> Self {
        Self {
            conn: ConnHandle::Owned(conn),
        }
    }

    /// 基于静态全局连接构造仓储实例（单机桌面版专用）。
    /// 直接借用静态连接，不创建新的 `Arc`，避免不安全的 `transmute`。
    #[must_use]
    pub const fn from_static_connection(conn: &'static Mutex<Connection>) -> Self {
        Self {
            conn: ConnHandle::Static(conn),
        }
    }

    /// 打开指定路径的 SQLite 数据库并幂等执行全部编号迁移。
    pub fn open_path(path: &Path) -> Result<Self, StoreError> {
        let conn = Connection::open(path)
            .map_err(|e| StoreError::Backend(format!("打开策略数据库失败：{e}")))?;
        apply_migrations(&conn, ALL_MIGRATIONS)?;
        Ok(Self {
            conn: ConnHandle::Owned(Arc::new(Mutex::new(conn))),
        })
    }

    /// 幂等写入官方内置策略模板（同步版本，供宿主在 `spawn_blocking` 中调用）。
    pub fn seed_builtins_sync(
        &self,
        ctx: &ExecutionContext,
        builtins: &[SelectionPolicy],
    ) -> Result<usize, StoreError> {
        let mut changed = 0usize;
        for policy in builtins {
            policy
                .validate()
                .map_err(|e| StoreError::Serialization(e.to_string()))?;
            let existing = self.get_by_id_sync(ctx, &policy.policy_id)?;
            let needs_write = match existing {
                None => true,
                Some(rec) => !rec.policy.builtin || &rec.policy != policy,
            };
            if needs_write {
                let mut normalized = policy.clone();
                normalized.builtin = true;
                self.upsert_internal(ctx, &normalized, true)?;
                changed += 1;
            }
        }
        Ok(changed)
    }

    /// 幂等写入官方内置策略模板（仅当不存在或内容变更时更新，返回本次写入数量）。
    pub async fn seed_builtins(
        &self,
        ctx: &ExecutionContext,
        builtins: &[SelectionPolicy],
    ) -> Result<usize, StoreError> {
        self.seed_builtins_sync(ctx, builtins)
    }

    /// 按租户与过滤条件查询策略列表（同步版本）。
    pub fn list_sync(
        &self,
        ctx: &ExecutionContext,
        filter: &PolicyFilter,
    ) -> Result<Vec<SelectionPolicyRecord>, StoreError> {
        let conn = self.lock_conn()?;
        let platform_str = filter.platform.as_ref().map(|p| p.as_str().to_string());
        let include_builtin = filter.include_builtin;
        let sql = "SELECT tenant_id, workspace_id, policy_json, created_by, created_at, updated_at
                   FROM selection_policies
                   WHERE tenant_id = ?1 AND workspace_id = ?2
                     AND (?3 IS NULL OR platform = ?3)
                     AND (?4 = 1 OR is_builtin = 0)
                   ORDER BY is_builtin DESC, updated_at DESC";
        let mut stmt = conn
            .prepare(sql)
            .map_err(|e| StoreError::Backend(format!("准备查询策略失败：{e}")))?;
        let rows = stmt
            .query_map(
                params![
                    ctx.tenant_id,
                    ctx.workspace_id,
                    platform_str,
                    i64::from(include_builtin)
                ],
                row_to_record,
            )
            .map_err(|e| StoreError::Backend(format!("查询策略失败：{e}")))?;

        let mut records = Vec::new();
        for item in rows {
            records.push(item.map_err(|e| StoreError::Serialization(e.to_string()))?);
        }
        Ok(records)
    }

    /// 按租户与 ID 读取单条策略（同步版本）。
    pub fn get_by_id_sync(
        &self,
        ctx: &ExecutionContext,
        policy_id: &str,
    ) -> Result<Option<SelectionPolicyRecord>, StoreError> {
        let conn = self.lock_conn()?;
        conn.query_row(
            "SELECT tenant_id, workspace_id, policy_json, created_by, created_at, updated_at
             FROM selection_policies
             WHERE id = ?1 AND tenant_id = ?2 AND workspace_id = ?3",
            params![policy_id, ctx.tenant_id, ctx.workspace_id],
            row_to_record,
        )
        .optional()
        .map_err(|e| StoreError::Backend(format!("按 ID 读取策略失败：{e}")))
    }

    /// 创建或更新用户自定义策略（同步版本，禁止伪造 `builtin`）。
    pub fn upsert_sync(
        &self,
        ctx: &ExecutionContext,
        policy: &SelectionPolicy,
    ) -> Result<SelectionPolicyRecord, StoreError> {
        if policy.builtin {
            return Err(StoreError::Conflict(
                "用户策略不得伪造 builtin 标记，请将其设为 false".to_string(),
            ));
        }
        self.upsert_internal(ctx, policy, false)
    }

    /// 删除用户自定义策略（同步版本，拦截内置策略删除）。
    pub fn delete_custom_sync(
        &self,
        ctx: &ExecutionContext,
        policy_id: &str,
    ) -> Result<(), StoreError> {
        let conn = self.lock_conn()?;
        let is_builtin: Option<i64> = conn
            .query_row(
                "SELECT is_builtin FROM selection_policies
                 WHERE id = ?1 AND tenant_id = ?2 AND workspace_id = ?3",
                params![policy_id, ctx.tenant_id, ctx.workspace_id],
                |row| row.get(0),
            )
            .optional()
            .map_err(|e| StoreError::Backend(format!("检查策略归属失败：{e}")))?;
        match is_builtin {
            None => return Err(StoreError::NotFound(policy_id.to_string())),
            Some(1) => {
                return Err(StoreError::Conflict(format!(
                    "官方预置策略 {policy_id} 禁止删除"
                )));
            }
            Some(_) => {}
        }
        conn.execute(
            "DELETE FROM selection_policies WHERE id = ?1 AND tenant_id = ?2 AND workspace_id = ?3",
            params![policy_id, ctx.tenant_id, ctx.workspace_id],
        )
        .map_err(|e| StoreError::Backend(format!("删除策略失败：{e}")))?;
        Ok(())
    }

    fn lock_conn(&self) -> Result<MutexGuard<'_, Connection>, StoreError> {
        self.conn.lock()
    }

    fn upsert_internal(
        &self,
        ctx: &ExecutionContext,
        policy: &SelectionPolicy,
        allow_builtin_write: bool,
    ) -> Result<SelectionPolicyRecord, StoreError> {
        policy
            .validate()
            .map_err(|e| StoreError::Serialization(e.to_string()))?;
        let policy_json = policy
            .to_json_pretty()
            .map_err(|e| StoreError::Serialization(e.to_string()))?;
        let conn = self.lock_conn()?;
        let existing = query_existing_meta(&conn, &policy.policy_id)?;
        let now_str = Utc::now().to_rfc3339();
        let (created_by, created_at) = resolve_upsert_guard(
            ctx,
            policy,
            allow_builtin_write,
            existing.as_ref(),
            &now_str,
        )?;
        exec_upsert(
            &conn,
            ctx,
            policy,
            &policy_json,
            &created_by,
            &created_at,
            &now_str,
        )?;
        Ok(SelectionPolicyRecord {
            tenant_id: ctx.tenant_id.clone(),
            workspace_id: ctx.workspace_id.clone(),
            policy: policy.clone(),
            created_by,
            created_at: parse_rfc3339(&created_at)?,
            updated_at: parse_rfc3339(&now_str)?,
        })
    }
}

struct ExistingMeta {
    tenant_id: String,
    workspace_id: String,
    is_builtin: i64,
    created_by: String,
    created_at: String,
}

fn query_existing_meta(
    conn: &Connection,
    policy_id: &str,
) -> Result<Option<ExistingMeta>, StoreError> {
    conn.query_row(
        "SELECT tenant_id, workspace_id, is_builtin, created_by, created_at FROM selection_policies WHERE id = ?1",
        [policy_id],
        |row| {
            Ok(ExistingMeta {
                tenant_id: row.get(0)?,
                workspace_id: row.get(1)?,
                is_builtin: row.get(2)?,
                created_by: row.get(3)?,
                created_at: row.get(4)?,
            })
        },
    )
    .optional()
    .map_err(|e| StoreError::Backend(format!("查询已有策略失败：{e}")))
}

fn resolve_upsert_guard(
    ctx: &ExecutionContext,
    policy: &SelectionPolicy,
    allow_builtin_write: bool,
    existing: Option<&ExistingMeta>,
    now_str: &str,
) -> Result<(String, String), StoreError> {
    let Some(meta) = existing else {
        return Ok((ctx.user_id.clone(), now_str.to_string()));
    };
    if meta.tenant_id != ctx.tenant_id || meta.workspace_id != ctx.workspace_id {
        return Err(StoreError::Conflict(format!(
            "策略 {} 已被其他租户占用",
            policy.policy_id
        )));
    }
    if meta.is_builtin == 1 && !allow_builtin_write {
        return Err(StoreError::Conflict(format!(
            "官方预置策略 {} 禁止直接修改，请先克隆自定义副本",
            policy.policy_id
        )));
    }
    Ok((meta.created_by.clone(), meta.created_at.clone()))
}

fn exec_upsert(
    conn: &Connection,
    ctx: &ExecutionContext,
    policy: &SelectionPolicy,
    policy_json: &str,
    created_by: &str,
    created_at: &str,
    updated_at: &str,
) -> Result<(), StoreError> {
    let builtin_flag: i64 = i64::from(policy.builtin);
    conn.execute(
        "INSERT INTO selection_policies (
            id, tenant_id, workspace_id, platform, name, description,
            schema_version, is_builtin, policy_json, created_by, created_at, updated_at
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)
         ON CONFLICT(id) DO UPDATE SET
            platform = excluded.platform,
            name = excluded.name,
            description = excluded.description,
            schema_version = excluded.schema_version,
            is_builtin = excluded.is_builtin,
            policy_json = excluded.policy_json,
            updated_at = excluded.updated_at",
        params![
            policy.policy_id,
            ctx.tenant_id,
            ctx.workspace_id,
            policy.platform.as_str(),
            policy.name,
            policy.description,
            policy.schema_version,
            builtin_flag,
            policy_json,
            created_by,
            created_at,
            updated_at,
        ],
    )
    .map_err(|e| StoreError::Backend(format!("写入策略失败：{e}")))?;
    Ok(())
}

fn parse_rfc3339(raw: &str) -> Result<DateTime<Utc>, StoreError> {
    DateTime::parse_from_rfc3339(raw)
        .map(|dt| dt.with_timezone(&Utc))
        .map_err(|e| StoreError::Serialization(format!("无效时间戳 '{raw}'：{e}")))
}

fn row_to_record(row: &Row<'_>) -> Result<SelectionPolicyRecord, rusqlite::Error> {
    let tenant_id: String = row.get(0)?;
    let workspace_id: String = row.get(1)?;
    let policy_json: String = row.get(2)?;
    let created_by: String = row.get(3)?;
    let created_at_raw: String = row.get(4)?;
    let updated_at_raw: String = row.get(5)?;

    let policy = SelectionPolicy::from_json_str(&policy_json).map_err(|e| {
        rusqlite::Error::FromSqlConversionFailure(2, rusqlite::types::Type::Text, Box::new(e))
    })?;
    let created_at = parse_rfc3339(&created_at_raw).map_err(|e| {
        rusqlite::Error::FromSqlConversionFailure(4, rusqlite::types::Type::Text, Box::new(e))
    })?;
    let updated_at = parse_rfc3339(&updated_at_raw).map_err(|e| {
        rusqlite::Error::FromSqlConversionFailure(5, rusqlite::types::Type::Text, Box::new(e))
    })?;

    Ok(SelectionPolicyRecord {
        tenant_id,
        workspace_id,
        policy,
        created_by,
        created_at,
        updated_at,
    })
}

#[async_trait]
impl SelectionPolicyRepository for SqliteSelectionPolicyRepository {
    async fn list(
        &self,
        ctx: &ExecutionContext,
        filter: &PolicyFilter,
    ) -> Result<Vec<SelectionPolicyRecord>, StoreError> {
        self.list_sync(ctx, filter)
    }

    async fn get_by_id(
        &self,
        ctx: &ExecutionContext,
        policy_id: &str,
    ) -> Result<Option<SelectionPolicyRecord>, StoreError> {
        self.get_by_id_sync(ctx, policy_id)
    }

    async fn upsert(
        &self,
        ctx: &ExecutionContext,
        policy: &SelectionPolicy,
    ) -> Result<SelectionPolicyRecord, StoreError> {
        self.upsert_sync(ctx, policy)
    }

    async fn delete_custom(
        &self,
        ctx: &ExecutionContext,
        policy_id: &str,
    ) -> Result<(), StoreError> {
        self.delete_custom_sync(ctx, policy_id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use platform_spi::PlatformId;
    use std::future::Future;
    use std::pin::Pin;
    use std::task::{Context, Poll, RawWaker, RawWakerVTable, Waker};

    fn noop_waker() -> Waker {
        const VTABLE: RawWakerVTable =
            RawWakerVTable::new(|p| RawWaker::new(p, &VTABLE), |_| {}, |_| {}, |_| {});
        // SAFETY: 空唤醒器不解引用空指针，且仅用于无实际挂起点的同步 SQLite future。
        unsafe { Waker::from_raw(RawWaker::new(std::ptr::null(), &VTABLE)) }
    }

    fn block_on<F: Future>(fut: F) -> F::Output {
        let waker = noop_waker();
        let mut cx = Context::from_waker(&waker);
        let mut pinned = Box::pin(fut);
        loop {
            if let Poll::Ready(res) = Pin::as_mut(&mut pinned).poll(&mut cx) {
                return res;
            }
        }
    }

    fn setup_repo() -> SqliteSelectionPolicyRepository {
        let conn = Connection::open_in_memory().expect("in-memory sqlite");
        apply_migrations(&conn, ALL_MIGRATIONS).expect("migrations");
        SqliteSelectionPolicyRepository::from_connection(Arc::new(Mutex::new(conn)))
    }

    fn make_policy(id: &str, builtin: bool) -> SelectionPolicy {
        let raw = format!(
            r#"{{
              "schema_version": "1.0",
              "policy_id": "{id}",
              "name": "策略-{id}",
              "platform": "ozon",
              "builtin": {builtin},
              "pricing_basis_chain": ["deal_price", "cross_border_p25", "listing_price"],
              "gates": [
                {{ "id": "min_sales", "stage": "pre_source", "enabled": true, "metric": "demand.monthly_sales", "op": "gte", "value": {{ "type": "int", "value": 20 }}, "reject_code": "low_monthly_sales", "reason_template": "销量低" }}
              ],
              "scoring": {{
                "plugin": "blue_ocean_v1",
                "missing_data_neutral_score": 50,
                "grade_thresholds": {{ "s": 80, "a": 65, "b": 50 }},
                "dimensions": [ {{ "key": "demand", "weight": 25, "enabled": true }} ]
              }}
            }}"#
        );
        SelectionPolicy::from_json_str(&raw).expect("valid policy fixture")
    }

    #[test]
    fn test_seed_builtins_crud_and_tenant_isolation() {
        let repo = setup_repo();
        let local_ctx = ExecutionContext::local_default();
        let other_ctx = ExecutionContext::new("tenant-b", "ws-1", "alice");

        let builtins = vec![
            make_policy("builtin-1", true),
            make_policy("builtin-2", true),
        ];
        let seeded_first = block_on(repo.seed_builtins(&local_ctx, &builtins)).expect("seed 1");
        assert_eq!(seeded_first, 2);
        let seeded_second = block_on(repo.seed_builtins(&local_ctx, &builtins)).expect("seed 2");
        assert_eq!(seeded_second, 0);

        // 禁止直接修改或删除 builtin
        assert!(matches!(
            block_on(repo.delete_custom(&local_ctx, "builtin-1")),
            Err(StoreError::Conflict(_))
        ));
        let mut fake_override = make_policy("builtin-1", false);
        fake_override.name = "篡改名称".to_string();
        assert!(matches!(
            block_on(repo.upsert(&local_ctx, &fake_override)),
            Err(StoreError::Conflict(_))
        ));

        // 自定义策略 CRUD
        let mut custom = make_policy("custom-user-1", false);
        block_on(repo.upsert(&local_ctx, &custom)).expect("insert custom");
        custom.description = "更新说明".to_string();
        block_on(repo.upsert(&local_ctx, &custom)).expect("update custom");

        let only_custom = block_on(repo.list(
            &local_ctx,
            &PolicyFilter {
                platform: Some(PlatformId::Ozon),
                include_builtin: false,
            },
        ))
        .expect("list custom");
        assert_eq!(only_custom.len(), 1);
        assert_eq!(only_custom[0].policy.description, "更新说明");

        // 租户 B 看不到 local 的策略
        let tenant_b_list = block_on(repo.list(
            &other_ctx,
            &PolicyFilter {
                platform: None,
                include_builtin: true,
            },
        ))
        .expect("list tenant b");
        assert!(tenant_b_list.is_empty());

        block_on(repo.delete_custom(&local_ctx, "custom-user-1")).expect("delete custom");
        assert!(block_on(repo.get_by_id(&local_ctx, "custom-user-1"))
            .expect("get after delete")
            .is_none());
    }
}
