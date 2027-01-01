#![allow(dead_code)]

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::AtomicU64;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, UNIX_EPOCH};
use tokio::sync::mpsc;
use velox_protocol::source::BoxFuture;
use velox_protocol::{DirEntries, DirEntry, EntryKind, FileSystem, MediaSource, ProtocolError};

#[derive(Clone, Copy, Debug)]
pub enum FakeError {
    Unauthorized,
    PermissionDenied,
    NotFound,
    Timeout,
    Transient,
    Interrupted,
    ConnectionReset,
    InvalidResponse,
}

impl FakeError {
    pub fn to_protocol(self) -> ProtocolError {
        match self {
            FakeError::Unauthorized => ProtocolError::Unauthorized,
            FakeError::PermissionDenied => ProtocolError::PermissionDenied("denied".to_string()),
            FakeError::NotFound => ProtocolError::NotFound("missing".to_string()),
            FakeError::Timeout => ProtocolError::Timeout(Duration::from_secs(1)),
            FakeError::Transient => ProtocolError::Transient("temporarily unavailable".to_string()),
            FakeError::Interrupted => ProtocolError::Interrupted("broken".to_string()),
            FakeError::ConnectionReset => ProtocolError::Io(std::io::Error::new(
                std::io::ErrorKind::ConnectionReset,
                "reset",
            )),
            FakeError::InvalidResponse => {
                ProtocolError::InvalidResponse("bad response".to_string())
            }
        }
    }
}

#[derive(Clone)]
pub struct FakeFolder {
    pub entries: Vec<DirEntry>,
    pub batch_size: usize,
    pub batch_delay: Duration,
    pub list_delay: Duration,
    pub errors: VecDeque<Option<FakeError>>,
    pub fail_after: VecDeque<Option<(usize, FakeError)>>,
}

impl FakeFolder {
    pub fn new(entries: Vec<DirEntry>) -> Self {
        Self {
            entries,
            batch_size: 64,
            batch_delay: Duration::ZERO,
            list_delay: Duration::ZERO,
            errors: VecDeque::new(),
            fail_after: VecDeque::new(),
        }
    }
}

struct Shared {
    folders: HashMap<String, FakeFolder>,
    access_counts: HashMap<String, usize>,
    list_log: Vec<String>,
    stat_log: Vec<String>,
    stat_errors: HashMap<String, VecDeque<Option<FakeError>>>,
    stat_entries: HashMap<String, DirEntry>,
    identities: HashMap<String, String>,
    list_starts: Vec<(String, Instant)>,
    entry_overrides: HashMap<String, VecDeque<Option<Vec<DirEntry>>>>,
    stat_delay: Duration,
    stat_active: usize,
    stat_max_active: usize,
    panic_list_paths: std::collections::HashSet<String>,
    file_bytes: HashMap<String, Vec<u8>>,
    read_errors: HashMap<String, VecDeque<Option<FakeError>>>,
    panic_open_paths: std::collections::HashSet<String>,
    panic_read_paths: std::collections::HashSet<String>,
    read_calls: u64,
    open_calls: u64,
    read_delay: Duration,
    read_active: usize,
    read_max_active: usize,
}

#[derive(Clone)]
pub struct FakeFs {
    shared: Arc<Mutex<Shared>>,
}

impl FakeFs {
    pub fn new() -> Self {
        Self {
            shared: Arc::new(Mutex::new(Shared {
                folders: HashMap::new(),
                access_counts: HashMap::new(),
                list_log: Vec::new(),
                stat_log: Vec::new(),
                stat_errors: HashMap::new(),
                stat_entries: HashMap::new(),
                identities: HashMap::new(),
                list_starts: Vec::new(),
                entry_overrides: HashMap::new(),
                stat_delay: Duration::ZERO,
                stat_active: 0,
                stat_max_active: 0,
                panic_list_paths: std::collections::HashSet::new(),
                file_bytes: HashMap::new(),
                read_errors: HashMap::new(),
                panic_open_paths: std::collections::HashSet::new(),
                panic_read_paths: std::collections::HashSet::new(),
                read_calls: 0,
                open_calls: 0,
                read_delay: Duration::ZERO,
                read_active: 0,
                read_max_active: 0,
            })),
        }
    }

    pub fn set_folder(&self, path: &str, entries: Vec<DirEntry>) {
        self.set_folder_config(path, FakeFolder::new(entries));
    }

    pub fn set_folder_config(&self, path: &str, folder: FakeFolder) {
        self.shared
            .lock()
            .unwrap()
            .folders
            .insert(path.to_string(), folder);
    }

    pub fn update_folder<F: FnOnce(&mut FakeFolder)>(&self, path: &str, f: F) {
        let mut guard = self.shared.lock().unwrap();
        let folder = guard
            .folders
            .entry(path.to_string())
            .or_insert_with(|| FakeFolder::new(Vec::new()));
        f(folder);
    }

    pub fn push_error(&self, path: &str, error: Option<FakeError>) {
        self.update_folder(path, |folder| folder.errors.push_back(error));
    }

    pub fn push_fail_after(&self, path: &str, batches: usize, error: FakeError) {
        self.update_folder(path, |folder| {
            folder.fail_after.push_back(Some((batches, error)))
        });
    }

    pub fn set_identity(&self, path: &str, id: &str) {
        self.shared
            .lock()
            .unwrap()
            .identities
            .insert(path.to_string(), id.to_string());
    }

    pub fn push_stat_error(&self, path: &str, error: Option<FakeError>) {
        self.shared
            .lock()
            .unwrap()
            .stat_errors
            .entry(path.to_string())
            .or_default()
            .push_back(error);
    }

    pub fn set_stat_entry(&self, path: &str, entry: DirEntry) {
        self.shared
            .lock()
            .unwrap()
            .stat_entries
            .insert(path.to_string(), entry);
    }

    pub fn list_log(&self) -> Vec<String> {
        self.shared.lock().unwrap().list_log.clone()
    }

    pub fn stat_log(&self) -> Vec<String> {
        self.shared.lock().unwrap().stat_log.clone()
    }

    pub fn remove_folder(&self, path: &str) {
        self.shared.lock().unwrap().folders.remove(path);
    }

    pub fn list_starts(&self) -> Vec<(String, Instant)> {
        self.shared.lock().unwrap().list_starts.clone()
    }

    pub fn push_entries_override(&self, path: &str, entries: Option<Vec<DirEntry>>) {
        self.shared
            .lock()
            .unwrap()
            .entry_overrides
            .entry(path.to_string())
            .or_default()
            .push_back(entries);
    }

    pub fn set_stat_delay(&self, delay: Duration) {
        self.shared.lock().unwrap().stat_delay = delay;
    }

    pub fn stat_max_active(&self) -> usize {
        self.shared.lock().unwrap().stat_max_active
    }

    pub fn set_panic_list(&self, path: &str) {
        self.shared
            .lock()
            .unwrap()
            .panic_list_paths
            .insert(path.to_string());
    }

    pub fn set_file_bytes(&self, path: &str, bytes: Vec<u8>) {
        self.shared
            .lock()
            .unwrap()
            .file_bytes
            .insert(path.to_string(), bytes);
    }

    pub fn push_read_error(&self, path: &str, error: Option<FakeError>) {
        self.shared
            .lock()
            .unwrap()
            .read_errors
            .entry(path.to_string())
            .or_default()
            .push_back(error);
    }

    pub fn set_panic_open(&self, path: &str) {
        self.shared
            .lock()
            .unwrap()
            .panic_open_paths
            .insert(path.to_string());
    }

    pub fn set_read_delay(&self, delay: Duration) {
        self.shared.lock().unwrap().read_delay = delay;
    }

    pub fn read_max_active(&self) -> usize {
        self.shared.lock().unwrap().read_max_active
    }

    pub fn set_panic_read(&self, path: &str) {
        self.shared
            .lock()
            .unwrap()
            .panic_read_paths
            .insert(path.to_string());
    }

    pub fn read_calls(&self) -> u64 {
        self.shared.lock().unwrap().read_calls
    }

    pub fn open_calls(&self) -> u64 {
        self.shared.lock().unwrap().open_calls
    }

    pub fn reset_io_counters(&self) {
        let mut guard = self.shared.lock().unwrap();
        guard.read_calls = 0;
        guard.open_calls = 0;
    }

    pub fn clear_logs(&self) {
        let mut guard = self.shared.lock().unwrap();
        guard.list_log.clear();
        guard.stat_log.clear();
    }
}

struct FakeMediaSource {
    bytes: Vec<u8>,
    panic_read: bool,
}

impl MediaSource for FakeMediaSource {
    fn max_parallel_reads(&self) -> usize {
        8
    }

    fn is_unreachable(&self) -> bool {
        false
    }

    fn network_changed(&self) {}

    fn reconnects(&self) -> (u64, std::time::Duration) {
        (0, std::time::Duration::ZERO)
    }

    fn silence_limit(&self) -> Option<std::time::Duration> {
        None
    }

    fn parallel_link(&self) -> Option<std::sync::Arc<velox_protocol::LinkState>> {
        None
    }

    fn content_length(&self) -> u64 {
        self.bytes.len() as u64
    }

    fn content_type(&self) -> &str {
        "application/octet-stream"
    }

    fn read_at(
        &self,
        offset: u64,
        len: usize,
    ) -> velox_protocol::source::BoxFuture<'_, Result<bytes::Bytes, ProtocolError>> {
        Box::pin(async move {
            if self.panic_read {
                panic!("simulated media read panic");
            }
            if offset >= self.content_length() {
                return Ok(bytes::Bytes::new());
            }
            let start = offset as usize;
            let end = (start + len).min(self.bytes.len());
            Ok(bytes::Bytes::copy_from_slice(&self.bytes[start..end]))
        })
    }
}

pub fn sample_video_bytes() -> Vec<u8> {
    include_bytes!("../../velox-probe/tests/fixtures/multi.mkv").to_vec()
}

/// Returns a valid MP4 fixture whose movie header reports 60 seconds.
pub fn sample_video_60s_bytes() -> Vec<u8> {
    let mut bytes = include_bytes!("../../velox-probe/tests/fixtures/multi.mp4").to_vec();
    if let Some(index) = bytes.windows(4).position(|window| window == b"mvhd") {
        let duration_offset = index + 20;
        if duration_offset + 4 <= bytes.len() {
            bytes[duration_offset..duration_offset + 4]
                .copy_from_slice(&60_000_000u32.to_be_bytes());
        }
    }
    bytes
}

impl Default for FakeFs {
    fn default() -> Self {
        Self::new()
    }
}

pub fn join_path(parent: &str, name: &str) -> String {
    if parent.is_empty() {
        name.to_string()
    } else {
        format!("{parent}/{name}")
    }
}

pub fn fdir(parent: &str, name: &str) -> DirEntry {
    DirEntry {
        name: name.to_string(),
        path: join_path(parent, name),
        kind: EntryKind::Directory,
        size: None,
        modified: None,
        etag: None,
        hidden: None,
        symlink: false,
    }
}

pub fn fdir_symlink(parent: &str, name: &str) -> DirEntry {
    let mut entry = fdir(parent, name);
    entry.symlink = true;
    entry
}

pub fn ffile(parent: &str, name: &str, size: u64, modified_secs: i64) -> DirEntry {
    let path = join_path(parent, name);
    let modified = if modified_secs >= 0 {
        Some(UNIX_EPOCH + Duration::from_secs(modified_secs as u64))
    } else {
        None
    };
    DirEntry {
        name: name.to_string(),
        path: path.clone(),
        kind: EntryKind::File,
        size: Some(size),
        modified,
        etag: Some(format!("etag-{path}-{size}")),
        hidden: None,
        symlink: false,
    }
}

pub fn ffile_etag(
    parent: &str,
    name: &str,
    size: u64,
    modified_secs: i64,
    etag: Option<&str>,
) -> DirEntry {
    let mut entry = ffile(parent, name, size, modified_secs);
    entry.etag = etag.map(str::to_string);
    entry
}

impl FileSystem for FakeFs {
    fn list<'a>(&'a self, path: &'a str) -> BoxFuture<'a, Result<DirEntries, ProtocolError>> {
        Box::pin(async move {
            let should_panic = {
                let guard = self.shared.lock().unwrap();
                guard.panic_list_paths.contains(path)
            };
            if should_panic {
                panic!("simulated list panic for {path}");
            }
            let (entries, batch_size, batch_delay, list_delay, error, mid_error) = {
                let mut guard = self.shared.lock().unwrap();
                guard.list_log.push(path.to_string());
                guard.list_starts.push((path.to_string(), Instant::now()));
                let access = guard.access_counts.entry(path.to_string()).or_insert(0);
                *access += 1;
                let override_entries = guard
                    .entry_overrides
                    .get_mut(path)
                    .and_then(|queue| queue.pop_front())
                    .flatten();
                let Some(folder) = guard.folders.get_mut(path) else {
                    return Err(FakeError::NotFound.to_protocol());
                };
                let error = folder.errors.pop_front().unwrap_or(None);
                let mid_error = folder.fail_after.pop_front().unwrap_or(None);
                (
                    override_entries.unwrap_or_else(|| folder.entries.clone()),
                    folder.batch_size.max(1),
                    folder.batch_delay,
                    folder.list_delay,
                    error,
                    mid_error,
                )
            };
            if !list_delay.is_zero() {
                tokio::time::sleep(list_delay).await;
            }
            if let Some(error) = error {
                return Err(error.to_protocol());
            }
            let (tx, rx) = mpsc::channel::<Result<Vec<DirEntry>, ProtocolError>>(4);
            let skipped = Arc::new(AtomicU64::new(0));
            tokio::spawn(async move {
                let chunks: Vec<Vec<DirEntry>> = entries
                    .chunks(batch_size)
                    .map(|chunk| chunk.to_vec())
                    .collect();
                let total = chunks.len();
                for (index, chunk) in chunks.into_iter().enumerate() {
                    if let Some((limit, error)) = mid_error {
                        if index >= limit {
                            let _ = tx.send(Err(error.to_protocol())).await;
                            return;
                        }
                    }
                    if !batch_delay.is_zero() && index > 0 {
                        tokio::time::sleep(batch_delay).await;
                    }
                    if tx.send(Ok(chunk)).await.is_err() {
                        return;
                    }
                }
                if let Some((limit, error)) = mid_error {
                    if limit >= total {
                        let _ = tx.send(Err(error.to_protocol())).await;
                    }
                }
            });
            Ok(DirEntries::from_receiver(rx, skipped))
        })
    }

    fn stat<'a>(&'a self, path: &'a str) -> BoxFuture<'a, Result<DirEntry, ProtocolError>> {
        Box::pin(async move {
            let (delay, result) = {
                let mut guard = self.shared.lock().unwrap();
                guard.stat_log.push(path.to_string());
                guard.stat_active += 1;
                if guard.stat_active > guard.stat_max_active {
                    guard.stat_max_active = guard.stat_active;
                }
                let delay = guard.stat_delay;
                let queued_error = guard
                    .stat_errors
                    .get_mut(path)
                    .and_then(|queue| queue.pop_front())
                    .flatten();
                let result = if let Some(error) = queued_error {
                    Err(error.to_protocol())
                } else if let Some(entry) = guard.stat_entries.get(path) {
                    Ok(entry.clone())
                } else if guard.folders.contains_key(path) {
                    let name = path.rsplit('/').next().unwrap_or(path);
                    Ok(DirEntry {
                        name: name.to_string(),
                        path: path.to_string(),
                        kind: EntryKind::Directory,
                        size: None,
                        modified: None,
                        etag: None,
                        hidden: None,
                        symlink: false,
                    })
                } else {
                    let found = guard
                        .folders
                        .values()
                        .flat_map(|folder| folder.entries.iter())
                        .find(|entry| entry.path == path)
                        .cloned();
                    match found {
                        Some(entry) => Ok(entry),
                        None => Err(FakeError::NotFound.to_protocol()),
                    }
                };
                (delay, result)
            };
            if !delay.is_zero() {
                tokio::time::sleep(delay).await;
            }
            {
                let mut guard = self.shared.lock().unwrap();
                guard.stat_active -= 1;
            }
            result
        })
    }

    fn open<'a>(
        &'a self,
        path: &'a str,
    ) -> BoxFuture<'a, Result<Arc<dyn MediaSource>, ProtocolError>> {
        Box::pin(async move {
            let (panic, bytes, open_error) = {
                let mut guard = self.shared.lock().unwrap();
                guard.open_calls += 1;
                let panic = guard.panic_open_paths.contains(path);
                let bytes = guard.file_bytes.get(path).cloned();
                let error = guard
                    .read_errors
                    .get_mut(path)
                    .and_then(|queue| queue.pop_front())
                    .flatten();
                (panic, bytes, error)
            };
            if panic {
                panic!("simulated open panic for {path}");
            }
            if let Some(error) = open_error {
                return Err(error.to_protocol());
            }
            let Some(bytes) = bytes else {
                return Err(FakeError::NotFound.to_protocol());
            };
            let panic_read = {
                let guard = self.shared.lock().unwrap();
                guard.panic_read_paths.contains(path)
            };
            Ok(Arc::new(FakeMediaSource { bytes, panic_read }) as Arc<dyn MediaSource>)
        })
    }

    fn read_small<'a>(
        &'a self,
        path: &'a str,
        max_bytes: u64,
    ) -> BoxFuture<'a, Result<bytes::Bytes, ProtocolError>> {
        Box::pin(async move {
            let delay = self.shared.lock().unwrap().read_delay;
            if !delay.is_zero() {
                {
                    let mut guard = self.shared.lock().unwrap();
                    guard.read_active += 1;
                    guard.read_max_active = guard.read_max_active.max(guard.read_active);
                }
                tokio::time::sleep(delay).await;
                let mut guard = self.shared.lock().unwrap();
                guard.read_active = guard.read_active.saturating_sub(1);
            }
            let (panic, bytes, error) = {
                let mut guard = self.shared.lock().unwrap();
                guard.read_calls += 1;
                let panic = guard.panic_read_paths.contains(path);
                let bytes = guard.file_bytes.get(path).cloned();
                let error = guard
                    .read_errors
                    .get_mut(path)
                    .and_then(|queue| queue.pop_front())
                    .flatten();
                (panic, bytes, error)
            };
            if panic {
                panic!("simulated read panic for {path}");
            }
            if let Some(error) = error {
                return Err(error.to_protocol());
            }
            let Some(bytes) = bytes else {
                return Err(FakeError::NotFound.to_protocol());
            };
            if bytes.len() as u64 > max_bytes {
                return Err(ProtocolError::TooLarge(format!(
                    "file exceeds {max_bytes} bytes"
                )));
            }
            Ok(bytes::Bytes::from(bytes))
        })
    }

    fn check(&self) -> BoxFuture<'_, Result<(), ProtocolError>> {
        Box::pin(async move { Ok(()) })
    }

    fn directory_identity<'a>(&'a self, path: &'a str) -> BoxFuture<'a, Option<String>> {
        Box::pin(async move { self.shared.lock().unwrap().identities.get(path).cloned() })
    }
}

pub fn never_cancel() -> tokio_util::sync::CancellationToken {
    tokio_util::sync::CancellationToken::new()
}

pub async fn wait_until<F: Fn() -> bool>(timeout: Duration, f: F) -> bool {
    let deadline = Instant::now() + timeout;
    loop {
        if f() {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
}
