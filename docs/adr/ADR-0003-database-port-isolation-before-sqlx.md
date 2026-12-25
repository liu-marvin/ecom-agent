# ADR-0003：数据库端口隔离先行与向 PostgreSQL 无损切换路线

- **状态**：已采纳（Accepted）
- **日期**：2026-12-16
- **关联蓝图**：[系统演进架构蓝图-DDD与平台化演进指南.md](../系统演进架构蓝图-DDD与平台化演进指南.md#L323-L350)

## 背景与问题
1. 存量代码深度绑定 `rusqlite 0.31 (bundled)` 与全局单例 `OnceLock<Mutex<Connection>>`，包含 50+ 处 SQLite 专属方言（`INSERT OR REPLACE`、`datetime('now', 'localtime')`、`PRAGMA table_info`），且 `ProductRepository` Trait 无 `&self` 并接受裸 `where_sql: String`，无法切换至 PostgreSQL/MySQL。
2. 若在现阶段同一 Rust 进程内同时引入 `sqlx-sqlite` 与 `rusqlite(bundled)`，会导致 `libsqlite3-sys` native links 冲突与双连接池写锁竞争；若立刻全仓剥离 `rusqlite`，又会中断当前选品优化业务交付。

## 决策
分两阶段无损演进（**契约彻底解耦 + 单引擎零冲突**）：
1. **第一阶段（当前）**：在 `crates/selection-core` 定义带 `&self` 的强类型 Repository Trait（入参只接受强类型 `Filter` / `PageRequest`，返回值禁止 `serde_json::Value`，错误必须显式返回 `Result`）。底层实现 `crates/selection-store` 暂基于 `rusqlite` 承载，但**严守 ANSI SQL 子集**（`ON CONFLICT ... DO UPDATE`、UTC RFC3339 时间、Decimal 规范串、`*_json` 载荷列、编号 SQL Migration 目录 `server/migrations/`），且所有新表强制包含 `tenant_id` 与 `workspace_id`。
2. **第二阶段（启动云端商业化时）**：为 `crates/selection-store` 增加 `postgres` feature（引入 `sqlx::PgPool`）与对应 `migrations/postgres/`，在 Composition Root 根据 `DATABASE_URL` 切换驱动，领域层与应用层零行改动。

## 后果与约束
- **正向后果**：既避免了当下双 SQLite C 依赖链接冲突和全仓大改工期，又保证每一张新表、每一个新仓储接口从第一天起即具备无损切向 PostgreSQL 的能力。
- **约束**：新业务表严禁继续写入 `server/src/db/mod.rs` 的巨型 `SCHEMA` 字符串。

## 校验方式
- `cargo test --test arch_guard` 扫描 `crates/selection-store` 与 `server/migrations/`，禁止出现 `INSERT OR REPLACE`、`INSERT OR IGNORE`、`localtime`、`where_sql`、`db::db()` 全局单例调用。
