//! Secret storage for connection URLs.
//!
//! The primary store is the OS keychain (Windows Credential Manager, macOS
//! Keychain, Linux kernel keyring) through the `keyring` crate.
//! Fallback: when the keychain is not available, the engine keeps the URL in
//! memory only. It never writes the password to a file. The connection status
//! tells the user to enter the URL again after a restart.

use std::collections::HashMap;
use std::sync::Mutex;

/// The keychain service name.
pub const SERVICE: &str = "rasidu-sync";

/// A store for one secret for each connection id.
pub trait SecretStore: Send + Sync {
    fn set(&self, id: &str, secret: &str) -> Result<(), String>;
    fn get(&self, id: &str) -> Result<Option<String>, String>;
    fn delete(&self, id: &str) -> Result<(), String>;
}

/// The OS keychain.
pub struct KeyringStore;

impl SecretStore for KeyringStore {
    fn set(&self, id: &str, secret: &str) -> Result<(), String> {
        keyring::Entry::new(SERVICE, id)
            .and_then(|e| e.set_password(secret))
            .map_err(|e| e.to_string())
    }
    fn get(&self, id: &str) -> Result<Option<String>, String> {
        match keyring::Entry::new(SERVICE, id).and_then(|e| e.get_password()) {
            Ok(s) => Ok(Some(s)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(e) => Err(e.to_string()),
        }
    }
    fn delete(&self, id: &str) -> Result<(), String> {
        match keyring::Entry::new(SERVICE, id).and_then(|e| e.delete_credential()) {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(e) => Err(e.to_string()),
        }
    }
}

/// A store in process memory. The engine uses it as the fallback, and tests use it.
#[derive(Default)]
pub struct MemoryStore {
    map: Mutex<HashMap<String, String>>,
}

impl SecretStore for MemoryStore {
    fn set(&self, id: &str, secret: &str) -> Result<(), String> {
        self.map
            .lock()
            .map_err(|_| "lock".to_string())?
            .insert(id.into(), secret.into());
        Ok(())
    }
    fn get(&self, id: &str) -> Result<Option<String>, String> {
        Ok(self
            .map
            .lock()
            .map_err(|_| "lock".to_string())?
            .get(id)
            .cloned())
    }
    fn delete(&self, id: &str) -> Result<(), String> {
        self.map.lock().map_err(|_| "lock".to_string())?.remove(id);
        Ok(())
    }
}
