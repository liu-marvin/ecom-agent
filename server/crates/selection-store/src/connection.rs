//! crate 内部共享的 SQLite 连接句柄：区分自有 `Arc` 与借用静态连接。
//!
//! 禁止用 `transmute` 伪造 `Arc<Mutex<Connection>>`——内存布局不兼容会导致越界读内存（SIGSEGV）。

use std::sync::{Arc, Mutex, MutexGuard};

use rusqlite::Connection;
use selection_core::StoreError;

pub(crate) enum ConnHandle {
    Owned(Arc<Mutex<Connection>>),
    Static(&'static Mutex<Connection>),
}

impl ConnHandle {
    pub(crate) fn lock(&self) -> Result<MutexGuard<'_, Connection>, StoreError> {
        match self {
            Self::Owned(conn) => conn
                .lock()
                .map_err(|e| StoreError::Backend(format!("获取选品库锁失败：{e}"))),
            Self::Static(conn) => conn
                .lock()
                .map_err(|e| StoreError::Backend(format!("获取选品库锁失败：{e}"))),
        }
    }
}
