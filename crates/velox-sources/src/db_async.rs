//! Async wrappers around blocking SQLite operations.

use std::sync::Arc;
use std::time::Duration;

use velox_model::library::{LibraryFolderRule, RemovedSource, Source, SourceInput, SourceKind};
use velox_storage::{StorageError, VeloxDatabase};

use crate::error::SourceError;

async fn run_blocking<T, F>(db: Arc<VeloxDatabase>, op: F) -> Result<T, SourceError>
where
    T: Send + 'static,
    F: Fn(&VeloxDatabase) -> Result<T, StorageError> + Send + Sync + 'static,
{
    let op = Arc::new(op);
    for _ in 0..200 {
        let db_clone = Arc::clone(&db);
        let op = Arc::clone(&op);
        let result = tokio::task::spawn_blocking(move || op(&db_clone)).await;
        match result {
            Ok(Ok(value)) => return Ok(value),
            Ok(Err(error)) if error.is_busy() => {
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
            Ok(Err(error)) => return Err(error.into()),
            Err(_) => return Err(SourceError::Other),
        }
    }
    Err(SourceError::Storage("database is busy".into()))
}

/// The random string this installation's device ids are made from.
pub(crate) async fn install_id(db: Arc<VeloxDatabase>) -> Result<String, SourceError> {
    const KEY: &str = "media_server.install_id";
    let made = uuid::Uuid::new_v4().simple().to_string();
    run_blocking(db, move |db| {
        if let Some(kept) = db.get_setting(KEY)? {
            return Ok(kept);
        }
        db.set_setting(KEY, &made)?;
        Ok(made.clone())
    })
    .await
}

pub(crate) async fn get_source(
    db: Arc<VeloxDatabase>,
    source_id: u64,
) -> Result<Option<Source>, SourceError> {
    run_blocking(db, move |db| db.get_source(source_id)).await
}

pub(crate) async fn list_sources(db: Arc<VeloxDatabase>) -> Result<Vec<Source>, SourceError> {
    run_blocking(db, |db| db.list_sources()).await
}

pub(crate) async fn update_source(
    db: Arc<VeloxDatabase>,
    source_id: u64,
    input: SourceInput,
) -> Result<Source, SourceError> {
    run_blocking(db, move |db| db.update_source(source_id, &input)).await
}

pub(crate) async fn remove_source(
    db: Arc<VeloxDatabase>,
    source_id: u64,
) -> Result<Option<RemovedSource>, SourceError> {
    run_blocking(db, move |db| db.remove_source(source_id)).await
}

pub(crate) async fn remove_synced_source(
    db: Arc<VeloxDatabase>,
    source_id: u64,
) -> Result<Option<RemovedSource>, SourceError> {
    run_blocking(db, move |db| db.remove_synced_source(source_id)).await
}

/// Drops what browsing remembered of a source for search.
pub(crate) async fn forget_browsed(
    db: Arc<VeloxDatabase>,
    source_id: u64,
) -> Result<(), SourceError> {
    run_blocking(db, move |db| db.forget_browsed(source_id, "")).await
}

pub(crate) async fn set_source_available(
    db: Arc<VeloxDatabase>,
    source_id: u64,
    available: bool,
) -> Result<bool, SourceError> {
    run_blocking(db, move |db| db.set_source_available(source_id, available)).await
}

pub(crate) async fn set_source_last_connected_at(
    db: Arc<VeloxDatabase>,
    source_id: u64,
    epoch_sec: i64,
) -> Result<(), SourceError> {
    run_blocking(db, move |db| {
        db.set_source_last_connected_at(source_id, epoch_sec)
    })
    .await
}

pub(crate) async fn list_active_credential_refs(
    db: Arc<VeloxDatabase>,
) -> Result<Vec<String>, SourceError> {
    run_blocking(db, |db| db.list_active_credential_refs()).await
}

pub(crate) async fn find_active_source_by_address(
    db: Arc<VeloxDatabase>,
    kind: SourceKind,
    address: String,
) -> Result<Option<Source>, SourceError> {
    run_blocking(db, move |db| {
        db.find_active_source_by_address(kind, &address)
    })
    .await
}

pub(crate) async fn create_source_with_library_folders(
    db: Arc<VeloxDatabase>,
    input: SourceInput,
    rules: Vec<LibraryFolderRule>,
) -> Result<Source, SourceError> {
    run_blocking(db, move |db| {
        db.create_source_with_library_folders(&input, &rules)
    })
    .await
}
