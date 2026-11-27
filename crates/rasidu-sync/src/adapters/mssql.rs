//! SQL Server adapter (`tiberius` crate, rustls TLS, private runtime).
//!
//! URL forms:
//! - `sqlserver://user:password@host:1433/database?encrypt=true&trust_cert=false`
//! - an ADO.NET string, for example `server=tcp:host,1433;User Id=sa;Password=...`

use super::{max_seq, runtime, table, RemoteAdapter, RemoteError, RemoteResult, META_TABLE};
use crate::change::{Change, Op};
use std::sync::Mutex;
use tiberius::{AuthMethod, Client, Config, EncryptionLevel};
use tokio::net::TcpStream;
use tokio_util::compat::{Compat, TokioAsyncWriteCompatExt};

type Conn = Client<Compat<TcpStream>>;

pub struct MssqlAdapter {
    client: Mutex<Conn>,
    device_id: String,
}

fn err(e: tiberius::error::Error) -> RemoteError {
    match e {
        tiberius::error::Error::Io { .. } | tiberius::error::Error::Tls(_) => {
            RemoteError::Transient(e.to_string())
        }
        tiberius::error::Error::Server(_) => RemoteError::Permanent(e.to_string()),
        other => RemoteError::classify(other.to_string()),
    }
}

fn config(url: &str) -> RemoteResult<Config> {
    let lower = url.to_ascii_lowercase();
    if !(lower.starts_with("sqlserver://") || lower.starts_with("mssql://")) {
        return Config::from_ado_string(url)
            .map_err(|e| RemoteError::Permanent(format!("URL: {e}")));
    }
    let p =
        crate::url::parse(url).ok_or_else(|| RemoteError::Permanent("URL: not valid".into()))?;
    let mut c = Config::new();
    c.host(&p.host);
    c.port(p.port.unwrap_or(1433));
    if !p.path.is_empty() {
        c.database(&p.path);
    }
    let mut user = p.user.clone();
    let mut password = p.password.clone().unwrap_or_default();
    c.encryption(EncryptionLevel::Required);
    for (k, v) in &p.query {
        let on = matches!(v.to_ascii_lowercase().as_str(), "true" | "yes" | "1");
        match k.to_ascii_lowercase().as_str() {
            "user" => user = v.clone(),
            "password" => password = v.clone(),
            "database" => c.database(v),
            "encrypt" if !on => c.encryption(EncryptionLevel::NotSupported),
            "trust_cert" | "trustservercertificate" if on => c.trust_cert(),
            _ => {}
        }
    }
    c.authentication(AuthMethod::sql_server(user, password));
    Ok(c)
}

impl MssqlAdapter {
    pub fn connect(url: &str, device_id: &str) -> RemoteResult<MssqlAdapter> {
        let cfg = config(url)?;
        let rt = runtime()?;
        let client = rt.block_on(async {
            let tcp = TcpStream::connect(cfg.get_addr())
                .await
                .map_err(|e| RemoteError::Transient(e.to_string()))?;
            let _ = tcp.set_nodelay(true);
            Client::connect(cfg, tcp.compat_write()).await.map_err(err)
        })?;
        Ok(MssqlAdapter {
            client: Mutex::new(client),
            device_id: device_id.to_string(),
        })
    }

    fn client(&self) -> RemoteResult<std::sync::MutexGuard<'_, Conn>> {
        self.client
            .lock()
            .map_err(|_| RemoteError::Permanent("lock poisoned".into()))
    }
}

async fn write_all(client: &mut Conn, changes: &[Change], device_id: &str) -> RemoteResult<()> {
    for c in changes {
        let t = table(&c.entity)?;
        let sql = match c.op {
            Op::Upsert => format!(
                "MERGE {t} WITH (HOLDLOCK) AS t USING (SELECT @P1 AS id) AS s ON t.id = s.id \
                 WHEN MATCHED AND t.source_seq <= @P4 THEN UPDATE SET data = @P2, updated_at = @P3, is_deleted = 0, source_seq = @P4 \
                 WHEN NOT MATCHED THEN INSERT (id, data, updated_at, is_deleted, source_seq) VALUES (@P1, @P2, @P3, 0, @P4);"
            ),
            Op::Delete => format!(
                "MERGE {t} WITH (HOLDLOCK) AS t USING (SELECT @P1 AS id) AS s ON t.id = s.id \
                 WHEN MATCHED AND t.source_seq <= @P4 THEN UPDATE SET updated_at = @P3, is_deleted = 1, source_seq = @P4 \
                 WHEN NOT MATCHED THEN INSERT (id, data, updated_at, is_deleted, source_seq) VALUES (@P1, @P2, @P3, 1, @P4);"
            ),
        };
        let data = c.payload.to_string();
        client
            .execute(
                sql,
                &[&c.row_id.as_str(), &data.as_str(), &c.at.as_str(), &c.seq],
            )
            .await
            .map_err(err)?;
    }
    let now = crate::now_rfc3339();
    client
        .execute(
            format!(
                "MERGE {META_TABLE} WITH (HOLDLOCK) AS t USING (SELECT @P1 AS device_id) AS s ON t.device_id = s.device_id \
                 WHEN MATCHED THEN UPDATE SET last_seq = CASE WHEN t.last_seq > @P2 THEN t.last_seq ELSE @P2 END, updated_at = @P3 \
                 WHEN NOT MATCHED THEN INSERT (device_id, last_seq, updated_at) VALUES (@P1, @P2, @P3);"
            ),
            &[&device_id, &max_seq(changes), &now.as_str()],
        )
        .await
        .map_err(err)?;
    Ok(())
}

impl RemoteAdapter for MssqlAdapter {
    fn test(&self) -> RemoteResult<String> {
        let rt = runtime()?;
        let mut client = self.client()?;
        rt.block_on(async {
            let row = client
                .simple_query("SELECT @@VERSION")
                .await
                .map_err(err)?
                .into_row()
                .await
                .map_err(err)?;
            Ok(row
                .and_then(|r| r.get::<&str, _>(0).map(str::to_string))
                .unwrap_or_default())
        })
    }

    fn ensure_entity(&self, entity: &str) -> RemoteResult<()> {
        let t = table(entity)?;
        let rt = runtime()?;
        let mut client = self.client()?;
        let sql = format!(
            "IF OBJECT_ID(N'{t}', N'U') IS NULL CREATE TABLE {t} (id NVARCHAR(191) NOT NULL PRIMARY KEY, \
             data NVARCHAR(MAX) NOT NULL, updated_at NVARCHAR(64) NOT NULL, is_deleted BIT NOT NULL, source_seq BIGINT NOT NULL); \
             IF OBJECT_ID(N'{META_TABLE}', N'U') IS NULL CREATE TABLE {META_TABLE} (device_id NVARCHAR(191) NOT NULL PRIMARY KEY, \
             last_seq BIGINT NOT NULL, updated_at NVARCHAR(64) NOT NULL);"
        );
        rt.block_on(async {
            client
                .simple_query(sql)
                .await
                .map_err(err)?
                .into_results()
                .await
                .map_err(err)
                .map(|_| ())
        })
    }

    fn apply_batch(&self, changes: &[Change]) -> RemoteResult<()> {
        let rt = runtime()?;
        let mut client = self.client()?;
        let device_id = self.device_id.clone();
        rt.block_on(async {
            client
                .simple_query("BEGIN TRANSACTION")
                .await
                .map_err(err)?
                .into_results()
                .await
                .map_err(err)?;
            match write_all(&mut client, changes, &device_id).await {
                Ok(()) => {
                    client
                        .simple_query("COMMIT TRANSACTION")
                        .await
                        .map_err(err)?
                        .into_results()
                        .await
                        .map_err(err)?;
                    Ok(())
                }
                Err(e) => {
                    if let Ok(s) = client
                        .simple_query("IF @@TRANCOUNT > 0 ROLLBACK TRANSACTION")
                        .await
                    {
                        let _ = s.into_results().await;
                    }
                    Err(e)
                }
            }
        })
    }
}
