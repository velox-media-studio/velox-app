#![allow(dead_code)]

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use bytes::Bytes;
use tokio::sync::mpsc;
use velox_model::library::{FolderKind, LibraryFolderRule, Source, SourceInput, SourceKind};
use velox_protocol::source::BoxFuture;
use velox_protocol::{DirEntries, DirEntry, EntryKind, FileSystem, MediaSource, ProtocolError};
use velox_sources::{
    BackendFactory, BackendSpec, BuiltFs, Clock, FakeClock, LoginMethod, SecretStore,
};
use velox_storage::VeloxDatabase;

pub mod webdav;

mod time_limit;
mod wait;
#[allow(unused_imports)]
pub use time_limit::*;
#[allow(unused_imports)]
pub use wait::*;

#[derive(Debug, Clone, Copy)]
pub enum FakeError {
    Unauthorized,
    PermissionDenied,
    NotFound,
    Unreachable,
    Timeout,
    NotSupported,
    Interrupted,
    SourceChanged,
    RangeNotSupported,
    TooLarge,
    CertificateUntrusted,
    Transient,
}

impl FakeError {
    pub fn to_protocol(self) -> ProtocolError {
        match self {
            FakeError::Unauthorized => ProtocolError::Unauthorized,
            FakeError::PermissionDenied => ProtocolError::PermissionDenied("denied".into()),
            FakeError::NotFound => ProtocolError::NotFound("missing".into()),
            FakeError::Unreachable => ProtocolError::Unreachable("down".into()),
            FakeError::Timeout => ProtocolError::Timeout(Duration::from_secs(5)),
            FakeError::NotSupported => ProtocolError::NotSupportedServer("no".into()),
            FakeError::Interrupted => ProtocolError::Interrupted("cut".into()),
            FakeError::SourceChanged => ProtocolError::SourceChanged,
            FakeError::RangeNotSupported => ProtocolError::RangeNotSupported,
            FakeError::TooLarge => ProtocolError::TooLarge("large".into()),
            FakeError::CertificateUntrusted => {
                ProtocolError::CertificateUntrusted(velox_protocol::CertificateInfo {
                    sha256: "bb".repeat(32),
                    subject: String::new(),
                    not_before: String::new(),
                    not_after: String::new(),
                })
            }
            FakeError::Transient => ProtocolError::Transient("busy".into()),
        }
    }
}

struct DropCounter {
    counter: Arc<AtomicUsize>,
    armed: bool,
}

impl Drop for DropCounter {
    fn drop(&mut self) {
        if self.armed {
            self.counter.fetch_add(1, Ordering::SeqCst);
        }
    }
}

pub struct FakeFs {
    entries: Mutex<HashMap<String, Vec<DirEntry>>>,
    list_errors: Mutex<HashMap<String, FakeError>>,
    read_errors: Mutex<HashMap<String, FakeError>>,
    open_errors: Mutex<HashMap<String, FakeError>>,
    list_delays: Mutex<HashMap<String, Duration>>,
    check_error: Mutex<Option<FakeError>>,
    check_count: AtomicUsize,
    check_started: AtomicUsize,
    check_delay: Mutex<Option<Duration>>,
    check_active: AtomicUsize,
    max_check_active: AtomicUsize,
    list_count: AtomicUsize,
    list_dropped: AtomicUsize,
    active_lists: AtomicUsize,
    max_active_lists: AtomicUsize,
    open_count: AtomicUsize,
    clock: Option<Arc<dyn Clock>>,
    small_files: Mutex<HashMap<String, Vec<u8>>>,
    media_read_errors: Mutex<HashMap<String, FakeError>>,
}

impl FakeFs {
    pub fn new(clock: Option<Arc<dyn Clock>>) -> Arc<Self> {
        Arc::new(Self {
            entries: Mutex::new(HashMap::new()),
            list_errors: Mutex::new(HashMap::new()),
            read_errors: Mutex::new(HashMap::new()),
            open_errors: Mutex::new(HashMap::new()),
            list_delays: Mutex::new(HashMap::new()),
            check_error: Mutex::new(None),
            check_count: AtomicUsize::new(0),
            check_started: AtomicUsize::new(0),
            check_delay: Mutex::new(None),
            check_active: AtomicUsize::new(0),
            max_check_active: AtomicUsize::new(0),
            list_count: AtomicUsize::new(0),
            list_dropped: AtomicUsize::new(0),
            active_lists: AtomicUsize::new(0),
            max_active_lists: AtomicUsize::new(0),
            open_count: AtomicUsize::new(0),
            clock,
            small_files: Mutex::new(HashMap::new()),
            media_read_errors: Mutex::new(HashMap::new()),
        })
    }

    pub fn set_dir(&self, path: &str, entries: Vec<DirEntry>) {
        self.entries
            .lock()
            .unwrap()
            .insert(path.to_string(), entries);
    }

    pub fn add_dir(&self, path: &str, name: &str) {
        let child_path = if path.is_empty() {
            name.to_string()
        } else {
            format!("{path}/{name}")
        };
        self.entries
            .lock()
            .unwrap()
            .entry(path.to_string())
            .or_default()
            .push(DirEntry {
                name: name.to_string(),
                path: child_path,
                kind: EntryKind::Directory,
                size: None,
                modified: None,
                etag: None,
                hidden: None,
                symlink: false,
            });
    }

    pub fn add_file(&self, path: &str, name: &str, size: u64, modified_sec: Option<u64>) {
        let child_path = if path.is_empty() {
            name.to_string()
        } else {
            format!("{path}/{name}")
        };
        let modified = modified_sec.map(|sec| UNIX_EPOCH + Duration::from_secs(sec));
        self.entries
            .lock()
            .unwrap()
            .entry(path.to_string())
            .or_default()
            .push(DirEntry {
                name: name.to_string(),
                path: child_path,
                kind: EntryKind::File,
                size: Some(size),
                modified,
                etag: None,
                hidden: None,
                symlink: false,
            });
    }

    pub fn set_list_error(&self, path: &str, error: FakeError) {
        self.list_errors
            .lock()
            .unwrap()
            .insert(path.to_string(), error);
    }

    pub fn clear_list_error(&self, path: &str) {
        self.list_errors.lock().unwrap().remove(path);
    }

    pub fn set_open_error(&self, path: &str, error: FakeError) {
        self.open_errors
            .lock()
            .unwrap()
            .insert(path.to_string(), error);
    }

    pub fn set_read_error(&self, path: &str, error: FakeError) {
        self.read_errors
            .lock()
            .unwrap()
            .insert(path.to_string(), error);
    }

    pub fn set_list_delay(&self, path: &str, delay: Duration) {
        self.list_delays
            .lock()
            .unwrap()
            .insert(path.to_string(), delay);
    }

    pub fn set_check_error(&self, error: Option<FakeError>) {
        *self.check_error.lock().unwrap() = error;
    }

    pub fn set_check_delay(&self, delay: Option<Duration>) {
        *self.check_delay.lock().unwrap() = delay;
    }

    pub fn max_check_active(&self) -> usize {
        self.max_check_active.load(Ordering::SeqCst)
    }

    pub fn set_media_read_error(&self, path: &str, error: Option<FakeError>) {
        let mut map = self.media_read_errors.lock().unwrap();
        match error {
            Some(error) => {
                map.insert(path.to_string(), error);
            }
            None => {
                map.remove(path);
            }
        }
    }

    pub fn set_small_file(&self, path: &str, data: &[u8]) {
        self.small_files
            .lock()
            .unwrap()
            .insert(path.to_string(), data.to_vec());
    }

    pub fn check_count(&self) -> usize {
        self.check_count.load(Ordering::SeqCst)
    }
    pub fn list_count(&self) -> usize {
        self.list_count.load(Ordering::SeqCst)
    }
    pub fn list_dropped(&self) -> usize {
        self.list_dropped.load(Ordering::SeqCst)
    }
    pub fn open_count(&self) -> usize {
        self.open_count.load(Ordering::SeqCst)
    }
    pub fn check_started(&self) -> usize {
        self.check_started.load(Ordering::SeqCst)
    }
    pub fn max_active_lists(&self) -> usize {
        self.max_active_lists.load(Ordering::SeqCst)
    }
}

/// How often a fake file was told that the network changed.
pub static NETWORK_CHANGES: AtomicUsize = AtomicUsize::new(0);

struct FakeMedia {
    data: Vec<u8>,
    read_error: Option<FakeError>,
}

impl MediaSource for FakeMedia {
    fn max_parallel_reads(&self) -> usize {
        3
    }

    fn is_unreachable(&self) -> bool {
        true
    }

    fn network_changed(&self) {
        NETWORK_CHANGES.fetch_add(1, Ordering::SeqCst);
    }

    fn reconnects(&self) -> (u64, std::time::Duration) {
        (7, std::time::Duration::from_millis(9))
    }

    fn silence_limit(&self) -> Option<std::time::Duration> {
        Some(std::time::Duration::from_secs(33))
    }

    fn parallel_link(&self) -> Option<std::sync::Arc<velox_protocol::LinkState>> {
        None
    }

    fn content_length(&self) -> u64 {
        self.data.len() as u64
    }
    fn content_type(&self) -> &str {
        "application/octet-stream"
    }
    fn read_at(&self, offset: u64, len: usize) -> BoxFuture<'_, Result<Bytes, ProtocolError>> {
        Box::pin(async move {
            if let Some(error) = self.read_error {
                return Err(error.to_protocol());
            }
            let start = (offset as usize).min(self.data.len());
            let end = (start + len).min(self.data.len());
            Ok(Bytes::copy_from_slice(&self.data[start..end]))
        })
    }
}

impl FileSystem for FakeFs {
    fn list<'a>(&'a self, path: &'a str) -> BoxFuture<'a, Result<DirEntries, ProtocolError>> {
        Box::pin(async move {
            self.list_count.fetch_add(1, Ordering::SeqCst);
            struct ActiveGuard<'a> {
                active: &'a AtomicUsize,
                dropped: &'a AtomicUsize,
                max: &'a AtomicUsize,
                armed: bool,
                delay_drop: bool,
            }
            impl Drop for ActiveGuard<'_> {
                fn drop(&mut self) {
                    self.active.fetch_sub(1, Ordering::SeqCst);
                    if self.armed {
                        self.dropped.fetch_add(1, Ordering::SeqCst);
                    }
                }
            }
            let active_now = self.active_lists.fetch_add(1, Ordering::SeqCst) + 1;
            let mut current_max = self.max_active_lists.load(Ordering::SeqCst);
            while active_now > current_max
                && self
                    .max_active_lists
                    .compare_exchange(current_max, active_now, Ordering::SeqCst, Ordering::SeqCst)
                    .is_err()
            {
                current_max = self.max_active_lists.load(Ordering::SeqCst);
            }
            let delay = self.list_delays.lock().unwrap().get(path).copied();
            let mut active_guard = ActiveGuard {
                active: &self.active_lists,
                dropped: &self.list_dropped,
                max: &self.max_active_lists,
                armed: delay.is_some(),
                delay_drop: delay.is_some(),
            };
            if let Some(delay) = delay {
                if let Some(clock) = &self.clock {
                    clock.sleep(delay).await;
                } else {
                    tokio::time::sleep(delay).await;
                }
            }
            active_guard.armed = false;
            active_guard.delay_drop = false;
            drop(active_guard);
            if let Some(error) = self.list_errors.lock().unwrap().get(path).copied() {
                return Err(error.to_protocol());
            }
            let entries = self
                .entries
                .lock()
                .unwrap()
                .get(path)
                .cloned()
                .unwrap_or_default();
            let (tx, rx) = mpsc::channel(2);
            let _ = tx.send(Ok(entries)).await;
            Ok(DirEntries::from_receiver(
                rx,
                Arc::new(std::sync::atomic::AtomicU64::new(0)),
            ))
        })
    }

    fn stat<'a>(&'a self, path: &'a str) -> BoxFuture<'a, Result<DirEntry, ProtocolError>> {
        Box::pin(async move {
            if let Some(error) = self.list_errors.lock().unwrap().get("") {
                let _ = error;
            }
            if let Some(parent) = path.rsplit_once('/').map(|(p, _)| p) {
                if let Some(error) = self.list_errors.lock().unwrap().get(parent).copied() {
                    return Err(error.to_protocol());
                }
            } else if let Some(error) = self.list_errors.lock().unwrap().get("").copied() {
                if path.is_empty() {
                    return Err(error.to_protocol());
                }
            }
            let name = path.rsplit('/').next().unwrap_or("");
            Ok(DirEntry {
                name: name.to_string(),
                path: path.to_string(),
                kind: EntryKind::File,
                size: Some(1),
                modified: None,
                etag: None,
                hidden: None,
                symlink: false,
            })
        })
    }

    fn open<'a>(
        &'a self,
        path: &'a str,
    ) -> BoxFuture<'a, Result<Arc<dyn MediaSource>, ProtocolError>> {
        Box::pin(async move {
            self.open_count.fetch_add(1, Ordering::SeqCst);
            if let Some(error) = self.open_errors.lock().unwrap().get(path).copied() {
                return Err(error.to_protocol());
            }
            let data = self
                .small_files
                .lock()
                .unwrap()
                .get(path)
                .cloned()
                .unwrap_or_else(|| vec![1, 2, 3, 4]);
            let read_error = self.media_read_errors.lock().unwrap().get(path).copied();
            Ok(Arc::new(FakeMedia { data, read_error }) as Arc<dyn MediaSource>)
        })
    }

    fn read_small<'a>(
        &'a self,
        path: &'a str,
        max_bytes: u64,
    ) -> BoxFuture<'a, Result<Bytes, ProtocolError>> {
        Box::pin(async move {
            if let Some(error) = self.read_errors.lock().unwrap().get(path).copied() {
                return Err(error.to_protocol());
            }
            let data = self
                .small_files
                .lock()
                .unwrap()
                .get(path)
                .cloned()
                .unwrap_or_default();
            if data.len() as u64 > max_bytes {
                return Err(ProtocolError::TooLarge("too large".into()));
            }
            Ok(Bytes::from(data))
        })
    }

    fn check(&self) -> BoxFuture<'_, Result<(), ProtocolError>> {
        Box::pin(async move {
            struct CheckGuard<'a> {
                active: &'a AtomicUsize,
            }
            impl Drop for CheckGuard<'_> {
                fn drop(&mut self) {
                    self.active.fetch_sub(1, Ordering::SeqCst);
                }
            }
            let active_now = self.check_active.fetch_add(1, Ordering::SeqCst) + 1;
            let mut max = self.max_check_active.load(Ordering::SeqCst);
            while active_now > max
                && self
                    .max_check_active
                    .compare_exchange(max, active_now, Ordering::SeqCst, Ordering::SeqCst)
                    .is_err()
            {
                max = self.max_check_active.load(Ordering::SeqCst);
            }
            let _guard = CheckGuard {
                active: &self.check_active,
            };
            self.check_started.fetch_add(1, Ordering::SeqCst);
            self.check_count.fetch_add(1, Ordering::SeqCst);
            let delay = *self.check_delay.lock().unwrap();
            if let Some(delay) = delay {
                if let Some(clock) = &self.clock {
                    clock.sleep(delay).await;
                } else {
                    tokio::time::sleep(delay).await;
                }
            }
            if let Some(error) = *self.check_error.lock().unwrap() {
                return Err(error.to_protocol());
            }
            Ok(())
        })
    }
}

pub struct TestFactory {
    filesystems: Mutex<HashMap<String, Arc<dyn FileSystem>>>,
    default: Mutex<Option<Arc<dyn FileSystem>>>,
    pub build_count: AtomicUsize,
}

impl TestFactory {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            filesystems: Mutex::new(HashMap::new()),
            default: Mutex::new(None),
            build_count: AtomicUsize::new(0),
        })
    }

    pub fn set(&self, address: &str, fs: Arc<dyn FileSystem>) {
        self.filesystems
            .lock()
            .unwrap()
            .insert(address.to_string(), fs);
    }

    pub fn set_default(&self, fs: Arc<dyn FileSystem>) {
        *self.default.lock().unwrap() = Some(fs);
    }
}

impl BackendFactory for TestFactory {
    fn build(&self, spec: &BackendSpec) -> Result<BuiltFs, velox_sources::SourceError> {
        self.build_count.fetch_add(1, Ordering::SeqCst);
        let fs = self
            .filesystems
            .lock()
            .unwrap()
            .get(&spec.address)
            .cloned()
            .or_else(|| self.default.lock().unwrap().clone())
            .ok_or(velox_sources::SourceError::Other)?;
        Ok(BuiltFs {
            fs,
            real_path: None,
            guard: None,
            encrypted: false,
            canonical_address: spec.address.clone(),
            login_method: Some(LoginMethod::Local),
        })
    }
}

pub fn memory_db() -> Arc<VeloxDatabase> {
    Arc::new(VeloxDatabase::open(":memory:").unwrap())
}

pub fn add_source(
    db: &VeloxDatabase,
    kind: SourceKind,
    name: &str,
    address: &str,
    options: &str,
    credential_ref: Option<&str>,
    rules: &[LibraryFolderRule],
) -> Source {
    let input = SourceInput {
        kind,
        name: name.to_string(),
        address: address.to_string(),
        options: options.to_string(),
        credential_ref: credential_ref.map(str::to_string),
    };
    let rules = if rules.is_empty() {
        vec![LibraryFolderRule {
            path: String::new(),
            included: true,
            kind: FolderKind::Auto,
        }]
    } else {
        rules.to_vec()
    };
    db.create_source_with_library_folders(&input, &rules)
        .unwrap()
}

pub struct TempDir {
    pub path: PathBuf,
}

impl TempDir {
    pub fn new(prefix: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "velox-sources-{prefix}-{}-{}",
            std::process::id(),
            uuid::Uuid::new_v4().simple()
        ));
        std::fs::create_dir_all(&path).unwrap();
        Self { path }
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

pub fn epoch_secs(secs: u64) -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(secs)
}

pub fn make_file(name: &str, path: &str, size: u64, modified: Option<u64>) -> DirEntry {
    DirEntry {
        name: name.to_string(),
        path: path.to_string(),
        kind: EntryKind::File,
        size: Some(size),
        modified: modified.map(epoch_secs),
        etag: None,
        hidden: None,
        symlink: false,
    }
}

pub fn make_dir(name: &str, path: &str, modified: Option<u64>) -> DirEntry {
    DirEntry {
        name: name.to_string(),
        path: path.to_string(),
        kind: EntryKind::Directory,
        size: None,
        modified: modified.map(epoch_secs),
        etag: None,
        hidden: None,
        symlink: false,
    }
}

pub fn make_factory_manager(
    factory: Arc<TestFactory>,
    db: Arc<VeloxDatabase>,
    secrets: Arc<dyn SecretStore>,
    config: velox_sources::SourceManagerConfig,
    clock: Arc<FakeClock>,
) -> Arc<velox_sources::SourceManager> {
    velox_sources::SourceManager::with_factory(
        db,
        secrets,
        velox_sources::PathLocalRoots::boxed(),
        config,
        clock,
        factory,
    )
}
