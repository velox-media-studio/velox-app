mod attachments;
mod category;
mod choices;
pub use choices::FileBars;
mod folder;
mod folders;
mod group_apply;
mod home;
mod image_cache;
mod images;
mod library;
mod links;
mod media;
mod media_info;
mod overview;
mod playlist;
mod progress;
mod quality;
mod readings;
mod rematch;
mod review;
mod schema;
mod search;
mod search_index;
mod search_terms;
mod sections;
mod selection;
mod server_signal;
mod set_aside;
mod sort;
mod sources;
mod sync;
mod tracks;
mod usage;
mod util;
mod variants;
mod visibility;
mod wal;
mod wall_filter;
mod watched_paths;

pub use media::{
    LocalPlayed, ServerEntry, ServerFile, ServerImageRef, ServerPageReport, ServerPlayed,
    ServerProgressRow, ServerStateWrite,
};

pub use group_apply::{GroupApply, GroupLinkWrite, ShowByName};
pub use image_cache::{CacheTarget, CachedFile};
pub use media_info::{MediaInfoResult, MediaInfoTarget};
pub use playlist::{
    choose_playlist_file, FileProfile, PlaylistEpisode, PlaylistFile, PlaylistMovie, PlaylistShow,
};
pub use rematch::{
    CustomCover, CustomFilm, ManualDecision, ManualMatch, MatchedFile, Rematch, RematchUndo,
};
pub use search::SearchTicket;
pub use sort::natural_sort_key;
pub use sources::{
    is_sensitive_option_key, DiscardResult, FastHashMap, FastHashSet, FinishScanOptions,
    ScanGuardInfo, ScanSnapshot, SnapshotMatch,
};
pub use sync::{
    SentRecord, StoredRecord, SyncChange, SyncDevice, SyncHook, SyncOutcome, SyncRecord,
    SyncSummary, SyncSwitches, SyncedCredential,
};
pub use usage::{database_files, database_usage, DatabaseUsage, TableUsage};

#[cfg(test)]
mod tests;

use crate::util::current_revision;
use rusqlite::{config::DbConfig, Connection, OpenFlags};
use std::ops::{Deref, DerefMut};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

type RevisionListener = Arc<dyn Fn(u64) + Send + Sync>;
use std::time::Duration;
use thiserror::Error;

/// How long the write connection waits for a lock.
const BUSY_TIMEOUT: Duration = Duration::from_secs(5);

/// Errors returned by the library database.
#[derive(Debug, Error)]
pub enum StorageError {
    #[error("sqlite error: {0}")]
    Sql(#[from] rusqlite::Error),
    #[error("a newer search replaced this one")]
    Superseded,
    #[error("database lock poisoned")]
    LockPoisoned,
    #[error("database schema version {found} is newer than supported version {supported}")]
    UnsupportedSchemaVersion { found: i64, supported: i64 },
    #[error("invalid state: {0}")]
    InvalidState(String),
    #[error("invalid data: {0}")]
    InvalidData(String),
    #[error("source already exists: {id}")]
    DuplicateSource { id: u64 },
    #[error("{entity} {id} not found")]
    NotFound { entity: &'static str, id: u64 },
}

impl StorageError {
    /// True for errors that must stop the whole run instead of skipping one
    /// group (disk full, corrupt database, I/O failure).
    pub fn is_fatal(&self) -> bool {
        matches!(
            self,
            StorageError::Sql(rusqlite::Error::SqliteFailure(error, _))
                if matches!(
                    error.code,
                    rusqlite::ErrorCode::DiskFull
                        | rusqlite::ErrorCode::DatabaseCorrupt
                        | rusqlite::ErrorCode::SystemIoFailure
                        | rusqlite::ErrorCode::NotADatabase
                        | rusqlite::ErrorCode::ReadOnly
                )
        )
    }

    /// True when SQLite reported a busy or locked database.
    pub fn is_busy(&self) -> bool {
        matches!(
            self,
            StorageError::Sql(rusqlite::Error::SqliteFailure(error, _))
                if matches!(
                    error.code,
                    rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked
                )
        )
    }
}

/// Guard for the dedicated write connection.
///
/// Reports revision changes after the SQLite connection guard has been
/// released, so listeners never run while a database lock is held.
pub(crate) struct WriteConn<'a> {
    db: &'a VeloxDatabase,
    guard: Option<MutexGuard<'a, Connection>>,
}

impl Deref for WriteConn<'_> {
    type Target = Connection;

    fn deref(&self) -> &Connection {
        self.guard.as_ref().expect("write connection present")
    }
}

impl DerefMut for WriteConn<'_> {
    fn deref_mut(&mut self) -> &mut Connection {
        self.guard.as_mut().expect("write connection present")
    }
}

impl Drop for WriteConn<'_> {
    fn drop(&mut self) {
        const SLOW_DROP_MS: u128 = 100;
        let started = std::time::Instant::now();
        let mut server = None;
        let (revision, sync) = {
            let guard = self.guard.take();
            match guard.as_ref() {
                Some(connection) => {
                    let search_started = std::time::Instant::now();
                    // Rows changed while the guard was held get their search keys.
                    if let Err(error) = search_index::flush_search_keys(connection) {
                        tracing::warn!(%error, "search keys were not updated");
                    }
                    let search_ms = search_started.elapsed().as_millis();
                    // And records that waited for new files are written to them.
                    if let Err(error) = sync::apply_arrivals(connection) {
                        tracing::warn!(%error, "synced records were not applied");
                    }
                    let revision = current_revision(connection).ok();
                    let sync = self.db.sync_signal.after_write(connection);
                    server = self.db.server_signal.after_write();
                    let wal_started = std::time::Instant::now();
                    self.db.wal_limit.apply(connection, BUSY_TIMEOUT);
                    let wal_ms = wal_started.elapsed().as_millis();
                    let total_ms = started.elapsed().as_millis();
                    if total_ms >= SLOW_DROP_MS {
                        tracing::debug!(
                            total_ms,
                            search_ms,
                            wal_ms,
                            "slow write connection maintenance on drop"
                        );
                    }
                    (revision, sync)
                }
                None => (None, None),
            }
        };
        if let Some(revision) = revision {
            self.db.report_revision(revision);
        }
        if let Some(hook) = server {
            hook();
        }
        if let Some((hook, change)) = sync {
            hook(change);
        }
    }
}

/// Local media library database.
///
/// File locators, folder paths and cached image paths are stored as
/// source-relative paths using `/` separators; absolute paths, backslashes,
/// drive prefixes and `.`/`..` segments are rejected at the API boundary.
///
/// All methods are synchronous and block while SQLite performs disk I/O.
/// Do not call them from a UI thread; move calls to a worker thread or executor.
/// A dedicated write connection and a dedicated read connection are used so
/// reads can proceed while a scan is writing in WAL mode.
pub struct VeloxDatabase {
    pub(crate) write: Mutex<Connection>,
    pub(crate) read: [std::sync::Arc<Mutex<Connection>>; 2],
    read_next: AtomicU64,
    /// Kept apart so artwork lookups never wait behind a long library query.
    image_read: Mutex<Connection>,
    /// Search has its own, so a long query never delays the other reads.
    search_read: Mutex<Connection>,
    latest_search: Arc<AtomicU64>,
    revision_listener: Mutex<Option<RevisionListener>>,
    last_reported_revision: AtomicU64,
    wal_limit: wal::WalLimit,
    single_connection: bool,
    pub(crate) sync_signal: sync::SyncSignal,
    pub(crate) server_signal: Arc<server_signal::ServerSignal>,
}

static MEMORY_COUNTER: AtomicU64 = AtomicU64::new(0);

impl VeloxDatabase {
    /// Opens or initializes the library database at `path`, applying migrations.
    ///
    /// A database made by a build from before the first release is replaced by a
    /// new one that takes over its rows. The old one is renamed and kept beside
    /// it. If the rows cannot be taken over, the new database starts empty.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn open(path: impl AsRef<Path>) -> Result<Self, StorageError> {
        let path = path.as_ref();
        let memory = path.to_string_lossy() == ":memory:";
        let memory_uri = if memory {
            let id = MEMORY_COUNTER.fetch_add(1, Ordering::Relaxed);
            Some(format!(
                "file:velox_mem_{}_{}?mode=memory&cache=shared",
                std::process::id(),
                id
            ))
        } else {
            None
        };

        if !memory {
            set_aside::set_aside_if_stale(path)?;
        }

        let mut write = if let Some(uri) = &memory_uri {
            open_uri(uri)?
        } else {
            Connection::open(path)?
        };
        write.busy_timeout(BUSY_TIMEOUT)?;
        keep_plans_stable(&write)?;

        // Check the schema version before any pragma that could modify the file.
        let found: i64 = write.query_row("PRAGMA user_version", [], |row| row.get(0))?;
        if found > schema::CURRENT_SCHEMA_VERSION {
            return Err(StorageError::UnsupportedSchemaVersion {
                found,
                supported: schema::CURRENT_SCHEMA_VERSION,
            });
        }

        write.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA synchronous = NORMAL;
             PRAGMA foreign_keys = ON;
             PRAGMA recursive_triggers = ON;
             PRAGMA temp_store = MEMORY;
             PRAGMA cache_size = -32768;",
        )?;
        // A restarted log gives back what it grew past the limit.
        write.execute_batch(&format!("PRAGMA journal_size_limit = {}", wal::LIMIT_BYTES))?;
        schema::migrate(&mut write)?;
        write.execute_batch("PRAGMA foreign_keys = ON;")?;
        let server_signal = Arc::new(server_signal::ServerSignal::default());
        server_signal.watch(&mut write)?;

        let open_read = || -> Result<Connection, StorageError> {
            let read = if let Some(uri) = &memory_uri {
                open_uri(uri)?
            } else {
                Connection::open(path)?
            };
            read.busy_timeout(Duration::from_secs(5))?;
            keep_plans_stable(&read)?;
            read.execute_batch(
                "PRAGMA foreign_keys = ON;
                 PRAGMA recursive_triggers = ON;
                 PRAGMA temp_store = MEMORY;
                 PRAGMA cache_size = -32768;",
            )?;
            read.execute_batch("PRAGMA query_only = ON;")?;
            Ok(read)
        };
        let read = [
            std::sync::Arc::new(Mutex::new(open_read()?)),
            std::sync::Arc::new(Mutex::new(open_read()?)),
        ];

        let image_read = Mutex::new(open_read()?);
        let search_read = open_read()?;
        // A search reads most of the key tables. Mapping the file spares it
        // copying every page again after each write.
        search_read.execute_batch("PRAGMA mmap_size = 268435456;")?;
        let search_read = Mutex::new(search_read);
        // Also covers rows left queued when the app stopped.
        search_index::flush_search_keys(&write)?;

        let revision = current_revision(&write)?;
        Ok(Self {
            image_read,
            search_read,
            latest_search: Arc::default(),
            write: Mutex::new(write),
            read,
            read_next: AtomicU64::new(0),
            revision_listener: Mutex::new(None),
            last_reported_revision: AtomicU64::new(revision),
            wal_limit: wal::WalLimit::default(),
            single_connection: memory,
            sync_signal: sync::SyncSignal::default(),
            server_signal,
        })
    }

    /// Registers one optional listener invoked after a write connection that
    /// changed the library revision has been released.
    pub fn set_revision_listener(&self, listener: Option<Arc<dyn Fn(u64) + Send + Sync>>) {
        if let Ok(mut guard) = self.revision_listener.lock() {
            *guard = listener;
        }
        if let Ok(read) = self.read_conn() {
            if let Ok(revision) = current_revision(&read) {
                self.last_reported_revision
                    .store(revision, Ordering::SeqCst);
            }
        }
    }

    fn report_revision(&self, revision: u64) {
        let previous = self
            .last_reported_revision
            .fetch_max(revision, Ordering::SeqCst);
        if revision <= previous {
            return;
        }
        // Another writer may advance the revision between fetch_max and this
        // load; notifying the maximum seen prevents older revisions from
        // arriving after newer ones.
        let latest = self.last_reported_revision.load(Ordering::SeqCst);
        let listener = self
            .revision_listener
            .lock()
            .ok()
            .and_then(|guard| guard.clone());
        if let Some(listener) = listener {
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| listener(latest)));
        }
    }

    pub(crate) fn write_conn(&self) -> Result<WriteConn<'_>, StorageError> {
        let guard = self.write.lock().map_err(|_| StorageError::LockPoisoned)?;
        Ok(WriteConn {
            db: self,
            guard: Some(guard),
        })
    }

    pub(crate) fn read_conn(&self) -> Result<MutexGuard<'_, Connection>, StorageError> {
        if self.single_connection {
            return self.write.lock().map_err(|_| StorageError::LockPoisoned);
        }
        let index = (self.read_next.fetch_add(1, Ordering::Relaxed) % 2) as usize;
        self.read[index]
            .lock()
            .map_err(|_| StorageError::LockPoisoned)
    }

    pub(crate) fn search_conn(&self) -> Result<MutexGuard<'_, Connection>, StorageError> {
        if self.single_connection {
            return self.write.lock().map_err(|_| StorageError::LockPoisoned);
        }
        self.search_read
            .lock()
            .map_err(|_| StorageError::LockPoisoned)
    }

    /// The connection for single-image lookups.
    pub(crate) fn image_read_conn(&self) -> Result<MutexGuard<'_, Connection>, StorageError> {
        if self.single_connection {
            return self.write.lock().map_err(|_| StorageError::LockPoisoned);
        }
        self.image_read
            .lock()
            .map_err(|_| StorageError::LockPoisoned)
    }
}

/// Plans queries without looking at the bound values. Otherwise SQLite
/// compiles many cached statements again on every use, because returning one
/// to the cache clears its bindings.
fn keep_plans_stable(connection: &Connection) -> rusqlite::Result<()> {
    connection.set_db_config(DbConfig::SQLITE_DBCONFIG_ENABLE_QPSG, true)?;
    Ok(())
}

fn open_uri(uri: &str) -> Result<Connection, StorageError> {
    let flags = OpenFlags::SQLITE_OPEN_READ_WRITE
        | OpenFlags::SQLITE_OPEN_CREATE
        | OpenFlags::SQLITE_OPEN_URI
        | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    Ok(Connection::open_with_flags(uri, flags)?)
}
