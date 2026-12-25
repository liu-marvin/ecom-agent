//! SQLite 连接、数据目录与测试生命周期。

use rusqlite::Connection;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

use super::{ensure_columns, SCHEMA};

static DB: OnceLock<Mutex<Connection>> = OnceLock::new();

/// 串行化 `db()` 首次初始化与 `reset_for_test()` 对 app.db 的删除/重建。
/// 二者都读取全局 `DATA_DIR` 并操作同一路径的文件；测试并行时若不互斥，
/// 一边删库一边建库会触发 SQLITE_IOERR（disk I/O error）。
/// 锁仅在这些低频路径持有，不包围正常查询，故对生产无实质开销。
static DB_INIT_LOCK: Mutex<()> = Mutex::new(());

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
    // 仅在首次初始化（get_or_init 的闭包）时持锁，避免与 reset_for_test 竞态；
    // get_or_init 内部只会执行一次闭包，重复调用不会重复加锁竞争。
    let _init_guard = DB_INIT_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    DB.get_or_init(|| {
        let path = data_dir().join("app.db");
        let conn = Connection::open(&path).expect("open sqlite");
        conn.execute_batch(SCHEMA).expect("init schema");
        ensure_columns(&conn);
        if let Err(e) = selection_store::apply_migrations(&conn, selection_store::ALL_MIGRATIONS) {
            log::error!("[db] 执行 selection-store 编号迁移失败: {}", e);
        }
        Mutex::new(conn)
    })
}

/// 测试专用：重置数据库连接到当前 DATA_DIR 指向的数据库。
/// 由于 DB 是 OnceLock，本函数会替换内部 Connection，保证测试使用独立数据库。
/// 注意：调用方应先设置 DATA_DIR 环境变量到临时目录，避免删除生产数据库。
pub fn reset_for_test() {
    // 与 db() 首次初始化互斥：二者都删除/重建同一 app.db。
    let _init_guard = DB_INIT_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let path = data_dir().join("app.db");
    let _ = std::fs::remove_file(&path);
    let conn = Connection::open(&path).expect("open sqlite");
    conn.execute_batch(SCHEMA).expect("init schema");
    ensure_columns(&conn);
    if let Err(e) = selection_store::apply_migrations(&conn, selection_store::ALL_MIGRATIONS) {
        log::error!("[db] 执行 selection-store 编号迁移失败: {}", e);
    }
    if let Some(db_mutex) = DB.get() {
        let mut guard = db_mutex.lock().unwrap();
        *guard = conn;
    } else {
        let _ = DB.set(Mutex::new(conn));
    }
}
