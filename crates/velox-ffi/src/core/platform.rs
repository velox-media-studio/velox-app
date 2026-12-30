//! Services the app implements: the credential store and local folder access.
//!
//! Anything a callback throws becomes an ordinary error; a panic crossing the
//! boundary is caught.

use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::Path;
use std::sync::Arc;

use velox_protocol::{FileSystem, LocalFileSystem};
use velox_sources::{
    AddressErrorCode, LocalRoot, LocalRootGuard, LocalRoots, Secret, SecretStore, SecretStoreError,
    SourceError,
};

/// Error thrown by the app's credential store.
#[derive(Debug, thiserror::Error, uniffi::Error)]
pub enum FfiSecretStoreError {
    /// The device is locked; try again after it is unlocked.
    #[error("credential store is locked")]
    Locked,
    /// The store is missing or denies access.
    #[error("credential store is unavailable")]
    Unavailable,
    #[error("credential store operation failed")]
    Failed,
}

impl From<uniffi::UnexpectedUniFFICallbackError> for FfiSecretStoreError {
    fn from(_: uniffi::UnexpectedUniFFICallbackError) -> Self {
        Self::Failed
    }
}

/// Credential store, backed by the keychain or keystore. Calls may block.
#[uniffi::export(callback_interface)]
pub trait FfiSecretStore: Send + Sync {
    /// Returns `None` when nothing is stored under `reference`.
    fn load(&self, reference: String) -> Result<Option<String>, FfiSecretStoreError>;
    fn save(&self, reference: String, secret: String) -> Result<(), FfiSecretStoreError>;
    fn delete(&self, reference: String) -> Result<(), FfiSecretStoreError>;
    /// Every reference currently stored for this app.
    fn list(&self) -> Result<Vec<String>, FfiSecretStoreError>;
}

/// Error thrown while resolving a local folder.
#[derive(Debug, thiserror::Error, uniffi::Error)]
pub enum FfiLocalRootError {
    /// The app no longer has access to the folder.
    #[error("permission denied")]
    PermissionDenied,
    /// The folder is gone or its volume is not mounted.
    #[error("folder not found")]
    NotFound,
    #[error("folder could not be opened")]
    Failed,
}

impl From<uniffi::UnexpectedUniFFICallbackError> for FfiLocalRootError {
    fn from(_: uniffi::UnexpectedUniFFICallbackError) -> Self {
        Self::Failed
    }
}

/// A granted folder: its current absolute path and the token that returns the
/// grant.
#[derive(uniffi::Record)]
pub struct FfiLocalRoot {
    pub token: String,
    pub path: String,
}

/// Turns the app's opaque local addresses (for example `documents:` or
/// `bookmark:42`) into real folders. Paths are never stored because they can
/// change between app updates.
#[uniffi::export(callback_interface)]
pub trait FfiLocalRoots: Send + Sync {
    fn resolve(&self, address: String) -> Result<FfiLocalRoot, FfiLocalRootError>;
    /// Called once for every successful `resolve` when the folder is no
    /// longer in use. Do not call back into the core from here.
    fn release(&self, token: String);
}

pub(crate) struct SecretStoreAdapter(pub(crate) Box<dyn FfiSecretStore>);

fn guarded_store<T>(
    call: impl FnOnce() -> Result<T, FfiSecretStoreError>,
) -> Result<T, SecretStoreError> {
    match catch_unwind(AssertUnwindSafe(call)) {
        Ok(Ok(value)) => Ok(value),
        Ok(Err(FfiSecretStoreError::Locked)) => Err(SecretStoreError::Locked),
        Ok(Err(FfiSecretStoreError::Unavailable)) => Err(SecretStoreError::Unavailable),
        Ok(Err(FfiSecretStoreError::Failed)) | Err(_) => {
            Err(SecretStoreError::Other("callback failed".into()))
        }
    }
}

impl SecretStore for SecretStoreAdapter {
    fn load(&self, reference: &str) -> Result<Option<Secret>, SecretStoreError> {
        guarded_store(|| self.0.load(reference.to_string())).map(|value| value.map(Secret::new))
    }

    fn save(&self, reference: &str, secret: &Secret) -> Result<(), SecretStoreError> {
        guarded_store(|| {
            self.0
                .save(reference.to_string(), secret.expose().to_string())
        })
    }

    fn delete(&self, reference: &str) -> Result<(), SecretStoreError> {
        guarded_store(|| self.0.delete(reference.to_string()))
    }

    fn list(&self) -> Result<Vec<String>, SecretStoreError> {
        guarded_store(|| self.0.list())
    }
}

pub(crate) struct LocalRootsAdapter(pub(crate) Arc<dyn FfiLocalRoots>);

impl LocalRoots for LocalRootsAdapter {
    fn resolve(&self, address: &str) -> Result<LocalRoot, SourceError> {
        let resolved = catch_unwind(AssertUnwindSafe(|| self.0.resolve(address.to_string())))
            .unwrap_or(Err(FfiLocalRootError::Failed));
        let root = resolved.map_err(|error| match error {
            FfiLocalRootError::PermissionDenied => SourceError::PermissionDenied { account: None },
            FfiLocalRootError::NotFound => SourceError::NotFound,
            FfiLocalRootError::Failed => SourceError::Other,
        })?;
        let roots = Arc::clone(&self.0);
        let token = root.token;
        let guard = LocalRootGuard::new(move || {
            if catch_unwind(AssertUnwindSafe(|| roots.release(token))).is_err() {
                tracing::error!("local root release callback panicked");
            }
        });
        let path = Path::new(&root.path);
        if !path.is_absolute() {
            // Dropping the guard hands the grant back.
            return Err(SourceError::InvalidAddress {
                code: AddressErrorCode::InvalidPath,
            });
        }
        let fs: Arc<dyn FileSystem> = Arc::new(LocalFileSystem::new(path));
        Ok(LocalRoot {
            fs,
            real_path: Some(path.to_path_buf()),
            guard: Some(guard),
        })
    }
}
