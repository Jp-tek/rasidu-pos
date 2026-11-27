//! Owner: agent S1. Database handle, migrations, and shared helpers.
use rasidu_api::{ApiError, ApiResult};
use rusqlite::Connection;
use std::path::Path;
use std::sync::Mutex;

pub struct Db {
    conn: Mutex<Connection>,
}

pub fn internal<E: std::fmt::Display>(e: E) -> ApiError {
    ApiError::Internal(e.to_string())
}

impl Db {
    pub fn open(path: &Path) -> ApiResult<Self> {
        Self::init(Connection::open(path).map_err(internal)?)
    }
    pub fn open_in_memory() -> ApiResult<Self> {
        Self::init(Connection::open_in_memory().map_err(internal)?)
    }
    fn init(conn: Connection) -> ApiResult<Self> {
        conn.execute_batch("PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL; PRAGMA foreign_keys=ON; PRAGMA busy_timeout=5000;")
            .map_err(internal)?;
        Ok(Self { conn: Mutex::new(conn) })
    }
    /// Runs `f` with the connection.
    pub fn with_conn<T>(&self, f: impl FnOnce(&mut Connection) -> ApiResult<T>) -> ApiResult<T> {
        let mut guard = self.conn.lock().map_err(internal)?;
        f(&mut guard)
    }
    /// Runs `f` in one transaction. Commits on `Ok`, rolls back on `Err`.
    pub fn with_tx<T>(&self, f: impl FnOnce(&rusqlite::Transaction) -> ApiResult<T>) -> ApiResult<T> {
        let mut guard = self.conn.lock().map_err(internal)?;
        let tx = guard.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate).map_err(internal)?;
        let out = f(&tx)?;
        tx.commit().map_err(internal)?;
        Ok(out)
    }
}
