//! MySQL and MariaDB adapter (`mysql` crate, rustls TLS).

use super::{max_seq, table, RemoteAdapter, RemoteError, RemoteResult, META_TABLE};
use crate::change::{Change, Op};
use mysql::prelude::Queryable;
use std::sync::Mutex;

pub struct MyAdapter {
    conn: Mutex<mysql::Conn>,
    device_id: String,
}

fn err(e: mysql::Error) -> RemoteError {
    match e {
        mysql::Error::IoError(_) | mysql::Error::DriverError(_) => {
            RemoteError::Transient(e.to_string())
        }
        mysql::Error::MySqlError(_) => RemoteError::Permanent(e.to_string()),
        other => RemoteError::classify(other.to_string()),
    }
}

impl MyAdapter {
    pub fn connect(url: &str, device_id: &str) -> RemoteResult<MyAdapter> {
        let opts =
            mysql::Opts::from_url(url).map_err(|e| RemoteError::Permanent(format!("URL: {e}")))?;
        let conn = mysql::Conn::new(opts).map_err(|e| RemoteError::Transient(e.to_string()))?;
        Ok(MyAdapter {
            conn: Mutex::new(conn),
            device_id: device_id.to_string(),
        })
    }

    fn conn(&self) -> RemoteResult<std::sync::MutexGuard<'_, mysql::Conn>> {
        self.conn
            .lock()
            .map_err(|_| RemoteError::Permanent("lock poisoned".into()))
    }
}

impl RemoteAdapter for MyAdapter {
    fn test(&self) -> RemoteResult<String> {
        let v: Option<String> = self.conn()?.query_first("SELECT VERSION()").map_err(err)?;
        Ok(v.unwrap_or_default())
    }

    fn ensure_entity(&self, entity: &str) -> RemoteResult<()> {
        let t = table(entity)?;
        let mut conn = self.conn()?;
        conn.query_drop(format!(
            "CREATE TABLE IF NOT EXISTS `{t}` (id VARCHAR(191) NOT NULL PRIMARY KEY, data JSON NOT NULL, \
             updated_at VARCHAR(64) NOT NULL, is_deleted TINYINT(1) NOT NULL DEFAULT 0, source_seq BIGINT NOT NULL)"
        ))
        .map_err(err)?;
        conn.query_drop(format!(
            "CREATE TABLE IF NOT EXISTS `{META_TABLE}` (device_id VARCHAR(191) NOT NULL PRIMARY KEY, \
             last_seq BIGINT NOT NULL, updated_at VARCHAR(64) NOT NULL)"
        ))
        .map_err(err)
    }

    fn apply_batch(&self, changes: &[Change]) -> RemoteResult<()> {
        let mut conn = self.conn()?;
        let mut tx = conn
            .start_transaction(mysql::TxOpts::default())
            .map_err(err)?;
        for c in changes {
            let t = table(&c.entity)?;
            // MySQL evaluates the SET list from left to right. `source_seq` is last,
            // so each IF() compares with the old value.
            let (deleted, data_set) = match c.op {
                Op::Upsert => (
                    0,
                    "data = IF(source_seq <= VALUES(source_seq), VALUES(data), data),",
                ),
                Op::Delete => (1, ""),
            };
            let sql = format!(
                "INSERT INTO `{t}` (id, data, updated_at, is_deleted, source_seq) VALUES (?, ?, ?, {deleted}, ?) \
                 ON DUPLICATE KEY UPDATE {data_set} \
                 updated_at = IF(source_seq <= VALUES(source_seq), VALUES(updated_at), updated_at), \
                 is_deleted = IF(source_seq <= VALUES(source_seq), VALUES(is_deleted), is_deleted), \
                 source_seq = GREATEST(source_seq, VALUES(source_seq))"
            );
            tx.exec_drop(
                sql,
                (
                    c.row_id.as_str(),
                    c.payload.to_string(),
                    c.at.as_str(),
                    c.seq,
                ),
            )
            .map_err(err)?;
        }
        tx.exec_drop(
            format!(
                "INSERT INTO `{META_TABLE}` (device_id, last_seq, updated_at) VALUES (?, ?, ?) ON DUPLICATE KEY UPDATE \
                 last_seq = GREATEST(last_seq, VALUES(last_seq)), updated_at = VALUES(updated_at)"
            ),
            (self.device_id.as_str(), max_seq(changes), crate::now_rfc3339()),
        )
        .map_err(err)?;
        tx.commit().map_err(err)
    }
}
