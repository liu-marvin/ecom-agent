//! 选品强类型持久化适配器层：实现 `selection-core` 仓储端口与 ANSI SQL 编号迁移。

mod connection;
pub mod migrator;
pub mod policy_repo;
pub mod rejection_repo;

pub use migrator::{apply_migrations, Migration, ALL_MIGRATIONS};
pub use policy_repo::SqliteSelectionPolicyRepository;
pub use rejection_repo::{FunnelSnapshot, SqliteSelectionRejectionRepository, TaskRejectionStats};
