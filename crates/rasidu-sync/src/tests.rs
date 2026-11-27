//! Engine tests with a fake in-memory remote.

use super::*;
use rasidu_api::SyncSchedule;
use std::collections::HashMap;

#[derive(Default)]
struct Remote {
    rows: HashMap<(String, String), (serde_json::Value, bool, i64)>,
    meta_seq: i64,
    batches: usize,
    /// Fail the batch with this number (1-based), one time.
    fail_on_batch: Option<(usize, bool)>,
    applied_seqs: Vec<i64>,
}

struct Fake(Arc<Mutex<Remote>>);

impl RemoteAdapter for Fake {
    fn test(&self) -> Result<String, RemoteError> {
        Ok("fake 1.0".into())
    }
    fn ensure_entity(&self, entity: &str) -> Result<(), RemoteError> {
        adapters::table(entity).map(|_| ())
    }
    fn apply_batch(&self, changes: &[Change]) -> Result<(), RemoteError> {
        let mut r = self
            .0
            .lock()
            .map_err(|_| RemoteError::Permanent("lock".into()))?;
        r.batches += 1;
        if let Some((n, transient)) = r.fail_on_batch {
            if r.batches == n {
                r.fail_on_batch = None;
                return Err(if transient {
                    RemoteError::Transient("connection reset".into())
                } else {
                    RemoteError::Permanent("disk full".into())
                });
            }
        }
        // One transaction: build the new state, then swap it in.
        let mut next = r.rows.clone();
        for c in changes {
            let key = (c.entity.clone(), c.row_id.clone());
            let keep = matches!(next.get(&key), Some((_, _, s)) if *s > c.seq);
            if keep {
                continue;
            }
            let data = match (c.op, next.get(&key)) {
                (Op::Delete, Some((d, _, _))) => d.clone(),
                _ => c.payload.clone(),
            };
            next.insert(key, (data, c.op == Op::Delete, c.seq));
        }
        r.rows = next;
        r.meta_seq = r.meta_seq.max(adapters::max_seq(changes));
        r.applied_seqs.extend(changes.iter().map(|c| c.seq));
        Ok(())
    }
}

struct Env {
    _dir: tempfile::TempDir,
    data: PathBuf,
    engine: SyncEngine,
    remote: Arc<Mutex<Remote>>,
}

fn env() -> Env {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data.db");
    let c = Connection::open(&data).unwrap();
    c.execute_batch(
        "PRAGMA journal_mode=WAL;
         CREATE TABLE change_log(seq INTEGER PRIMARY KEY AUTOINCREMENT, entity TEXT NOT NULL, row_id TEXT NOT NULL,
           op TEXT NOT NULL CHECK(op IN ('upsert','delete')), payload TEXT NOT NULL, at TEXT NOT NULL);",
    )
    .unwrap();
    let remote = Arc::new(Mutex::new(Remote::default()));
    let r2 = Arc::clone(&remote);
    let options = EngineOptions {
        secrets: Box::new(MemoryStore::default()),
        factory: Box::new(move |_, _, _| {
            Ok(Box::new(Fake(Arc::clone(&r2))) as Box<dyn RemoteAdapter>)
        }),
        retry_delays: vec![Duration::ZERO, Duration::ZERO],
    };
    let engine = SyncEngine::open_with(&data, &dir.path().join("sync.db"), options).unwrap();
    Env {
        _dir: dir,
        data,
        engine,
        remote,
    }
}

fn log(env: &Env, entity: &str, id: &str, op: &str, payload: &str) {
    let c = Connection::open(&env.data).unwrap();
    c.execute(
        "INSERT INTO change_log(entity, row_id, op, payload, at) VALUES (?1, ?2, ?3, ?4, '2026-01-01T00:00:00Z')",
        params![entity, id, op, payload],
    )
    .unwrap();
}

fn conn(consent: bool, enabled: bool) -> SyncConnection {
    SyncConnection {
        name: "Head office".into(),
        kind: SyncDbKind::Postgres,
        url: "postgres://shop:hunter2@db.example.com/pos".into(),
        schedule: SyncSchedule::EveryMinutes(15),
        has_consent: consent,
        is_enabled: enabled,
        ..Default::default()
    }
}

#[test]
fn save_masks_url_and_keeps_secret() {
    let e = env();
    let saved = e.engine.save_connection(conn(true, true)).unwrap();
    assert!(!saved.id.is_empty());
    assert_eq!(saved.url, "postgres://shop:****@db.example.com/pos");
    let list = e.engine.connections().unwrap();
    assert_eq!(list.len(), 1);
    assert!(!list[0].url.contains("hunter2"));
    // A save with the masked URL keeps the secret.
    let mut again = saved.clone();
    again.name = "HQ".into();
    e.engine.save_connection(again).unwrap();
    assert_eq!(
        e.engine.inner.secret(&saved.id).unwrap(),
        "postgres://shop:hunter2@db.example.com/pos"
    );
    // The state file has no password.
    let st = e.engine.inner.state().unwrap();
    let n: i64 = st
        .query_row(
            "SELECT COUNT(*) FROM connections WHERE masked_url LIKE '%hunter2%'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(n, 0);
}

#[test]
fn save_rejects_bad_schedule_and_masked_new_url() {
    let e = env();
    let mut c = conn(true, true);
    c.schedule = SyncSchedule::EveryMinutes(2);
    assert!(matches!(
        e.engine.save_connection(c),
        Err(ApiError::Validation(_))
    ));
    let mut c = conn(true, true);
    c.url = "postgres://shop:****@h/pos".into();
    assert!(matches!(
        e.engine.save_connection(c),
        Err(ApiError::Validation(_))
    ));
}

#[test]
fn no_consent_means_permission_denied() {
    let e = env();
    log(&e, "product", "p1", "upsert", r#"{"id":"p1"}"#);
    let c = e.engine.save_connection(conn(false, true)).unwrap();
    assert!(matches!(
        e.engine.sync_now(&c.id),
        Err(ApiError::PermissionDenied(_))
    ));
    let c2 = e.engine.save_connection(conn(true, false)).unwrap();
    assert!(matches!(
        e.engine.sync_now(&c2.id),
        Err(ApiError::PermissionDenied(_))
    ));
    assert_eq!(e.remote.lock().unwrap().batches, 0);
    // The scheduler skips them too.
    assert!(e.engine.run_due(Utc::now()).is_empty());
}

#[test]
fn push_coalesces_and_moves_cursor() {
    let e = env();
    log(&e, "product", "p1", "upsert", r#"{"id":"p1","name":"A"}"#);
    log(&e, "product", "p1", "upsert", r#"{"id":"p1","name":"B"}"#);
    log(&e, "product", "p2", "upsert", r#"{"id":"p2"}"#);
    log(&e, "product", "p2", "delete", "{}");
    let c = e.engine.save_connection(conn(true, true)).unwrap();
    assert_eq!(c.pending_changes, 4);
    let r = e.engine.sync_now(&c.id).unwrap();
    assert!(r.is_ok, "{}", r.message);
    assert_eq!(r.pushed, 4);
    {
        let rem = e.remote.lock().unwrap();
        assert_eq!(rem.applied_seqs, vec![2, 4]);
        assert_eq!(rem.rows[&("product".into(), "p1".into())].0["name"], "B");
        assert!(rem.rows[&("product".into(), "p2".into())].1);
        assert_eq!(rem.meta_seq, 4);
    }
    assert_eq!(e.engine.connections().unwrap()[0].pending_changes, 0);
    // Nothing new: the next run sends nothing.
    let r = e.engine.sync_now(&c.id).unwrap();
    assert_eq!(r.pushed, 0);
    let h = e.engine.history(&c.id, 10).unwrap();
    assert_eq!(h.len(), 2);
    assert!(e.engine.connections().unwrap()[0].last_sync_at.is_some());
}

#[test]
fn many_batches() {
    let e = env();
    {
        let mut c = Connection::open(&e.data).unwrap();
        let tx = c.transaction().unwrap();
        for i in 0..1234 {
            tx.execute(
                "INSERT INTO change_log(entity, row_id, op, payload, at) VALUES ('sale', ?1, 'upsert', '{}', 't')",
                params![format!("s{i}")],
            )
            .unwrap();
        }
        tx.commit().unwrap();
    }
    let c = e.engine.save_connection(conn(true, true)).unwrap();
    let r = e.engine.sync_now(&c.id).unwrap();
    assert!(r.is_ok);
    assert_eq!(r.pushed, 1234);
    assert_eq!(e.remote.lock().unwrap().batches, 3);
    assert_eq!(e.remote.lock().unwrap().rows.len(), 1234);
}

#[test]
fn failure_in_middle_keeps_cursor_and_replay_is_idempotent() {
    let e = env();
    for i in 0..700 {
        log(
            &e,
            "customer",
            &format!("c{}", i % 600),
            "upsert",
            &format!(r#"{{"v":{i}}}"#),
        );
    }
    let c = e.engine.save_connection(conn(true, true)).unwrap();
    e.remote.lock().unwrap().fail_on_batch = Some((2, false));
    let r = e.engine.sync_now(&c.id).unwrap();
    assert!(!r.is_ok);
    assert_eq!(r.pushed, 500);
    assert_eq!(r.message, "disk full");
    // The cursor stays after the first batch only.
    assert_eq!(e.engine.connections().unwrap()[0].pending_changes, 200);
    assert_eq!(e.engine.connections().unwrap()[0].last_status, "disk full");
    let r = e.engine.sync_now(&c.id).unwrap();
    assert!(r.is_ok);
    assert_eq!(r.pushed, 200);
    let snapshot = e.remote.lock().unwrap().rows.clone();
    assert_eq!(snapshot.len(), 600);
    assert_eq!(snapshot[&("customer".into(), "c0".into())].0["v"], 600);
    // Replay all changes from seq 0 (a crash before the cursor write).
    e.engine
        .inner
        .state()
        .unwrap()
        .execute("UPDATE connections SET last_seq = 0", [])
        .unwrap();
    let r = e.engine.sync_now(&c.id).unwrap();
    assert!(r.is_ok);
    assert_eq!(e.remote.lock().unwrap().rows, snapshot);
}

#[test]
fn transient_error_retries() {
    let e = env();
    log(&e, "product", "p1", "upsert", "{}");
    let c = e.engine.save_connection(conn(true, true)).unwrap();
    e.remote.lock().unwrap().fail_on_batch = Some((1, true));
    let r = e.engine.sync_now(&c.id).unwrap();
    assert!(r.is_ok, "{}", r.message);
    assert_eq!(e.remote.lock().unwrap().batches, 2);
}

#[test]
fn bad_entity_stops_run() {
    let e = env();
    log(&e, "product", "p1", "upsert", "{}");
    log(&e, "Bad-Name", "x", "upsert", "{}");
    let c = e.engine.save_connection(conn(true, true)).unwrap();
    let r = e.engine.sync_now(&c.id).unwrap();
    assert!(!r.is_ok);
    assert!(r.message.contains("not valid"));
    assert_eq!(e.engine.connections().unwrap()[0].pending_changes, 2);
}

#[test]
fn url_change_resets_cursor() {
    let e = env();
    log(&e, "product", "p1", "upsert", "{}");
    let c = e.engine.save_connection(conn(true, true)).unwrap();
    e.engine.sync_now(&c.id).unwrap();
    let mut c2 = c.clone();
    c2.url = "postgres://shop:new@other.example.com/pos".into();
    let saved = e.engine.save_connection(c2).unwrap();
    assert_eq!(saved.pending_changes, 1);
}

#[test]
fn scheduler_runs_due_connections() {
    let e = env();
    log(&e, "product", "p1", "upsert", "{}");
    let mut manual = conn(true, true);
    manual.schedule = SyncSchedule::Manual;
    e.engine.save_connection(manual).unwrap();
    let c = e.engine.save_connection(conn(true, true)).unwrap();
    let reports = e.engine.run_due(Utc::now());
    assert_eq!(reports.len(), 1);
    assert_eq!(reports[0].connection_id, c.id);
    // Not due again within 15 minutes.
    assert!(e.engine.run_due(Utc::now()).is_empty());
    assert!(!e
        .engine
        .run_due(Utc::now() + chrono::Duration::minutes(16))
        .is_empty());
}

#[test]
fn scheduler_thread_starts_and_stops() {
    let e = env();
    e.engine.start_scheduler();
    e.engine.start_scheduler();
    e.engine.stop();
    e.engine.stop();
}

#[test]
fn remove_connection_deletes_secret_and_history() {
    let e = env();
    let c = e.engine.save_connection(conn(true, true)).unwrap();
    e.engine.sync_now(&c.id).unwrap();
    e.engine.remove_connection(&c.id).unwrap();
    assert!(e.engine.connections().unwrap().is_empty());
    assert!(e.engine.history(&c.id, 5).unwrap().is_empty());
    assert!(e.engine.inner.secret(&c.id).is_err());
    assert!(matches!(
        e.engine.remove_connection(&c.id),
        Err(ApiError::NotFound(_))
    ));
}

#[test]
fn test_connection_rejects_masked_url() {
    let e = env();
    assert!(e
        .engine
        .test_connection(SyncDbKind::Postgres, "postgres://a:****@h/d")
        .is_err());
    assert_eq!(
        e.engine
            .test_connection(SyncDbKind::Postgres, "postgres://a:b@h/d")
            .unwrap(),
        "fake 1.0"
    );
}
