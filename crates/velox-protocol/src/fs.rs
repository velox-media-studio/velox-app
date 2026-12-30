use crate::error::ProtocolError;
use crate::source::{BoxFuture, LocalFileSource, MediaSource};
use bytes::Bytes;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::SystemTime;
use tokio::io::AsyncReadExt;
use tokio::sync::mpsc;
use tokio::task::AbortHandle;
use tokio_util::sync::CancellationToken;

/// Size of the batches produced by directory listings.
pub const DEFAULT_LIST_BATCH: usize = 64;

/// Kind of a directory entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EntryKind {
    /// A directory / WebDAV collection.
    Directory,
    /// A regular file.
    File,
    /// Anything else (symlink, device, unknown resource type).
    Other,
}

/// One item returned by [`FileSystem::list`] or [`FileSystem::stat`].
///
/// `path` is always relative to the filesystem root and uses `/` separators.
/// `name` is the server-provided (or filesystem-provided) name, preserved
/// byte-for-byte without case folding or Unicode normalization. Optional
/// fields are `None` when the backend cannot provide a trustworthy value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DirEntry {
    /// Entry name within its parent directory.
    pub name: String,
    /// Root-relative path using `/` separators.
    pub path: String,
    /// Entry type.
    pub kind: EntryKind,
    /// Size in bytes, when known.
    pub size: Option<u64>,
    /// Last modification time, when known.
    pub modified: Option<SystemTime>,
    /// Entity tag, when provided by the backend.
    pub etag: Option<String>,
    /// Whether the entry is hidden, when the backend can determine it.
    pub hidden: Option<bool>,
    /// Whether this entry itself is a symbolic link (its kind reflects the target).
    pub symlink: bool,
}

/// Streaming result of [`FileSystem::list`].
///
/// Entries arrive in batches so the first batch can be shown before the whole
/// directory has been read. Dropping this value cancels the producer and stops
/// the underlying request.
pub struct DirEntries {
    rx: mpsc::Receiver<Result<Vec<DirEntry>, ProtocolError>>,
    skipped: Arc<AtomicU64>,
    handle: Option<tokio::task::JoinHandle<()>>,
    abort: Option<AbortHandle>,
    cancel: CancellationToken,
    done: bool,
}

impl DirEntries {
    /// Creates a streaming listing from a producer task.
    ///
    /// Backends outside this crate use this to hand batches produced by their
    /// own worker task to callers. Dropping the returned value cancels
    /// `cancel` and aborts `handle`.
    pub fn new(
        rx: mpsc::Receiver<Result<Vec<DirEntry>, ProtocolError>>,
        skipped: Arc<AtomicU64>,
        handle: tokio::task::JoinHandle<()>,
        cancel: CancellationToken,
    ) -> Self {
        let abort = handle.abort_handle();
        Self {
            rx,
            skipped,
            handle: Some(handle),
            abort: Some(abort),
            cancel,
            done: false,
        }
    }

    /// Waits for the next batch. Returns `None` after the listing finished or
    /// failed; a failure is delivered once as `Some(Err(_))`.
    pub async fn next_batch(&mut self) -> Option<Result<Vec<DirEntry>, ProtocolError>> {
        if self.done {
            return None;
        }
        match self.rx.recv().await {
            Some(Ok(batch)) => Some(Ok(batch)),
            Some(Err(err)) => {
                self.done = true;
                Some(Err(err))
            }
            None => {
                self.done = true;
                if let Some(handle) = self.handle.take() {
                    match handle.await {
                        Ok(()) => None,
                        Err(err) if err.is_panic() => Some(Err(ProtocolError::InvalidResponse(
                            "directory listing task failed".to_string(),
                        ))),
                        Err(_) => None,
                    }
                } else {
                    None
                }
            }
        }
    }

    /// Creates a listing from a caller-supplied batch channel.
    ///
    /// The producer stops when the receiver is dropped; dropping this value
    /// closes the receiver. Useful for custom [`FileSystem`] backends and
    /// tests.
    pub fn from_receiver(
        rx: mpsc::Receiver<Result<Vec<DirEntry>, ProtocolError>>,
        skipped: Arc<AtomicU64>,
    ) -> Self {
        Self {
            rx,
            skipped,
            handle: None,
            abort: None,
            cancel: CancellationToken::new(),
            done: false,
        }
    }

    /// Number of entries skipped because they could not be parsed or read.
    pub fn skipped(&self) -> u64 {
        self.skipped.load(Ordering::Relaxed)
    }
}

impl Drop for DirEntries {
    fn drop(&mut self) {
        self.cancel.cancel();
        if let Some(abort) = self.abort.take() {
            abort.abort();
        }
    }
}

/// Unified directory and file access interface implemented by local folders,
/// WebDAV, and later SMB, NFS, and SFTP backends.
///
/// All paths are relative to the backend's root directory, use `/` as the
/// separator, and never contain empty segments, `.` or `..`.
pub trait FileSystem: Send + Sync {
    /// Starts a batched directory listing of `path` (`""` is the root).
    fn list<'a>(&'a self, path: &'a str) -> BoxFuture<'a, Result<DirEntries, ProtocolError>>;
    /// Returns metadata for a single entry.
    fn stat<'a>(&'a self, path: &'a str) -> BoxFuture<'a, Result<DirEntry, ProtocolError>>;
    /// Opens a file as a random-access media source.
    fn open<'a>(
        &'a self,
        path: &'a str,
    ) -> BoxFuture<'a, Result<Arc<dyn MediaSource>, ProtocolError>>;
    /// Reads a small file (subtitle, NFO, poster) and fails if it is larger than
    /// `max_bytes`.
    fn read_small<'a>(
        &'a self,
        path: &'a str,
        max_bytes: u64,
    ) -> BoxFuture<'a, Result<Bytes, ProtocolError>>;
    /// Verifies connectivity and credentials for this backend.
    fn check(&self) -> BoxFuture<'_, Result<(), ProtocolError>>;

    /// Returns a stable identity for a directory when the backend can detect
    /// symbolic links or hard-linked directories. Backends that cannot expose
    /// directory identity return `None` and callers rely on depth limits.
    fn directory_identity<'a>(&'a self, path: &'a str) -> BoxFuture<'a, Option<String>> {
        let _ = path;
        Box::pin(async { None })
    }
}

/// Validates a root-relative path and returns its segments.
///
/// The empty string denotes the root and yields an empty segment list. Any
/// other value must be `/`-separated with no empty segments, `.`, or `..`.
pub fn path_segments(path: &str) -> Result<Vec<&str>, ProtocolError> {
    if path.is_empty() {
        return Ok(Vec::new());
    }
    if path.contains('\0') || path.contains('\\') {
        return Err(ProtocolError::InvalidPath(path.to_string()));
    }
    let mut segments = Vec::new();
    for segment in path.split('/') {
        if segment.is_empty() || segment == "." || segment == ".." {
            return Err(ProtocolError::InvalidPath(path.to_string()));
        }
        segments.push(segment);
    }
    Ok(segments)
}

/// Joins validated segments into a canonical root-relative path.
pub fn join_segments(segments: &[String]) -> String {
    segments.join("/")
}

fn map_local_io(err: std::io::Error, path: &str) -> ProtocolError {
    match err.kind() {
        std::io::ErrorKind::NotFound => ProtocolError::NotFound(path.to_string()),
        std::io::ErrorKind::PermissionDenied => ProtocolError::PermissionDenied(path.to_string()),
        std::io::ErrorKind::InvalidInput => ProtocolError::InvalidPath(path.to_string()),
        _ => ProtocolError::Io(err),
    }
}

fn local_join(root: &Path, path: &str) -> Result<PathBuf, ProtocolError> {
    let segments = path_segments(path)?;
    #[cfg(windows)]
    for segment in &segments {
        if segment.contains(':') {
            return Err(ProtocolError::InvalidPath(path.to_string()));
        }
    }
    let mut full = root.to_path_buf();
    for segment in segments {
        full.push(segment);
    }
    Ok(full)
}

fn local_entry(path: &str, name: &str, meta: &std::fs::Metadata, symlink: bool) -> DirEntry {
    let kind = if meta.is_dir() {
        EntryKind::Directory
    } else if meta.is_file() {
        EntryKind::File
    } else {
        EntryKind::Other
    };
    let hidden = if name.is_empty() {
        None
    } else {
        Some(name.starts_with('.'))
    };
    DirEntry {
        name: name.to_string(),
        path: path.to_string(),
        kind,
        size: if kind == EntryKind::Directory {
            None
        } else {
            Some(meta.len())
        },
        modified: meta.modified().ok(),
        etag: None,
        hidden,
        symlink,
    }
}

/// [`FileSystem`] backed by a local directory.
pub struct LocalFileSystem {
    root: PathBuf,
}

impl LocalFileSystem {
    /// Creates a local filesystem rooted at `root`.
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    /// Root directory of this filesystem.
    pub fn root(&self) -> &Path {
        &self.root
    }
}

impl FileSystem for LocalFileSystem {
    fn list<'a>(&'a self, path: &'a str) -> BoxFuture<'a, Result<DirEntries, ProtocolError>> {
        Box::pin(async move {
            let full = local_join(&self.root, path)?;
            let read_dir = tokio::fs::read_dir(&full)
                .await
                .map_err(|err| map_local_io(err, path))?;
            let (tx, rx) = mpsc::channel::<Result<Vec<DirEntry>, ProtocolError>>(4);
            let skipped = Arc::new(AtomicU64::new(0));
            let cancel = CancellationToken::new();
            let producer_cancel = cancel.clone();
            let producer_skipped = Arc::clone(&skipped);
            let base_path = path.to_string();
            let handle = tokio::spawn(async move {
                let mut read_dir = read_dir;
                let mut batch = Vec::with_capacity(DEFAULT_LIST_BATCH);
                let mut failed: Option<ProtocolError> = None;
                loop {
                    if producer_cancel.is_cancelled() {
                        return;
                    }
                    let next = tokio::select! {
                        _ = producer_cancel.cancelled() => return,
                        next = read_dir.next_entry() => next,
                    };
                    match next {
                        Ok(Some(entry)) => {
                            let file_name = match entry.file_name().into_string() {
                                Ok(name) => name,
                                Err(_) => {
                                    producer_skipped.fetch_add(1, Ordering::Relaxed);
                                    continue;
                                }
                            };
                            let child_path = if base_path.is_empty() {
                                file_name.clone()
                            } else {
                                format!("{base_path}/{file_name}")
                            };
                            let lstat = match tokio::fs::symlink_metadata(entry.path()).await {
                                Ok(meta) => meta,
                                Err(_) => {
                                    producer_skipped.fetch_add(1, Ordering::Relaxed);
                                    continue;
                                }
                            };
                            let is_symlink = lstat.file_type().is_symlink();
                            let metadata = if is_symlink {
                                match tokio::fs::metadata(entry.path()).await {
                                    Ok(meta) => meta,
                                    Err(_) => {
                                        producer_skipped.fetch_add(1, Ordering::Relaxed);
                                        continue;
                                    }
                                }
                            } else {
                                lstat
                            };
                            batch.push(local_entry(&child_path, &file_name, &metadata, is_symlink));
                            if batch.len() >= DEFAULT_LIST_BATCH {
                                let ready = std::mem::take(&mut batch);
                                if tx.send(Ok(ready)).await.is_err() {
                                    return;
                                }
                            }
                        }
                        Ok(None) => break,
                        Err(err) => {
                            failed = Some(map_local_io(err, &base_path));
                            break;
                        }
                    }
                }
                if !batch.is_empty() && tx.send(Ok(batch)).await.is_err() {
                    return;
                }
                if let Some(err) = failed {
                    let _ = tx.send(Err(err)).await;
                }
            });
            Ok(DirEntries::new(rx, skipped, handle, cancel))
        })
    }

    fn stat<'a>(&'a self, path: &'a str) -> BoxFuture<'a, Result<DirEntry, ProtocolError>> {
        Box::pin(async move {
            let full = local_join(&self.root, path)?;
            let lstat = tokio::fs::symlink_metadata(&full)
                .await
                .map_err(|err| map_local_io(err, path))?;
            let is_symlink = lstat.file_type().is_symlink();
            let meta = if is_symlink {
                tokio::fs::metadata(&full)
                    .await
                    .map_err(|err| map_local_io(err, path))?
            } else {
                lstat
            };
            let name = path.rsplit('/').next().unwrap_or("");
            Ok(local_entry(path, name, &meta, is_symlink))
        })
    }

    fn open<'a>(
        &'a self,
        path: &'a str,
    ) -> BoxFuture<'a, Result<Arc<dyn MediaSource>, ProtocolError>> {
        Box::pin(async move {
            let full = local_join(&self.root, path)?;
            let source = LocalFileSource::open(&full)
                .await
                .map_err(|err| match err {
                    ProtocolError::Io(io) => map_local_io(io, path),
                    other => other,
                })?;
            Ok(Arc::new(source) as Arc<dyn MediaSource>)
        })
    }

    fn read_small<'a>(
        &'a self,
        path: &'a str,
        max_bytes: u64,
    ) -> BoxFuture<'a, Result<Bytes, ProtocolError>> {
        Box::pin(async move {
            let full = local_join(&self.root, path)?;
            let budget = std::time::Duration::from_secs(30);
            let work = async {
                let meta = tokio::fs::metadata(&full)
                    .await
                    .map_err(|err| map_local_io(err, path))?;
                if !meta.is_file() {
                    return Err(ProtocolError::Unsupported(
                        "local path is not a regular file".to_string(),
                    ));
                }
                let file = tokio::fs::File::open(&full)
                    .await
                    .map_err(|err| map_local_io(err, path))?;
                let limit = max_bytes.saturating_add(1);
                let mut limited = file.take(limit);
                let mut buf = Vec::new();
                limited
                    .read_to_end(&mut buf)
                    .await
                    .map_err(|err| map_local_io(err, path))?;
                if buf.len() as u64 > max_bytes {
                    return Err(ProtocolError::TooLarge(format!(
                        "file exceeds {max_bytes} bytes"
                    )));
                }
                Ok(Bytes::from(buf))
            };
            match tokio::time::timeout(budget, work).await {
                Err(_) => Err(ProtocolError::Timeout(budget)),
                Ok(result) => result,
            }
        })
    }

    fn check(&self) -> BoxFuture<'_, Result<(), ProtocolError>> {
        Box::pin(async move {
            let budget = std::time::Duration::from_secs(30);
            let work = async {
                let meta = tokio::fs::metadata(&self.root)
                    .await
                    .map_err(|err| map_local_io(err, ""))?;
                if !meta.is_dir() {
                    return Err(ProtocolError::NotSupportedServer(
                        "local root is not a directory".to_string(),
                    ));
                }
                Ok(())
            };
            match tokio::time::timeout(budget, work).await {
                Err(_) => Err(ProtocolError::Timeout(budget)),
                Ok(result) => result,
            }
        })
    }

    fn directory_identity<'a>(&'a self, path: &'a str) -> BoxFuture<'a, Option<String>> {
        Box::pin(async move {
            let full = local_join(&self.root, path).ok()?;
            let meta = tokio::fs::metadata(&full).await.ok()?;
            if !meta.is_dir() {
                return None;
            }
            #[cfg(unix)]
            {
                use std::os::unix::fs::MetadataExt;
                Some(format!("{}:{}", meta.dev(), meta.ino()))
            }
            #[cfg(not(unix))]
            {
                tokio::fs::canonicalize(&full)
                    .await
                    .ok()
                    .and_then(|value| value.to_str().map(str::to_string))
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn listing_task_panic_is_reported_as_error() {
        let (tx, rx) = mpsc::channel::<Result<Vec<DirEntry>, ProtocolError>>(1);
        let skipped = Arc::new(AtomicU64::new(0));
        let cancel = CancellationToken::new();
        let handle = tokio::spawn(async move {
            let _tx = tx;
            panic!("simulated listing panic");
        });
        let mut entries = DirEntries::new(rx, skipped, handle, cancel);
        let batch = entries.next_batch().await;
        assert!(matches!(
            batch,
            Some(Err(ProtocolError::InvalidResponse(_)))
        ));
    }
}
