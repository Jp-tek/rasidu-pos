//! rasidu-sync: pushes local changes to a hosted database.
//!
//! - The POS works on the local SQLite file. Sync never blocks a sale.
//! - The engine reads `change_log` from the data file in read-only mode.
//! - The engine keeps its own state in a separate SQLite file (`sync_db`).
//! - The engine sends data only when the user gave consent and enabled the connection.
//!
//! See `docs/SYNC.md` for the design.

pub mod adapters;
pub mod change;
pub mod schedule;
pub mod secrets;
pub mod url;

use adapters::{RemoteAdapter, RemoteError};
use change::{Change, Op};
use chrono::{DateTime, SecondsFormat, Utc};
use rasidu_api::{ApiError, ApiResult, Id, SyncConnection, SyncControl, SyncDbKind, SyncReport};
use rusqlite::{params, Connection, OpenFlags, OptionalExtension};
use secrets::{KeyringStore, MemoryStore, SecretStore};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

/// The number of change rows in one batch.
pub const BATCH_SIZE: i64 = 500;
/// The scheduler checks the connections at this interval.
pub const TICK: Duration = Duration::from_secs(30);

/// Makes an adapter for a connection: (kind, url, device id).
pub type AdapterFactory = Box<
    dyn Fn(SyncDbKind, &str, &str) -> Result<Box<dyn RemoteAdapter>, RemoteError> + Send + Sync,
>;

/// Options for `SyncEngine::open_with`. Tests use them to replace the keychain,
/// the drivers, and the retry delays.
pub struct EngineOptions {
    pub secrets: Box<dyn SecretStore>,
    pub factory: AdapterFactory,
    /// The delays between retries after a network error.
    pub retry_delays: Vec<Duration>,
}

impl Default for EngineOptions {
    fn default() -> Self {
        EngineOptions {
            secrets: Box::new(KeyringStore),
            factory: Box::new(|kind, url, device| {
                adapters::connect(kind, url, device).map_err(|(e, transient)| {
                    let m = match e {
                        ApiError::Validation(m) => m,
                        other => other.to_string(),
                    };
                    if transient {
                        RemoteError::Transient(m)
                    } else {
                        RemoteError::Permanent(m)
                    }
                })
            }),
            retry_delays: vec![
                Duration::from_secs(2),
                Duration::from_secs(10),
                Duration::from_secs(30),
            ],
        }
    }
}

/// Returns the present time as RFC 3339 UTC.
pub fn now_rfc3339() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true)
}

fn internal(e: impl std::fmt::Display) -> ApiError {
    ApiError::Internal(e.to_string())
}

fn parse_time(s: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(s)
        .ok()
        .map(|d| d.with_timezone(&Utc))
}

fn kind_text(k: SyncDbKind) -> &'static str {
    match k {
        SyncDbKind::Postgres => "postgres",
        SyncDbKind::MySql => "mysql",
        SyncDbKind::MongoDb => "mongodb",
        SyncDbKind::SqlServer => "sqlserver",
    }
}

fn kind_from(s: &str) -> SyncDbKind {
    match s {
        "mysql" => SyncDbKind::MySql,
        "mongodb" => SyncDbKind::MongoDb,
        "sqlserver" => SyncDbKind::SqlServer,
        _ => SyncDbKind::Postgres,
    }
}

const STATE_SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS meta(key TEXT PRIMARY KEY, value TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS connections(
  id TEXT PRIMARY KEY,
  name TEXT NOT NULL,
  kind TEXT NOT NULL,
  masked_url TEXT NOT NULL,
  schedule TEXT NOT NULL,
  has_consent INTEGER NOT NULL,
  is_enabled INTEGER NOT NULL,
  last_seq INTEGER NOT NULL DEFAULT 0,
  last_sync_at TEXT,
  last_attempt_at TEXT,
  last_failed INTEGER NOT NULL DEFAULT 0,
  last_status TEXT NOT NULL DEFAULT '',
  secret_in_memory INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE IF NOT EXISTS runs(
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  connection_id TEXT NOT NULL,
  started_at TEXT NOT NULL,
  finished_at TEXT NOT NULL,
  pushed INTEGER NOT NULL,
  is_ok INTEGER NOT NULL,
  message TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS runs_by_connection ON runs(connection_id, id);
";

/// The fallback text when the OS keychain is not available.
pub const MEMORY_FALLBACK_NOTE: &str =
    "The OS keychain is not available. The URL is kept in memory only. Enter it again after a restart.";

struct Inner {
    data_db: PathBuf,
    state: Mutex<Connection>,
    secrets: Box<dyn SecretStore>,
    fallback: MemoryStore,
    factory: AdapterFactory,
    retry_delays: Vec<Duration>,
    device_id: String,
    run_lock: Mutex<()>,
    stop: AtomicBool,
    wake: (Mutex<bool>, Condvar),
}

/// The sync engine. It implements `SyncControl`.
pub struct SyncEngine {
    inner: Arc<Inner>,
    thread: Mutex<Option<JoinHandle<()>>>,
}

struct Row {
    conn: SyncConnection,
    last_seq: i64,
    last_attempt_at: Option<String>,
    last_failed: bool,
}

impl SyncEngine {
    /// Opens the engine. `data_db` is the store file. `sync_db` is the state file of this crate.
    pub fn open(data_db: &Path, sync_db: &Path) -> ApiResult<SyncEngine> {
        SyncEngine::open_with(data_db, sync_db, EngineOptions::default())
    }

    /// Opens the engine with custom options.
    pub fn open_with(
        data_db: &Path,
        sync_db: &Path,
        options: EngineOptions,
    ) -> ApiResult<SyncEngine> {
        let state = Connection::open(sync_db).map_err(internal)?;
        state
            .pragma_update(None, "journal_mode", "WAL")
            .map_err(internal)?;
        state
            .busy_timeout(Duration::from_secs(5))
            .map_err(internal)?;
        state.execute_batch(STATE_SCHEMA).map_err(internal)?;
        let device_id: Option<String> = state
            .query_row("SELECT value FROM meta WHERE key = 'device_id'", [], |r| {
                r.get(0)
            })
            .optional()
            .map_err(internal)?;
        let device_id = match device_id {
            Some(d) => d,
            None => {
                let d = uuid::Uuid::new_v4().to_string();
                state
                    .execute(
                        "INSERT INTO meta(key, value) VALUES ('device_id', ?1)",
                        params![d],
                    )
                    .map_err(internal)?;
                d
            }
        };
        Ok(SyncEngine {
            inner: Arc::new(Inner {
                data_db: data_db.to_path_buf(),
                state: Mutex::new(state),
                secrets: options.secrets,
                fallback: MemoryStore::default(),
                factory: options.factory,
                retry_delays: options.retry_delays,
                device_id,
                run_lock: Mutex::new(()),
                stop: AtomicBool::new(false),
                wake: (Mutex::new(false), Condvar::new()),
            }),
            thread: Mutex::new(None),
        })
    }

    /// The device id that this engine writes to `rasidu_sync_meta`.
    pub fn device_id(&self) -> &str {
        &self.inner.device_id
    }

    /// Starts the background scheduler thread. A second call does nothing.
    pub fn start_scheduler(&self) {
        let Ok(mut slot) = self.thread.lock() else {
            return;
        };
        if slot.is_some() {
            return;
        }
        self.inner.stop.store(false, Ordering::SeqCst);
        let inner = Arc::clone(&self.inner);
        let handle = std::thread::Builder::new()
            .name("rasidu-sync".into())
            .spawn(move || inner.scheduler_loop());
        if let Ok(h) = handle {
            *slot = Some(h);
        }
    }

    /// Stops the scheduler thread and waits for it. A run in progress finishes its batch first.
    pub fn stop(&self) {
        self.inner.stop.store(true, Ordering::SeqCst);
        if let Ok(mut flag) = self.inner.wake.0.lock() {
            *flag = true;
        }
        self.inner.wake.1.notify_all();
        let handle = self.thread.lock().ok().and_then(|mut t| t.take());
        if let Some(h) = handle {
            let _ = h.join();
        }
    }

    /// Runs the scheduler check one time with the given clock. Returns the reports.
    pub fn run_due(&self, now: DateTime<Utc>) -> Vec<SyncReport> {
        self.inner.run_due(now)
    }
}

impl Drop for SyncEngine {
    fn drop(&mut self) {
        self.stop();
    }
}

impl Inner {
    fn state(&self) -> ApiResult<std::sync::MutexGuard<'_, Connection>> {
        self.state
            .lock()
            .map_err(|_| ApiError::Internal("sync state lock poisoned".into()))
    }

    fn scheduler_loop(&self) {
        while !self.stop.load(Ordering::SeqCst) {
            self.run_due(Utc::now());
            let Ok(guard) = self.wake.0.lock() else {
                return;
            };
            let res = self.wake.1.wait_timeout_while(guard, TICK, |woken| {
                !*woken && !self.stop.load(Ordering::SeqCst)
            });
            if let Ok((mut g, _)) = res {
                *g = false;
            }
        }
    }

    fn run_due(&self, now: DateTime<Utc>) -> Vec<SyncReport> {
        let rows = match self.rows(None) {
            Ok(r) => r,
            Err(_) => return Vec::new(),
        };
        let mut out = Vec::new();
        for row in rows {
            if self.stop.load(Ordering::SeqCst) {
                break;
            }
            let c = &row.conn;
            if !(c.has_consent && c.is_enabled) {
                continue;
            }
            let last = row.last_attempt_at.as_deref().and_then(parse_time);
            if schedule::should_run(&c.schedule, last, row.last_failed, now, &chrono::Local) {
                if let Ok(r) = self.sync(&c.id) {
                    out.push(r);
                }
            }
        }
        out
    }

    fn rows(&self, id: Option<&str>) -> ApiResult<Vec<Row>> {
        let st = self.state()?;
        let sql = "SELECT id, name, kind, masked_url, schedule, has_consent, is_enabled, last_seq, last_sync_at, \
                   last_attempt_at, last_failed, last_status, secret_in_memory FROM connections \
                   WHERE (?1 IS NULL OR id = ?1) ORDER BY name, id";
        let mut stmt = st.prepare(sql).map_err(internal)?;
        let rows = stmt
            .query_map(params![id], |r| {
                let schedule_json: String = r.get(4)?;
                let in_memory: bool = r.get(12)?;
                let mut status: String = r.get(11)?;
                if in_memory && status.is_empty() {
                    status = MEMORY_FALLBACK_NOTE.into();
                }
                Ok(Row {
                    conn: SyncConnection {
                        id: r.get(0)?,
                        name: r.get(1)?,
                        kind: kind_from(&r.get::<_, String>(2)?),
                        url: r.get(3)?,
                        schedule: serde_json::from_str(&schedule_json).unwrap_or_default(),
                        has_consent: r.get(5)?,
                        is_enabled: r.get(6)?,
                        last_sync_at: r.get(8)?,
                        last_status: status,
                        pending_changes: 0,
                    },
                    last_seq: r.get(7)?,
                    last_attempt_at: r.get(9)?,
                    last_failed: r.get(10)?,
                })
            })
            .map_err(internal)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(internal)?;
        Ok(rows)
    }

    fn row(&self, id: &str) -> ApiResult<Row> {
        self.rows(Some(id))?
            .into_iter()
            .next()
            .ok_or_else(|| ApiError::NotFound(format!("sync connection {id}")))
    }

    fn open_data(&self) -> ApiResult<Connection> {
        let c = Connection::open_with_flags(
            &self.data_db,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )
        .map_err(internal)?;
        c.busy_timeout(Duration::from_secs(5)).map_err(internal)?;
        Ok(c)
    }

    fn max_seq(&self) -> ApiResult<i64> {
        let data = self.open_data()?;
        data.query_row("SELECT COALESCE(MAX(seq), 0) FROM change_log", [], |r| {
            r.get(0)
        })
        .map_err(internal)
    }

    fn secret(&self, id: &str) -> ApiResult<String> {
        if let Ok(Some(s)) = self.fallback.get(id) {
            return Ok(s);
        }
        match self.secrets.get(id) {
            Ok(Some(s)) => Ok(s),
            Ok(None) => Err(ApiError::Validation(
                "The connection URL is missing. Enter it again.".into(),
            )),
            Err(e) => Err(ApiError::Validation(format!(
                "The OS keychain is not available ({e}). Enter the URL again."
            ))),
        }
    }

    fn read_batch(data: &Connection, after: i64) -> ApiResult<Vec<Change>> {
        let mut stmt = data
            .prepare("SELECT seq, entity, row_id, op, payload, at FROM change_log WHERE seq > ?1 ORDER BY seq LIMIT ?2")
            .map_err(internal)?;
        let rows = stmt
            .query_map(params![after, BATCH_SIZE], |r| {
                let op: String = r.get(3)?;
                let payload: String = r.get(4)?;
                Ok(Change {
                    seq: r.get(0)?,
                    entity: r.get(1)?,
                    row_id: r.get(2)?,
                    op: if op == "delete" {
                        Op::Delete
                    } else {
                        Op::Upsert
                    },
                    payload: serde_json::from_str(&payload)
                        .unwrap_or(serde_json::Value::String(payload)),
                    at: r.get(5)?,
                })
            })
            .map_err(internal)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(internal)?;
        Ok(rows)
    }

    /// Pushes all changes after the cursor. Returns (pushed rows, error text).
    fn push(&self, row: &Row, url: &str) -> (u64, Option<String>) {
        let data = match self.open_data() {
            Ok(d) => d,
            Err(e) => return (0, Some(format!("local database: {e}"))),
        };
        let mut cursor = row.last_seq;
        let mut pushed = 0u64;
        let mut adapter: Option<Box<dyn RemoteAdapter>> = None;
        let mut ready: HashSet<String> = HashSet::new();
        loop {
            if self.stop.load(Ordering::SeqCst) {
                return (pushed, Some("stopped".into()));
            }
            let batch = match Self::read_batch(&data, cursor) {
                Ok(b) => b,
                Err(e) => return (pushed, Some(format!("local database: {e}"))),
            };
            let Some(batch_max) = batch.last().map(|c| c.seq) else {
                break;
            };
            if let Some(bad) = batch.iter().find(|c| !change::is_valid_entity(&c.entity)) {
                return (
                    pushed,
                    Some(format!(
                        "entity name \"{}\" is not valid (seq {})",
                        bad.entity, bad.seq
                    )),
                );
            }
            let work = change::coalesce(&batch);
            let mut attempt = 0usize;
            loop {
                let result = self.apply(&mut adapter, &mut ready, row, url, &work);
                match result {
                    Ok(()) => break,
                    Err(RemoteError::Transient(m)) if attempt < self.retry_delays.len() => {
                        adapter = None;
                        ready.clear();
                        std::thread::sleep(self.retry_delays[attempt]);
                        attempt += 1;
                        let _ = m;
                    }
                    Err(e) => return (pushed, Some(e.message().to_string())),
                }
            }
            // The remote commit is done. Now move the cursor.
            if let Err(e) = self.set_cursor(&row.conn.id, batch_max) {
                return (pushed, Some(format!("sync state: {e}")));
            }
            cursor = batch_max;
            pushed += batch.len() as u64;
        }
        (pushed, None)
    }

    fn apply(
        &self,
        adapter: &mut Option<Box<dyn RemoteAdapter>>,
        ready: &mut HashSet<String>,
        row: &Row,
        url: &str,
        work: &[Change],
    ) -> Result<(), RemoteError> {
        if adapter.is_none() {
            *adapter = Some((self.factory)(row.conn.kind, url, &self.device_id)?);
        }
        let a = adapter
            .as_ref()
            .ok_or_else(|| RemoteError::Permanent("no adapter".into()))?;
        for c in work {
            if !ready.contains(&c.entity) {
                a.ensure_entity(&c.entity)?;
                ready.insert(c.entity.clone());
            }
        }
        a.apply_batch(work)
    }

    fn set_cursor(&self, id: &str, seq: i64) -> ApiResult<()> {
        self.state()?
            .execute(
                "UPDATE connections SET last_seq = MAX(last_seq, ?2) WHERE id = ?1",
                params![id, seq],
            )
            .map_err(internal)?;
        Ok(())
    }

    fn sync(&self, id: &str) -> ApiResult<SyncReport> {
        let _guard = self
            .run_lock
            .lock()
            .map_err(|_| ApiError::Internal("run lock poisoned".into()))?;
        let row = self.row(id)?;
        if !row.conn.has_consent {
            return Err(ApiError::PermissionDenied(
                "The user did not give consent for this connection.".into(),
            ));
        }
        if !row.conn.is_enabled {
            return Err(ApiError::PermissionDenied(
                "The connection is disabled.".into(),
            ));
        }
        let started_at = now_rfc3339();
        let (pushed, error) = match self.secret(id) {
            Ok(url) => self.push(&row, &url),
            Err(e) => (0, Some(e.to_string())),
        };
        let finished_at = now_rfc3339();
        let is_ok = error.is_none();
        let message = error.unwrap_or_else(|| format!("{pushed} changes sent."));
        let report = SyncReport {
            connection_id: id.to_string(),
            started_at: started_at.clone(),
            finished_at: finished_at.clone(),
            pushed,
            is_ok,
            message,
        };
        let st = self.state()?;
        st.execute(
            "INSERT INTO runs(connection_id, started_at, finished_at, pushed, is_ok, message) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![id, report.started_at, report.finished_at, pushed as i64, is_ok, report.message],
        )
        .map_err(internal)?;
        st.execute(
            "UPDATE connections SET last_attempt_at = ?2, last_failed = ?3, last_status = ?4, \
             last_sync_at = CASE WHEN ?3 = 0 THEN ?5 ELSE last_sync_at END WHERE id = ?1",
            params![id, started_at, !is_ok, report.message, finished_at],
        )
        .map_err(internal)?;
        Ok(report)
    }
}

impl SyncControl for SyncEngine {
    fn connections(&self) -> ApiResult<Vec<SyncConnection>> {
        let max = self.inner.max_seq().unwrap_or(0);
        Ok(self
            .inner
            .rows(None)?
            .into_iter()
            .map(|r| {
                let mut c = r.conn;
                c.pending_changes = (max - r.last_seq).max(0) as u64;
                c
            })
            .collect())
    }

    fn save_connection(&self, connection: SyncConnection) -> ApiResult<SyncConnection> {
        let mut c = connection;
        if c.name.trim().is_empty() {
            return Err(ApiError::Validation("The name is required.".into()));
        }
        schedule::validate(&c.schedule).map_err(ApiError::Validation)?;
        let existing = if c.id.is_empty() {
            None
        } else {
            self.inner.rows(Some(&c.id))?.into_iter().next()
        };
        if c.id.is_empty() {
            c.id = uuid::Uuid::new_v4().to_string();
        }
        let url_changed = match &existing {
            Some(e) => !c.url.is_empty() && c.url != e.conn.url && !c.url.contains(url::MASK),
            None => true,
        };
        if existing.is_none() && c.url.trim().is_empty() {
            return Err(ApiError::Validation(
                "The connection URL is required.".into(),
            ));
        }
        if existing.is_none() && c.url.contains(url::MASK) {
            return Err(ApiError::Validation(
                "Enter the full connection URL with the password.".into(),
            ));
        }
        let mut in_memory = false;
        let masked = if url_changed {
            let _ = self.inner.fallback.delete(&c.id);
            if self.inner.secrets.set(&c.id, &c.url).is_err() {
                self.inner.fallback.set(&c.id, &c.url).map_err(internal)?;
                in_memory = true;
            }
            url::mask(&c.url)
        } else {
            existing
                .as_ref()
                .map(|e| e.conn.url.clone())
                .unwrap_or_default()
        };
        let schedule_json = serde_json::to_string(&c.schedule).map_err(internal)?;
        let st = self.inner.state()?;
        st.execute(
            "INSERT INTO connections(id, name, kind, masked_url, schedule, has_consent, is_enabled, secret_in_memory) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8) ON CONFLICT(id) DO UPDATE SET name = excluded.name, kind = excluded.kind, \
             masked_url = excluded.masked_url, schedule = excluded.schedule, has_consent = excluded.has_consent, \
             is_enabled = excluded.is_enabled, secret_in_memory = CASE WHEN ?9 THEN excluded.secret_in_memory ELSE secret_in_memory END",
            params![c.id, c.name.trim(), kind_text(c.kind), masked, schedule_json, c.has_consent, c.is_enabled, in_memory, url_changed],
        )
        .map_err(internal)?;
        if url_changed && existing.is_some() {
            // A new database starts from the first change.
            st.execute(
                "UPDATE connections SET last_seq = 0, last_status = '' WHERE id = ?1",
                params![c.id],
            )
            .map_err(internal)?;
        }
        drop(st);
        let mut saved = self.inner.row(&c.id)?.conn;
        let max = self.inner.max_seq().unwrap_or(0);
        let cursor: i64 = self
            .inner
            .rows(Some(&c.id))?
            .first()
            .map(|r| r.last_seq)
            .unwrap_or(0);
        saved.pending_changes = (max - cursor).max(0) as u64;
        Ok(saved)
    }

    fn remove_connection(&self, id: &Id) -> ApiResult<()> {
        let _guard = self
            .inner
            .run_lock
            .lock()
            .map_err(|_| ApiError::Internal("run lock poisoned".into()))?;
        let st = self.inner.state()?;
        let n = st
            .execute("DELETE FROM connections WHERE id = ?1", params![id])
            .map_err(internal)?;
        if n == 0 {
            return Err(ApiError::NotFound(format!("sync connection {id}")));
        }
        st.execute("DELETE FROM runs WHERE connection_id = ?1", params![id])
            .map_err(internal)?;
        let _ = self.inner.fallback.delete(id);
        let _ = self.inner.secrets.delete(id);
        Ok(())
    }

    fn test_connection(&self, kind: SyncDbKind, url: &str) -> ApiResult<String> {
        if url.contains(url::MASK) {
            return Err(ApiError::Validation(
                "Enter the full connection URL with the password.".into(),
            ));
        }
        let adapter = (self.inner.factory)(kind, url, &self.inner.device_id)
            .map_err(|e| ApiError::Validation(e.message().to_string()))?;
        adapter
            .test()
            .map_err(|e| ApiError::Validation(e.message().to_string()))
    }

    fn sync_now(&self, id: &Id) -> ApiResult<SyncReport> {
        self.inner.sync(id)
    }

    fn history(&self, id: &Id, limit: u32) -> ApiResult<Vec<SyncReport>> {
        let st = self.inner.state()?;
        let mut stmt = st
            .prepare("SELECT connection_id, started_at, finished_at, pushed, is_ok, message FROM runs WHERE connection_id = ?1 ORDER BY id DESC LIMIT ?2")
            .map_err(internal)?;
        let rows = stmt
            .query_map(params![id, i64::from(limit.max(1))], |r| {
                Ok(SyncReport {
                    connection_id: r.get(0)?,
                    started_at: r.get(1)?,
                    finished_at: r.get(2)?,
                    pushed: r.get::<_, i64>(3)?.max(0) as u64,
                    is_ok: r.get(4)?,
                    message: r.get(5)?,
                })
            })
            .map_err(internal)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(internal)?;
        Ok(rows)
    }
}

#[cfg(test)]
mod tests;
