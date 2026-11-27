//! MongoDB adapter (`mongodb` crate, rustls TLS, private runtime).
//! A standalone MongoDB server has no multi-document transactions. Each write is
//! idempotent, and the meta document is written last.

use super::{max_seq, runtime, table, RemoteAdapter, RemoteError, RemoteResult, META_TABLE};
use crate::change::{Change, Op};
use mongodb::bson::{doc, Bson, Document};

pub struct MongoAdapter {
    db: mongodb::Database,
    device_id: String,
}

fn err(e: mongodb::error::Error) -> RemoteError {
    use mongodb::error::ErrorKind;
    match *e.kind {
        ErrorKind::Io(_)
        | ErrorKind::ServerSelection { .. }
        | ErrorKind::ConnectionPoolCleared { .. } => RemoteError::Transient(e.to_string()),
        _ => RemoteError::classify(e.to_string()),
    }
}

fn is_duplicate_key(e: &mongodb::error::Error) -> bool {
    e.to_string().contains("E11000")
}

impl MongoAdapter {
    pub fn connect(url: &str, device_id: &str) -> RemoteResult<MongoAdapter> {
        let rt = runtime()?;
        let client = rt
            .block_on(mongodb::Client::with_uri_str(url))
            .map_err(|e| RemoteError::Permanent(format!("URL: {e}")))?;
        let db = client
            .default_database()
            .unwrap_or_else(|| client.database("rasidu"));
        Ok(MongoAdapter {
            db,
            device_id: device_id.to_string(),
        })
    }
}

impl RemoteAdapter for MongoAdapter {
    fn test(&self) -> RemoteResult<String> {
        let rt = runtime()?;
        let info = rt
            .block_on(async { self.db.run_command(doc! { "buildInfo": 1 }).await })
            .map_err(err)?;
        Ok(format!(
            "MongoDB {}",
            info.get_str("version").unwrap_or("unknown")
        ))
    }

    fn ensure_entity(&self, entity: &str) -> RemoteResult<()> {
        // MongoDB creates a collection on the first write. Only check the name here.
        table(entity).map(|_| ())
    }

    fn apply_batch(&self, changes: &[Change]) -> RemoteResult<()> {
        let rt = runtime()?;
        rt.block_on(async {
            for c in changes {
                let coll = self.db.collection::<Document>(&table(&c.entity)?);
                let filter = doc! { "_id": &c.row_id, "source_seq": { "$lte": c.seq } };
                let set = match c.op {
                    Op::Upsert => {
                        let data = mongodb::bson::to_bson(&c.payload).map_err(|e| RemoteError::Permanent(e.to_string()))?;
                        doc! { "$set": { "data": data, "updated_at": &c.at, "is_deleted": false, "source_seq": c.seq } }
                    }
                    Op::Delete => doc! {
                        "$set": { "updated_at": &c.at, "is_deleted": true, "source_seq": c.seq },
                        "$setOnInsert": { "data": Bson::Document(Document::new()) },
                    },
                };
                match coll.update_one(filter, set).upsert(true).await {
                    Ok(_) => {}
                    // The row exists with a higher source_seq. Keep the newer row.
                    Err(e) if is_duplicate_key(&e) => {}
                    Err(e) => return Err(err(e)),
                }
            }
            let meta = self.db.collection::<Document>(META_TABLE);
            meta.update_one(
                doc! { "_id": &self.device_id },
                doc! { "$max": { "last_seq": max_seq(changes) }, "$set": { "updated_at": crate::now_rfc3339() } },
            )
            .upsert(true)
            .await
            .map_err(err)?;
            Ok(())
        })
    }
}
