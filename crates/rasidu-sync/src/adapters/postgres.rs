//! PostgreSQL adapter (`postgres` crate, rustls TLS).

use super::{max_seq, table, RemoteAdapter, RemoteError, RemoteResult, META_TABLE};
use crate::change::{Change, Op};
use std::sync::{Arc, Mutex};

pub struct PgAdapter {
    client: Mutex<postgres::Client>,
    device_id: String,
}

fn err(e: postgres::Error) -> RemoteError {
    if e.is_closed() || e.as_db_error().is_none() {
        RemoteError::classify(e.to_string())
    } else {
        RemoteError::Permanent(e.to_string())
    }
}

impl PgAdapter {
    pub fn connect(url: &str, device_id: &str) -> RemoteResult<PgAdapter> {
        let config: postgres::Config = url
            .parse()
            .map_err(|e: postgres::Error| RemoteError::Permanent(format!("URL: {e}")))?;
        let mut roots = rustls::RootCertStore::empty();
        roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
        let tls = rustls::ClientConfig::builder_with_provider(Arc::new(
            rustls::crypto::ring::default_provider(),
        ))
        .with_safe_default_protocol_versions()
        .map_err(|e| RemoteError::Permanent(e.to_string()))?
        .with_root_certificates(roots)
        .with_no_client_auth();
        let client = config
            .connect(tokio_postgres_rustls::MakeRustlsConnect::new(tls))
            .map_err(|e| RemoteError::Transient(e.to_string()))?;
        Ok(PgAdapter {
            client: Mutex::new(client),
            device_id: device_id.to_string(),
        })
    }

    fn client(&self) -> RemoteResult<std::sync::MutexGuard<'_, postgres::Client>> {
        self.client
            .lock()
            .map_err(|_| RemoteError::Permanent("lock poisoned".into()))
    }
}

impl RemoteAdapter for PgAdapter {
    fn test(&self) -> RemoteResult<String> {
        let row = self
            .client()?
            .query_one("SELECT version()", &[])
            .map_err(err)?;
        row.try_get::<_, String>(0).map_err(err)
    }

    fn ensure_entity(&self, entity: &str) -> RemoteResult<()> {
        let t = table(entity)?;
        let sql = format!(
            "CREATE TABLE IF NOT EXISTS {t} (id TEXT PRIMARY KEY, data JSONB NOT NULL, updated_at TEXT NOT NULL, \
             is_deleted BOOLEAN NOT NULL DEFAULT FALSE, source_seq BIGINT NOT NULL); \
             CREATE TABLE IF NOT EXISTS {META_TABLE} (device_id TEXT PRIMARY KEY, last_seq BIGINT NOT NULL, updated_at TEXT NOT NULL);"
        );
        self.client()?.batch_execute(&sql).map_err(err)
    }

    fn apply_batch(&self, changes: &[Change]) -> RemoteResult<()> {
        let mut client = self.client()?;
        let mut tx = client.transaction().map_err(err)?;
        for c in changes {
            let t = table(&c.entity)?;
            let sql = match c.op {
                Op::Upsert => format!(
                    "INSERT INTO {t} (id, data, updated_at, is_deleted, source_seq) VALUES ($1, $2, $3, FALSE, $4) \
                     ON CONFLICT (id) DO UPDATE SET data = EXCLUDED.data, updated_at = EXCLUDED.updated_at, \
                     is_deleted = FALSE, source_seq = EXCLUDED.source_seq WHERE {t}.source_seq <= EXCLUDED.source_seq"
                ),
                Op::Delete => format!(
                    "INSERT INTO {t} (id, data, updated_at, is_deleted, source_seq) VALUES ($1, $2, $3, TRUE, $4) \
                     ON CONFLICT (id) DO UPDATE SET updated_at = EXCLUDED.updated_at, is_deleted = TRUE, \
                     source_seq = EXCLUDED.source_seq WHERE {t}.source_seq <= EXCLUDED.source_seq"
                ),
            };
            tx.execute(&sql, &[&c.row_id, &c.payload, &c.at, &c.seq])
                .map_err(err)?;
        }
        let now = crate::now_rfc3339();
        tx.execute(
            &format!(
                "INSERT INTO {META_TABLE} (device_id, last_seq, updated_at) VALUES ($1, $2, $3) ON CONFLICT (device_id) \
                 DO UPDATE SET last_seq = GREATEST({META_TABLE}.last_seq, EXCLUDED.last_seq), updated_at = EXCLUDED.updated_at"
            ),
            &[&self.device_id, &max_seq(changes), &now],
        )
        .map_err(err)?;
        tx.commit().map_err(err)
    }
}
