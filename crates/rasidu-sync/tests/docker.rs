//! Integration tests against real databases in Docker.
//! Run: RASIDU_SYNC_DOCKER=1 cargo test -p rasidu-sync --test docker -- --ignored --test-threads=1
//! The containers must run first (see docs/SYNC.md).

use rasidu_api::{SyncConnection, SyncControl, SyncDbKind, SyncSchedule};
use rasidu_sync::secrets::MemoryStore;
use rasidu_sync::{EngineOptions, SyncEngine};
use rusqlite::{params, Connection};

const PG: &str = "postgres://postgres:pw@127.0.0.1:55432/postgres?sslmode=disable";
const MY: &str = "mysql://root:pw@127.0.0.1:53306/rasidu";
const MONGO: &str = "mongodb://127.0.0.1:57017/rasidu_test";

fn gate() -> bool {
    std::env::var("RASIDU_SYNC_DOCKER")
        .map(|v| v == "1")
        .unwrap_or(false)
}

/// Pushes 3 rows (one deleted), then replays all changes. Returns the engine for checks.
fn push_and_replay(kind: SyncDbKind, url: &str, entity: &str) -> (tempfile::TempDir, SyncEngine) {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data.db");
    let c = Connection::open(&data).unwrap();
    c.execute_batch(
        "PRAGMA journal_mode=WAL;
         CREATE TABLE change_log(seq INTEGER PRIMARY KEY AUTOINCREMENT, entity TEXT NOT NULL, row_id TEXT NOT NULL,
           op TEXT NOT NULL CHECK(op IN ('upsert','delete')), payload TEXT NOT NULL, at TEXT NOT NULL);",
    )
    .unwrap();
    for (id, op, payload) in [
        ("a", "upsert", r#"{"id":"a","name":"Rice","price":50}"#),
        ("b", "upsert", r#"{"id":"b","name":"Dal"}"#),
        ("a", "upsert", r#"{"id":"a","name":"Rice 5kg","price":250}"#),
        ("c", "upsert", r#"{"id":"c","name":"Salt"}"#),
        ("b", "delete", "{}"),
    ] {
        c.execute(
            "INSERT INTO change_log(entity, row_id, op, payload, at) VALUES (?1, ?2, ?3, ?4, '2026-11-27T10:00:00Z')",
            params![entity, id, op, payload],
        )
        .unwrap();
    }
    let opts = EngineOptions {
        secrets: Box::new(MemoryStore::default()),
        ..Default::default()
    };
    let engine = SyncEngine::open_with(&data, &dir.path().join("sync.db"), opts).unwrap();
    println!("test: {}", engine.test_connection(kind, url).unwrap());
    let saved = engine
        .save_connection(SyncConnection {
            name: format!("{kind:?}"),
            kind,
            url: url.into(),
            schedule: SyncSchedule::Manual,
            has_consent: true,
            is_enabled: true,
            ..Default::default()
        })
        .unwrap();
    let r = engine.sync_now(&saved.id).unwrap();
    assert!(r.is_ok, "{}", r.message);
    assert_eq!(r.pushed, 5);
    // Replay: change the cursor back to 0 and push again.
    Connection::open(dir.path().join("sync.db"))
        .unwrap()
        .execute("UPDATE connections SET last_seq = 0", [])
        .unwrap();
    let r = engine.sync_now(&saved.id).unwrap();
    assert!(r.is_ok, "{}", r.message);
    (dir, engine)
}

#[test]
#[ignore]
fn postgres_push_and_replay() {
    if !gate() {
        return;
    }
    let entity = "product_pg";
    let mut client = postgres::Client::connect(PG, postgres::NoTls).unwrap();
    client
        .batch_execute(&format!("DROP TABLE IF EXISTS rasidu_{entity}"))
        .unwrap();
    let _keep = push_and_replay(SyncDbKind::Postgres, PG, entity);
    let rows = client
        .query(
            &format!(
                "SELECT id, data->>'name', is_deleted, source_seq FROM rasidu_{entity} ORDER BY id"
            ),
            &[],
        )
        .unwrap();
    let got: Vec<(String, Option<String>, bool, i64)> = rows
        .iter()
        .map(|r| (r.get(0), r.get(1), r.get(2), r.get(3)))
        .collect();
    assert_eq!(
        got,
        vec![
            ("a".into(), Some("Rice 5kg".into()), false, 3),
            ("b".into(), None, true, 5),
            ("c".into(), Some("Salt".into()), false, 4)
        ]
    );
    let seq: i64 = client
        .query_one("SELECT MAX(last_seq) FROM rasidu_sync_meta", &[])
        .unwrap()
        .get(0);
    assert_eq!(seq, 5);
}

#[test]
#[ignore]
fn mysql_push_and_replay() {
    use mysql::prelude::Queryable;
    if !gate() {
        return;
    }
    let entity = "product_my";
    let mut conn = mysql::Conn::new(mysql::Opts::from_url(MY).unwrap()).unwrap();
    conn.query_drop(format!("DROP TABLE IF EXISTS rasidu_{entity}"))
        .unwrap();
    let _keep = push_and_replay(SyncDbKind::MySql, MY, entity);
    let got: Vec<(String, Option<String>, i64, i64)> = conn
        .query(format!("SELECT id, JSON_UNQUOTE(JSON_EXTRACT(data, '$.name')), is_deleted, source_seq FROM rasidu_{entity} ORDER BY id"))
        .unwrap();
    assert_eq!(
        got,
        vec![
            ("a".into(), Some("Rice 5kg".into()), 0, 3),
            ("b".into(), None, 1, 5),
            ("c".into(), Some("Salt".into()), 0, 4)
        ]
    );
}

#[test]
#[ignore]
fn mongodb_push_and_replay() {
    use mongodb::bson::{doc, Document};
    if !gate() {
        return;
    }
    let entity = "product_mongo";
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let db = rt.block_on(async {
        mongodb::Client::with_uri_str(MONGO)
            .await
            .unwrap()
            .database("rasidu_test")
    });
    let coll = db.collection::<Document>(&format!("rasidu_{entity}"));
    rt.block_on(async { coll.drop().await.unwrap() });
    let _keep = push_and_replay(SyncDbKind::MongoDb, MONGO, entity);
    let a = rt.block_on(async { coll.find_one(doc! {"_id": "a"}).await.unwrap().unwrap() });
    assert_eq!(
        a.get_document("data").unwrap().get_str("name").unwrap(),
        "Rice 5kg"
    );
    assert_eq!(a.get_i64("source_seq").unwrap(), 3);
    let b = rt.block_on(async { coll.find_one(doc! {"_id": "b"}).await.unwrap().unwrap() });
    assert!(b.get_bool("is_deleted").unwrap());
    let n = rt.block_on(async { coll.count_documents(doc! {}).await.unwrap() });
    assert_eq!(n, 3);
}
