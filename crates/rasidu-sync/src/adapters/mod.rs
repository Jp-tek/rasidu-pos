//! Remote database adapters. Each adapter writes the same mirror layout.

use crate::change::Change;
use rasidu_api::{ApiError, ApiResult, SyncDbKind};

#[cfg(feature = "mongodb")]
mod mongo;
#[cfg(feature = "sqlserver")]
mod mssql;
#[cfg(feature = "mysql")]
mod mysql;
#[cfg(feature = "postgres")]
mod postgres;

/// An error from a remote database.
#[derive(Debug, Clone, PartialEq)]
pub enum RemoteError {
    /// A network or connection error. A retry can help.
    Transient(String),
    /// Any other error. A retry does not help.
    Permanent(String),
}

impl RemoteError {
    pub fn message(&self) -> &str {
        match self {
            RemoteError::Transient(m) | RemoteError::Permanent(m) => m,
        }
    }
    /// Makes an error from driver text. Words about the network make it transient.
    pub fn classify(text: impl Into<String>) -> RemoteError {
        let text = text.into();
        let lower = text.to_ascii_lowercase();
        const NET: [&str; 12] = [
            "connection",
            "timed out",
            "timeout",
            "broken pipe",
            "reset",
            "refused",
            "network",
            "unreachable",
            "dns",
            "eof",
            "i/o",
            "server selection",
        ];
        if NET.iter().any(|w| lower.contains(w)) {
            RemoteError::Transient(text)
        } else {
            RemoteError::Permanent(text)
        }
    }
}

pub type RemoteResult<T> = Result<T, RemoteError>;

/// One remote database.
pub trait RemoteAdapter: Send {
    /// Connects and returns the server version text.
    fn test(&self) -> RemoteResult<String>;
    /// Creates the mirror table for `entity` and the meta table, if they do not exist.
    fn ensure_entity(&self, entity: &str) -> RemoteResult<()>;
    /// Writes a batch in one remote transaction where the database supports it.
    /// The function is idempotent: a row with a higher `source_seq` is not overwritten.
    /// It also writes the highest seq of the batch to `rasidu_sync_meta`.
    fn apply_batch(&self, changes: &[Change]) -> RemoteResult<()>;
}

/// The SQL for the meta table name.
pub const META_TABLE: &str = "rasidu_sync_meta";

/// Returns the highest seq in a batch.
pub fn max_seq(changes: &[Change]) -> i64 {
    changes.iter().map(|c| c.seq).max().unwrap_or(0)
}

/// Returns the table name or a permanent error.
pub fn table(entity: &str) -> RemoteResult<String> {
    crate::change::table_name(entity)
        .ok_or_else(|| RemoteError::Permanent(format!("entity name \"{entity}\" is not valid")))
}

/// Installs the `ring` crypto provider for rustls one time.
pub fn tls_init() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let _ = rustls::crypto::ring::default_provider().install_default();
    });
}

/// The private async runtime of this crate (2 worker threads).
#[cfg(any(feature = "mongodb", feature = "sqlserver"))]
pub fn runtime() -> RemoteResult<&'static tokio::runtime::Runtime> {
    static RT: std::sync::OnceLock<Result<tokio::runtime::Runtime, String>> =
        std::sync::OnceLock::new();
    let rt = RT.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("rasidu-sync-rt")
            .enable_all()
            .build()
            .map_err(|e| e.to_string())
    });
    rt.as_ref()
        .map_err(|e| RemoteError::Permanent(format!("async runtime: {e}")))
}

#[allow(dead_code)]
fn not_built(name: &str) -> ApiError {
    ApiError::Validation(format!("The {name} driver is not available in this build."))
}

/// Opens an adapter for `kind`. The function connects to the database.
pub fn connect(
    kind: SyncDbKind,
    url: &str,
    device_id: &str,
) -> Result<Box<dyn RemoteAdapter>, (ApiError, bool)> {
    tls_init();
    let _ = (url, device_id);
    let to_err = |e: RemoteError| {
        let transient = matches!(e, RemoteError::Transient(_));
        (ApiError::Validation(e.message().to_string()), transient)
    };
    match kind {
        #[cfg(feature = "postgres")]
        SyncDbKind::Postgres => postgres::PgAdapter::connect(url, device_id)
            .map(|a| Box::new(a) as Box<dyn RemoteAdapter>)
            .map_err(to_err),
        #[cfg(feature = "mysql")]
        SyncDbKind::MySql => mysql::MyAdapter::connect(url, device_id)
            .map(|a| Box::new(a) as Box<dyn RemoteAdapter>)
            .map_err(to_err),
        #[cfg(feature = "mongodb")]
        SyncDbKind::MongoDb => mongo::MongoAdapter::connect(url, device_id)
            .map(|a| Box::new(a) as Box<dyn RemoteAdapter>)
            .map_err(to_err),
        #[cfg(feature = "sqlserver")]
        SyncDbKind::SqlServer => mssql::MssqlAdapter::connect(url, device_id)
            .map(|a| Box::new(a) as Box<dyn RemoteAdapter>)
            .map_err(to_err),
        #[allow(unreachable_patterns)]
        other => Err((not_built(&format!("{other:?}")), false)),
    }
}

/// Opens an adapter and returns an `ApiResult`.
pub fn connect_api(
    kind: SyncDbKind,
    url: &str,
    device_id: &str,
) -> ApiResult<Box<dyn RemoteAdapter>> {
    connect(kind, url, device_id).map_err(|(e, _)| e)
}
