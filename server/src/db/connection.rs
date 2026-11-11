//! SQLite 连接、数据目录与测试生命周期。

use rusqlite::Connection;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

use super::{ensure_columns, SCHEMA};

static DB: OnceLock<Mutex<Connection>> = OnceLock::new();

pub fn data_dir() -> PathBuf {
    // 数据目录优先级：DATA_DIR 环境变量 > 当前工作目录下的 data/
    let dir = if let Ok(env_dir) = std::env::var("DATA_DIR") {
        PathBuf::from(env_dir)
    } else {
        PathBuf::from("data")
    };
    let _ = std::fs::create_dir_all(&dir);
    dir
}

pub fn db() -> &'static Mutex<Connection> {
    DB.get_or_init(|| {
        let path = data_dir().join("app.db");
        let conn = Connection::open(&path).expect("open sqlite");
        conn.execute_batch(SCHEMA).expect("init schema");
        ensure_columns(&conn);
        Mutex::new(conn)
    })
}

/// 测试专用：重置数据库连接到当前 DATA_DIR 指向的数据库。
/// 由于 DB 是 OnceLock，本函数会替换内部 Connection，保证测试使用独立数据库。
/// 注意：调用方应先设置 DATA_DIR 环境变量到临时目录，避免删除生产数据库。
pub fn reset_for_test() {
    let path = data_dir().join("app.db");
    let _ = std::fs::remove_file(&path);
    let conn = Connection::open(&path).expect("open sqlite");
    conn.execute_batch(SCHEMA).expect("init schema");
    ensure_columns(&conn);
    if let Some(db_mutex) = DB.get() {
        let mut guard = db_mutex.lock().unwrap();
        *guard = conn;
    } else {
        let _ = DB.set(Mutex::new(conn));
    }
}
