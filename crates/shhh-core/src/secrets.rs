//! Where tokens and session blobs live. The app backs this with the OS keychain (Rune's
//! `Credentials::system()`); tests use [`MemorySecrets`]. Nothing secret is ever written to the
//! database, logs or config files.

use std::collections::HashMap;
use std::sync::Mutex;

/// Keyed by account id. Every call may block (a keychain unlock prompt), so the engine calls it
/// off the async workers.
pub trait SecretStore: Send + Sync {
    fn get(&self, key: &str) -> Result<Option<Vec<u8>>, String>;
    fn put(&self, key: &str, secret: &[u8]) -> Result<(), String>;
    fn delete(&self, key: &str) -> Result<(), String>;
}

#[derive(Default)]
pub struct MemorySecrets(Mutex<HashMap<String, Vec<u8>>>);

impl SecretStore for MemorySecrets {
    fn get(&self, key: &str) -> Result<Option<Vec<u8>>, String> {
        Ok(self.0.lock().unwrap().get(key).cloned())
    }

    fn put(&self, key: &str, secret: &[u8]) -> Result<(), String> {
        self.0.lock().unwrap().insert(key.to_owned(), secret.to_vec());
        Ok(())
    }

    fn delete(&self, key: &str) -> Result<(), String> {
        self.0.lock().unwrap().remove(key);
        Ok(())
    }
}
