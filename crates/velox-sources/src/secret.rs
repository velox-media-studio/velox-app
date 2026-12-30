use std::collections::HashSet;
use std::fmt;
use std::sync::{Arc, Mutex};

use tokio::task::spawn_blocking;

use crate::error::SourceError;

/// In-memory secret value. Debug output is redacted and the bytes are zeroed
/// on drop.
pub struct Secret {
    bytes: Vec<u8>,
}

impl Secret {
    pub fn new(value: impl Into<String>) -> Self {
        Self {
            bytes: value.into().into_bytes(),
        }
    }

    pub fn empty() -> Self {
        Self { bytes: Vec::new() }
    }

    pub fn is_empty(&self) -> bool {
        self.bytes.is_empty()
    }

    pub fn expose(&self) -> &str {
        std::str::from_utf8(&self.bytes).unwrap_or("")
    }
}

impl Clone for Secret {
    fn clone(&self) -> Self {
        Self {
            bytes: self.bytes.clone(),
        }
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("<redacted>")
    }
}

impl fmt::Display for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("<redacted>")
    }
}

impl Drop for Secret {
    fn drop(&mut self) {
        for byte in &mut self.bytes {
            unsafe { std::ptr::write_volatile(byte, 0) };
        }
        self.bytes.clear();
    }
}

/// Error from the platform credential store. Never carries secret values.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SecretStoreError {
    /// The device is locked and credentials cannot be read right now.
    Locked,
    /// The credential store is unavailable or denied access.
    Unavailable,
    /// Any other platform failure.
    Other(String),
}

impl fmt::Display for SecretStoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SecretStoreError::Locked => f.write_str("credential store is locked"),
            SecretStoreError::Unavailable => f.write_str("credential store is unavailable"),
            SecretStoreError::Other(_) => f.write_str("credential store operation failed"),
        }
    }
}

impl std::error::Error for SecretStoreError {}

/// Blocking platform credential store implemented by the native layer.
pub trait SecretStore: Send + Sync {
    fn load(&self, reference: &str) -> Result<Option<Secret>, SecretStoreError>;
    fn save(&self, reference: &str, secret: &Secret) -> Result<(), SecretStoreError>;
    fn delete(&self, reference: &str) -> Result<(), SecretStoreError>;
    fn list(&self) -> Result<Vec<String>, SecretStoreError>;
}

pub const SECRET_REFERENCE_PREFIX: &str = "velox.source.";

pub fn new_secret_reference() -> String {
    format!("{SECRET_REFERENCE_PREFIX}{}", uuid::Uuid::new_v4().simple())
}

fn map_store_error(err: SecretStoreError) -> SourceError {
    match err {
        SecretStoreError::Locked => SourceError::KeychainLocked,
        SecretStoreError::Unavailable | SecretStoreError::Other(_) => {
            SourceError::KeychainUnavailable
        }
    }
}

fn join_error<T>(
    result: Result<Result<T, SecretStoreError>, tokio::task::JoinError>,
) -> Result<T, SourceError> {
    match result {
        Ok(Ok(value)) => Ok(value),
        Ok(Err(err)) => Err(map_store_error(err)),
        Err(_) => Err(SourceError::KeychainUnavailable),
    }
}

/// Async wrapper that runs every blocking store call on the blocking pool and
/// tracks references currently being created so orphan cleanup leaves them.
#[derive(Clone)]
pub struct SecretService {
    store: Arc<dyn SecretStore>,
    pending: Arc<Mutex<HashSet<String>>>,
}

pub struct PendingSecretGuard {
    reference: String,
    pending: Arc<Mutex<HashSet<String>>>,
}

impl Drop for PendingSecretGuard {
    fn drop(&mut self) {
        if let Ok(mut set) = self.pending.lock() {
            set.remove(&self.reference);
        }
    }
}

impl SecretService {
    pub fn new(store: Arc<dyn SecretStore>) -> Self {
        Self {
            store,
            pending: Arc::new(Mutex::new(HashSet::new())),
        }
    }

    pub fn mark_pending(&self, reference: &str) -> PendingSecretGuard {
        if let Ok(mut set) = self.pending.lock() {
            set.insert(reference.to_string());
        }
        PendingSecretGuard {
            reference: reference.to_string(),
            pending: Arc::clone(&self.pending),
        }
    }

    pub async fn load(&self, reference: &str) -> Result<Option<Secret>, SourceError> {
        let store = Arc::clone(&self.store);
        let reference = reference.to_string();
        let result = spawn_blocking(move || store.load(&reference)).await;
        join_error(result)
    }

    pub async fn save(&self, reference: &str, secret: &Secret) -> Result<(), SourceError> {
        let store = Arc::clone(&self.store);
        let reference = reference.to_string();
        let secret = secret.clone();
        let result = spawn_blocking(move || store.save(&reference, &secret)).await;
        join_error(result)
    }

    pub async fn delete(&self, reference: &str) -> Result<(), SourceError> {
        let store = Arc::clone(&self.store);
        let reference = reference.to_string();
        let result = spawn_blocking(move || store.delete(&reference)).await;
        join_error(result)
    }

    pub async fn list(&self) -> Result<Vec<String>, SourceError> {
        let store = Arc::clone(&self.store);
        let result = spawn_blocking(move || store.list()).await;
        join_error(result)
    }

    pub fn pending_snapshot(&self) -> HashSet<String> {
        self.pending
            .lock()
            .map(|set| set.clone())
            .unwrap_or_default()
    }

    /// Deletes `velox.source.*` entries from a previously listed keychain
    /// snapshot that are neither in `active_references` nor in `pending`.
    pub async fn remove_orphans_from(
        &self,
        all_references: Vec<String>,
        active_references: &[String],
        pending: &HashSet<String>,
    ) -> Result<usize, SourceError> {
        let active: HashSet<&str> = active_references.iter().map(String::as_str).collect();
        let mut removed = 0usize;
        let mut first_error = None;
        for reference in all_references {
            if !reference.starts_with(SECRET_REFERENCE_PREFIX) {
                continue;
            }
            if active.contains(reference.as_str()) || pending.contains(&reference) {
                continue;
            }
            match self.delete(&reference).await {
                Ok(()) => removed += 1,
                Err(error) => {
                    if first_error.is_none() {
                        first_error = Some(error);
                    }
                }
            }
        }
        match first_error {
            Some(error) => Err(error),
            None => Ok(removed),
        }
    }
}

/// In-memory store useful for tests and previews.
#[derive(Default)]
pub struct MemorySecretStore {
    entries: Mutex<std::collections::HashMap<String, Secret>>,
    fail_load: Mutex<Option<SecretStoreError>>,
    fail_save: Mutex<Option<SecretStoreError>>,
    fail_delete: Mutex<Option<SecretStoreError>>,
    fail_list: Mutex<Option<SecretStoreError>>,
}

impl MemorySecretStore {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    pub fn set_fail_load(&self, error: Option<SecretStoreError>) {
        *self.fail_load.lock().unwrap() = error;
    }
    pub fn set_fail_save(&self, error: Option<SecretStoreError>) {
        *self.fail_save.lock().unwrap() = error;
    }
    pub fn set_fail_delete(&self, error: Option<SecretStoreError>) {
        *self.fail_delete.lock().unwrap() = error;
    }
    pub fn set_fail_list(&self, error: Option<SecretStoreError>) {
        *self.fail_list.lock().unwrap() = error;
    }
    pub fn get(&self, reference: &str) -> Option<String> {
        self.entries
            .lock()
            .unwrap()
            .get(reference)
            .map(|secret| secret.expose().to_string())
    }
    pub fn len(&self) -> usize {
        self.entries.lock().unwrap().len()
    }
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
    pub fn keys(&self) -> Vec<String> {
        self.entries.lock().unwrap().keys().cloned().collect()
    }
}

impl SecretStore for MemorySecretStore {
    fn load(&self, reference: &str) -> Result<Option<Secret>, SecretStoreError> {
        if let Some(err) = self.fail_load.lock().unwrap().clone() {
            return Err(err);
        }
        Ok(self.entries.lock().unwrap().get(reference).cloned())
    }

    fn save(&self, reference: &str, secret: &Secret) -> Result<(), SecretStoreError> {
        if let Some(err) = self.fail_save.lock().unwrap().clone() {
            return Err(err);
        }
        self.entries
            .lock()
            .unwrap()
            .insert(reference.to_string(), secret.clone());
        Ok(())
    }

    fn delete(&self, reference: &str) -> Result<(), SecretStoreError> {
        if let Some(err) = self.fail_delete.lock().unwrap().clone() {
            return Err(err);
        }
        self.entries.lock().unwrap().remove(reference);
        Ok(())
    }

    fn list(&self) -> Result<Vec<String>, SecretStoreError> {
        if let Some(err) = self.fail_list.lock().unwrap().clone() {
            return Err(err);
        }
        Ok(self.entries.lock().unwrap().keys().cloned().collect())
    }
}
