use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use velox_protocol::{DirEntry, EntryKind};

use crate::error::SourceError;

const MAX_CACHE_ENTRIES: usize = 2000;
const MAX_CACHE_BYTES: u64 = 32 * 1024 * 1024;
/// A single huge folder is not cached so it cannot evict every other folder.
pub const MAX_SINGLE_FOLDER_CACHE_BYTES: usize = 4 * 1024 * 1024;
const CACHE_VERSION: u32 = 3;

/// Compact raw directory contents loaded from the offline cache.
#[derive(Debug, Clone)]
pub struct CachedFolder {
    pub entries: Vec<DirEntry>,
    pub truncated: bool,
    pub read_at_epoch_sec: i64,
}

#[derive(Serialize, Deserialize)]
struct RawEntry {
    #[serde(rename = "n")]
    name: String,
    /// The last segment of the path, where it is not the name.
    #[serde(rename = "p", default, skip_serializing_if = "Option::is_none")]
    segment: Option<String>,
    #[serde(rename = "k")]
    kind: u8,
    #[serde(rename = "s", skip_serializing_if = "Option::is_none")]
    size: Option<u64>,
    #[serde(rename = "m", skip_serializing_if = "Option::is_none")]
    modified: Option<i64>,
    #[serde(rename = "h", skip_serializing_if = "Option::is_none")]
    hidden: Option<bool>,
    #[serde(rename = "l", default, skip_serializing_if = "is_false")]
    symlink: bool,
}

fn is_false(value: &bool) -> bool {
    !*value
}

impl RawEntry {
    fn from_entry(entry: &DirEntry) -> Self {
        Self {
            name: entry.name.clone(),
            segment: entry
                .path
                .rsplit('/')
                .next()
                .filter(|segment| !segment.is_empty() && *segment != entry.name)
                .map(str::to_string),
            kind: match entry.kind {
                EntryKind::Directory => 0,
                EntryKind::File => 1,
                EntryKind::Other => 2,
            },
            size: entry.size,
            modified: entry
                .modified
                .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
                .map(|duration| duration.as_secs() as i64),
            hidden: entry.hidden,
            symlink: entry.symlink,
        }
    }

    fn into_entry(self, parent: &str) -> DirEntry {
        let segment = self.segment.as_ref().unwrap_or(&self.name);
        let path = if parent.is_empty() {
            segment.clone()
        } else {
            format!("{parent}/{segment}")
        };
        DirEntry {
            name: self.name,
            path,
            kind: match self.kind {
                0 => EntryKind::Directory,
                1 => EntryKind::File,
                _ => EntryKind::Other,
            },
            size: self.size,
            modified: self.modified.and_then(|secs| {
                if secs >= 0 {
                    UNIX_EPOCH.checked_add(Duration::from_secs(secs as u64))
                } else {
                    None
                }
            }),
            etag: None,
            hidden: self.hidden,
            symlink: self.symlink,
        }
    }
}

#[derive(Serialize, Deserialize)]
struct CacheFile {
    #[serde(rename = "v")]
    version: u32,
    #[serde(rename = "p")]
    path: String,
    #[serde(rename = "t", default)]
    truncated: bool,
    #[serde(rename = "r", default)]
    read_at_epoch_sec: i64,
    #[serde(rename = "e")]
    entries: Vec<RawEntry>,
}

#[derive(Default)]
struct CacheState {
    loaded: bool,
    files: HashMap<PathBuf, (u64, SystemTime)>,
    total_bytes: u64,
    source_epochs: HashMap<u64, u64>,
}

type PendingWrite = Arc<(Mutex<bool>, Condvar)>;

/// On-disk raw folder cache: one hashed file per folder, atomic writes,
/// bounded by entry count and total bytes with least-recently-used eviction.
pub struct DirectoryCache {
    root: PathBuf,
    state: Mutex<CacheState>,
    pending_writes: Mutex<HashMap<(u64, String), PendingWrite>>,
}

pub struct CacheWriteGuard {
    cache: Arc<DirectoryCache>,
    key: (u64, String),
    done: Arc<(Mutex<bool>, Condvar)>,
    source_epoch: u64,
}

impl Drop for CacheWriteGuard {
    fn drop(&mut self) {
        {
            let mut pending = self
                .cache
                .pending_writes
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            if pending
                .get(&self.key)
                .is_some_and(|entry| Arc::ptr_eq(entry, &self.done))
            {
                pending.remove(&self.key);
            }
        }
        let (lock, condvar) = &*self.done;
        *lock.lock().unwrap_or_else(|p| p.into_inner()) = true;
        condvar.notify_all();
    }
}

impl DirectoryCache {
    pub fn new(root: impl Into<PathBuf>) -> Arc<Self> {
        Arc::new(Self {
            root: root.into(),
            state: Mutex::new(CacheState::default()),
            pending_writes: Mutex::new(HashMap::new()),
        })
    }

    fn folder_dir(&self, source_id: u64) -> PathBuf {
        self.root.join(source_id.to_string())
    }

    fn file_path(&self, source_id: u64, path: &str) -> PathBuf {
        let digest = Sha256::digest(path.as_bytes());
        let mut name = String::with_capacity(digest.len() * 2);
        for byte in digest {
            name.push_str(&format!("{byte:02x}"));
        }
        self.folder_dir(source_id).join(name)
    }

    pub(crate) fn source_epoch(&self, source_id: u64) -> u64 {
        self.state
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .source_epochs
            .get(&source_id)
            .copied()
            .unwrap_or(0)
    }

    pub fn begin_write(self: &Arc<Self>, source_id: u64, path: &str) -> CacheWriteGuard {
        let epoch = self.source_epoch(source_id);
        self.begin_write_for_epoch(source_id, path, epoch)
    }

    pub(crate) fn begin_write_for_epoch(
        self: &Arc<Self>,
        source_id: u64,
        path: &str,
        source_epoch: u64,
    ) -> CacheWriteGuard {
        let key = (source_id, path.to_string());
        let done = Arc::new((Mutex::new(false), Condvar::new()));
        self.pending_writes
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(key.clone(), Arc::clone(&done));
        CacheWriteGuard {
            cache: Arc::clone(self),
            key,
            done,
            source_epoch,
        }
    }

    fn wait_pending_write(&self, source_id: u64, path: &str) {
        let key = (source_id, path.to_string());
        let entry = self
            .pending_writes
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(&key)
            .cloned();
        if let Some(entry) = entry {
            let (lock, condvar) = &*entry;
            let mut done = lock.lock().unwrap_or_else(|p| p.into_inner());
            while !*done {
                done = condvar.wait(done).unwrap_or_else(|p| p.into_inner());
            }
        }
    }

    pub async fn store_raw_guarded(
        self: &Arc<Self>,
        guard: CacheWriteGuard,
        source_id: u64,
        path: &str,
        entries: &[DirEntry],
        truncated: bool,
        read_at_epoch_sec: i64,
    ) -> Result<(), SourceError> {
        let cache = Arc::clone(self);
        let path = path.to_string();
        let entries: Vec<RawEntry> = entries.iter().map(RawEntry::from_entry).collect();
        let expected_epoch = guard.source_epoch;
        let result = tokio::task::spawn_blocking(move || {
            cache.store_raw_sync(
                source_id,
                &path,
                entries,
                truncated,
                read_at_epoch_sec,
                Some(expected_epoch),
            )
        })
        .await;
        let result = match result {
            Ok(result) => result,
            Err(_) => Err(SourceError::Other),
        };
        drop(guard);
        result
    }

    fn ensure_loaded(&self, state: &mut CacheState) {
        if state.loaded {
            return;
        }
        state.loaded = true;
        let mut stack = vec![self.root.clone()];
        while let Some(dir) = stack.pop() {
            let Ok(entries) = fs::read_dir(&dir) else {
                continue;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_dir() {
                    stack.push(path);
                } else if path.is_file() {
                    if let Ok(meta) = entry.metadata() {
                        let modified = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
                        state.total_bytes = state.total_bytes.saturating_add(meta.len());
                        state.files.insert(path, (meta.len(), modified));
                    }
                }
            }
        }
    }

    fn drop_state_file(&self, state: &mut CacheState, file_path: &PathBuf) {
        if let Some((len, _)) = state.files.remove(file_path) {
            state.total_bytes = state.total_bytes.saturating_sub(len);
        }
    }

    pub async fn load_raw(self: &Arc<Self>, source_id: u64, path: &str) -> Option<CachedFolder> {
        let cache = Arc::clone(self);
        let path = path.to_string();
        tokio::task::spawn_blocking(move || cache.load_raw_sync(source_id, &path))
            .await
            .ok()
            .flatten()
    }

    fn load_raw_sync(&self, source_id: u64, path: &str) -> Option<CachedFolder> {
        self.wait_pending_write(source_id, path);
        let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        self.ensure_loaded(&mut state);
        let file_path = self.file_path(source_id, path);
        let bytes = match fs::read(&file_path) {
            Ok(bytes) => bytes,
            Err(_) => {
                self.drop_state_file(&mut state, &file_path);
                return None;
            }
        };
        let parsed: CacheFile = match serde_json::from_slice(&bytes) {
            Ok(parsed) => parsed,
            Err(_) => {
                let _ = fs::remove_file(&file_path);
                self.drop_state_file(&mut state, &file_path);
                return None;
            }
        };
        if parsed.version != CACHE_VERSION || parsed.path != path {
            let _ = fs::remove_file(&file_path);
            self.drop_state_file(&mut state, &file_path);
            return None;
        }
        let now = SystemTime::now();
        if let Ok(file) = fs::OpenOptions::new().write(true).open(&file_path) {
            let _ = file.set_modified(now);
        }
        if let Some(entry) = state.files.get_mut(&file_path) {
            entry.1 = now;
        }
        Some(CachedFolder {
            entries: parsed
                .entries
                .into_iter()
                .map(|entry| entry.into_entry(path))
                .collect(),
            truncated: parsed.truncated,
            read_at_epoch_sec: parsed.read_at_epoch_sec,
        })
    }

    pub async fn store_raw(
        self: &Arc<Self>,
        source_id: u64,
        path: &str,
        entries: &[DirEntry],
        truncated: bool,
    ) -> Result<(), SourceError> {
        let read_at = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_secs() as i64)
            .unwrap_or(0);
        self.store_raw_at(source_id, path, entries, truncated, read_at)
            .await
    }

    pub async fn store_raw_at(
        self: &Arc<Self>,
        source_id: u64,
        path: &str,
        entries: &[DirEntry],
        truncated: bool,
        read_at_epoch_sec: i64,
    ) -> Result<(), SourceError> {
        let cache = Arc::clone(self);
        let path = path.to_string();
        let entries: Vec<RawEntry> = entries.iter().map(RawEntry::from_entry).collect();
        let result = tokio::task::spawn_blocking(move || {
            cache.store_raw_sync(
                source_id,
                &path,
                entries,
                truncated,
                read_at_epoch_sec,
                None,
            )
        })
        .await;
        match result {
            Ok(result) => result,
            Err(_) => Err(SourceError::Other),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn store_raw_sync(
        &self,
        source_id: u64,
        path: &str,
        entries: Vec<RawEntry>,
        truncated: bool,
        read_at_epoch_sec: i64,
        expected_source_epoch: Option<u64>,
    ) -> Result<(), SourceError> {
        if let Some(expected) = expected_source_epoch {
            let current = self
                .state
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .source_epochs
                .get(&source_id)
                .copied()
                .unwrap_or(0);
            if current != expected {
                return Ok(());
            }
        }
        let record = CacheFile {
            version: CACHE_VERSION,
            path: path.to_string(),
            truncated,
            read_at_epoch_sec,
            entries,
        };
        let bytes = serde_json::to_vec(&record).map_err(|_| SourceError::Other)?;
        let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(expected) = expected_source_epoch {
            if state.source_epochs.get(&source_id).copied().unwrap_or(0) != expected {
                return Ok(());
            }
        }
        self.ensure_loaded(&mut state);
        let target = self.file_path(source_id, path);
        if bytes.len() > MAX_SINGLE_FOLDER_CACHE_BYTES {
            let _ = fs::remove_file(&target);
            self.drop_state_file(&mut state, &target);
            return Ok(());
        }
        let dir = self.folder_dir(source_id);
        fs::create_dir_all(&dir).map_err(|_| SourceError::Other)?;
        let tmp = dir.join(format!(".tmp-{}", uuid::Uuid::new_v4().simple()));
        if fs::write(&tmp, &bytes).is_err() {
            let _ = fs::remove_file(&tmp);
            return Err(SourceError::Other);
        }
        if fs::rename(&tmp, &target).is_err() {
            let _ = fs::remove_file(&tmp);
            return Err(SourceError::Other);
        }
        let now = SystemTime::now();
        if let Ok(file) = fs::OpenOptions::new().write(true).open(&target) {
            let _ = file.set_modified(now);
        }
        if let Some((old_len, _)) = state.files.get(&target) {
            state.total_bytes = state.total_bytes.saturating_sub(*old_len);
        }
        state.total_bytes = state.total_bytes.saturating_add(bytes.len() as u64);
        state
            .files
            .insert(target.clone(), (bytes.len() as u64, now));
        if state.files.len() > MAX_CACHE_ENTRIES || state.total_bytes > MAX_CACHE_BYTES {
            let mut entries: Vec<(PathBuf, u64, SystemTime)> = state
                .files
                .iter()
                .map(|(path, (len, modified))| (path.clone(), *len, *modified))
                .collect();
            entries.sort_by_key(|(_, _, modified)| *modified);
            let mut count = entries.len();
            let mut total = state.total_bytes;
            for (path, len, _) in entries {
                if count <= MAX_CACHE_ENTRIES && total <= MAX_CACHE_BYTES {
                    break;
                }
                if path == target {
                    continue;
                }
                if fs::remove_file(&path).is_ok() {
                    state.files.remove(&path);
                    count = count.saturating_sub(1);
                    total = total.saturating_sub(len);
                }
            }
            state.total_bytes = total;
        }
        Ok(())
    }

    pub async fn remove_entry(
        self: &Arc<Self>,
        source_id: u64,
        path: &str,
    ) -> Result<(), SourceError> {
        let cache = Arc::clone(self);
        let path = path.to_string();
        let _ = tokio::task::spawn_blocking(move || {
            let mut state = cache.state.lock().unwrap_or_else(|p| p.into_inner());
            let target = cache.file_path(source_id, &path);
            let _ = fs::remove_file(&target);
            cache.drop_state_file(&mut state, &target);
        })
        .await;
        Ok(())
    }

    pub async fn remove_source(self: &Arc<Self>, source_id: u64) -> Result<(), SourceError> {
        let cache = Arc::clone(self);
        let _ = tokio::task::spawn_blocking(move || {
            let mut state = cache.state.lock().unwrap_or_else(|p| p.into_inner());
            let epoch = state.source_epochs.entry(source_id).or_insert(0);
            *epoch = epoch.wrapping_add(1);
            let dir = cache.folder_dir(source_id);
            let prefix = dir.clone();
            let removed: Vec<PathBuf> = state
                .files
                .keys()
                .filter(|path| path.starts_with(&prefix))
                .cloned()
                .collect();
            for path in removed {
                if let Some((len, _)) = state.files.remove(&path) {
                    state.total_bytes = state.total_bytes.saturating_sub(len);
                }
            }
            let _ = fs::remove_dir_all(dir);
            Ok::<(), SourceError>(())
        })
        .await;
        Ok(())
    }

    pub fn entry_count(&self) -> usize {
        let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        self.ensure_loaded(&mut state);
        state.files.len()
    }
}
