//! Sync wiring. This is the only place that makes the sync engine.

use std::path::Path;
use std::sync::{Arc, OnceLock};

use rasidu_api::SyncControl;
use rasidu_sync::SyncEngine;

/// Fallback. All methods return `ApiError::NotImplemented`.
pub struct NullSync;
impl SyncControl for NullSync {}

static ENGINE: OnceLock<Arc<SyncEngine>> = OnceLock::new();

/// Makes the sync control and starts the scheduler.
/// Returns the control and `true` if the real engine is in use.
pub fn make_sync(data_db: &Path, sync_db: &Path) -> (Arc<dyn SyncControl>, bool) {
    match SyncEngine::open(data_db, sync_db) {
        Ok(engine) => {
            let engine = Arc::new(engine);
            engine.start_scheduler();
            let _ = ENGINE.set(engine.clone());
            (engine, true)
        }
        Err(_) => (Arc::new(NullSync), false),
    }
}

/// Stops the scheduler. Call this when the app exits.
pub fn stop() {
    if let Some(engine) = ENGINE.get() {
        engine.stop();
    }
}
