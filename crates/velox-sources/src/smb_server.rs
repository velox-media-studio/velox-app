use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bytes::Bytes;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
use velox_protocol::source::BoxFuture;
use velox_protocol::{
    path_segments, DirEntries, DirEntry, EntryKind, FileSystem, MediaSource, ProtocolError,
    DEFAULT_LIST_BATCH,
};
use velox_smb::{
    check_shares_with_gate, list_shares_with_gate, SmbAuth, SmbAuthGate, SmbConfig, SmbFileSystem,
    SmbShare,
};

const MAX_CACHED_SHARES: usize = 8;

struct ShareSlot {
    fs: SmbFileSystem,
    active_opens: AtomicUsize,
    last_used: AtomicU64,
}

impl ShareSlot {
    fn touch(&self, seq: u64) {
        self.last_used.store(seq, Ordering::Relaxed);
    }
}

struct ShareCache {
    entries: HashMap<String, Arc<ShareSlot>>,
    listed: Vec<SmbShare>,
}

struct ServerInner {
    host: String,
    port: u16,
    auth: SmbAuth,
    auth_gate: SmbAuthGate,
    timeout: Duration,
    cache: Mutex<ShareCache>,
    sequence: AtomicU64,
}

/// A single SMB source representing a whole server. The root lists disk
/// shares; the first path segment names the share and the rest is handed to
/// that share's [`SmbFileSystem`]. Share connections are created lazily and up
/// to eight idle share filesystems are kept.
#[derive(Clone)]
pub struct SmbServerFileSystem {
    inner: Arc<ServerInner>,
}

impl std::fmt::Debug for SmbServerFileSystem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SmbServerFileSystem")
            .field("port", &self.inner.port)
            .finish()
    }
}

impl SmbServerFileSystem {
    pub fn new(host: impl Into<String>, port: u16, auth: SmbAuth, timeout: Duration) -> Self {
        Self {
            inner: Arc::new(ServerInner {
                host: host.into(),
                port,
                auth,
                auth_gate: SmbAuthGate::new(),
                timeout,
                cache: Mutex::new(ShareCache {
                    entries: HashMap::new(),
                    listed: Vec::new(),
                }),
                sequence: AtomicU64::new(0),
            }),
        }
    }

    fn server_addr(&self) -> String {
        format_host_port(&self.inner.host, self.inner.port)
    }

    fn next_seq(&self) -> u64 {
        self.inner.sequence.fetch_add(1, Ordering::Relaxed) + 1
    }

    async fn fetch_shares(&self, force_login: bool) -> Result<Vec<SmbShare>, ProtocolError> {
        let server = self.server_addr();
        let shares = if force_login {
            check_shares_with_gate(&server, &self.inner.auth, &self.inner.auth_gate).await?
        } else {
            list_shares_with_gate(&server, &self.inner.auth, &self.inner.auth_gate).await?
        };
        let mut cache = self
            .inner
            .cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        cache.listed = shares.clone();
        Ok(shares)
    }

    fn get_share_slot(&self, share: &str) -> Result<Arc<ShareSlot>, ProtocolError> {
        let key = share.to_ascii_lowercase();
        let seq = self.next_seq();
        let mut cache = self
            .inner
            .cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(slot) = cache.entries.get(&key) {
            slot.touch(seq);
            return Ok(Arc::clone(slot));
        }
        if cache.entries.len() >= MAX_CACHED_SHARES {
            let victim = cache
                .entries
                .iter()
                .filter(|(_, slot)| slot.active_opens.load(Ordering::SeqCst) == 0)
                .min_by_key(|(_, slot)| slot.last_used.load(Ordering::Relaxed))
                .map(|(key, _)| key.clone());
            if let Some(victim) = victim {
                cache.entries.remove(&victim);
            }
        }
        let config = SmbConfig::new(&self.inner.host, share, self.inner.auth.clone())
            .with_port(self.inner.port)
            .with_timeout(self.inner.timeout);
        let fs = SmbFileSystem::with_auth_gate(config, self.inner.auth_gate.clone())?;
        let slot = Arc::new(ShareSlot {
            fs,
            active_opens: AtomicUsize::new(0),
            last_used: AtomicU64::new(seq),
        });
        if cache.entries.len() < MAX_CACHED_SHARES {
            cache.entries.insert(key, Arc::clone(&slot));
        }
        Ok(slot)
    }

    fn split_path<'a>(&self, path: &'a str) -> Result<Option<(&'a str, String)>, ProtocolError> {
        let segments = path_segments(path)?;
        if segments.is_empty() {
            return Ok(None);
        }
        let share = segments[0];
        let rest = segments[1..].join("/");
        Ok(Some((share, rest)))
    }
}

fn format_host_port(host: &str, port: u16) -> String {
    if host.starts_with('[') || host.contains(':') {
        if host.starts_with('[') {
            format!("{host}:{port}")
        } else {
            format!("[{host}]:{port}")
        }
    } else {
        format!("{host}:{port}")
    }
}

struct TrackedMediaSource {
    inner: Arc<dyn MediaSource>,
    slot: Arc<ShareSlot>,
}

impl Drop for TrackedMediaSource {
    fn drop(&mut self) {
        self.slot.active_opens.fetch_sub(1, Ordering::SeqCst);
    }
}

impl MediaSource for TrackedMediaSource {
    fn max_parallel_reads(&self) -> usize {
        self.inner.max_parallel_reads()
    }

    fn is_unreachable(&self) -> bool {
        self.inner.is_unreachable()
    }

    fn network_changed(&self) {
        self.inner.network_changed()
    }

    fn reconnects(&self) -> (u64, std::time::Duration) {
        self.inner.reconnects()
    }

    fn silence_limit(&self) -> Option<std::time::Duration> {
        self.inner.silence_limit()
    }

    fn parallel_link(&self) -> Option<std::sync::Arc<velox_protocol::LinkState>> {
        self.inner.parallel_link()
    }

    fn content_length(&self) -> u64 {
        self.inner.content_length()
    }

    fn content_type(&self) -> &str {
        self.inner.content_type()
    }

    fn read_at(&self, offset: u64, len: usize) -> BoxFuture<'_, Result<Bytes, ProtocolError>> {
        self.inner.read_at(offset, len)
    }
}

fn rewrite_listing(inner: DirEntries, prefix: String) -> DirEntries {
    let (tx, rx) = mpsc::channel::<Result<Vec<DirEntry>, ProtocolError>>(4);
    let skipped = Arc::new(AtomicU64::new(0));
    let cancel = CancellationToken::new();
    let worker_cancel = cancel.clone();
    let worker_skipped = Arc::clone(&skipped);
    let handle = tokio::spawn(async move {
        let mut inner = inner;
        let mut failed: Option<ProtocolError> = None;
        loop {
            let next = tokio::select! {
                _ = worker_cancel.cancelled() => return,
                next = inner.next_batch() => next,
            };
            match next {
                Some(Ok(mut batch)) => {
                    for entry in &mut batch {
                        entry.path = if entry.path.is_empty() {
                            prefix.trim_end_matches('/').to_string()
                        } else {
                            format!("{prefix}{}", entry.path)
                        };
                    }
                    if tx.send(Ok(batch)).await.is_err() {
                        return;
                    }
                }
                Some(Err(err)) => {
                    failed = Some(err);
                    break;
                }
                None => break,
            }
        }
        let skipped_inner = inner.skipped();
        worker_skipped.fetch_add(skipped_inner, Ordering::Relaxed);
        if let Some(err) = failed {
            let _ = tx.send(Err(err)).await;
        }
    });
    DirEntries::new(rx, skipped, handle, cancel)
}

fn batch_listing(entries: Vec<DirEntry>) -> DirEntries {
    let (tx, rx) = mpsc::channel::<Result<Vec<DirEntry>, ProtocolError>>(1);
    let skipped = Arc::new(AtomicU64::new(0));
    tokio::spawn(async move {
        for chunk in entries.chunks(DEFAULT_LIST_BATCH) {
            if tx.send(Ok(chunk.to_vec())).await.is_err() {
                return;
            }
        }
    });
    DirEntries::from_receiver(rx, skipped)
}

impl FileSystem for SmbServerFileSystem {
    fn list<'a>(&'a self, path: &'a str) -> BoxFuture<'a, Result<DirEntries, ProtocolError>> {
        Box::pin(async move {
            match self.split_path(path)? {
                None => {
                    let shares = self.fetch_shares(false).await?;
                    let entries = shares
                        .into_iter()
                        .filter(|share| !share.hidden)
                        .map(|share| DirEntry {
                            name: share.name.clone(),
                            path: share.name,
                            kind: EntryKind::Directory,
                            size: None,
                            modified: None,
                            etag: None,
                            hidden: Some(share.hidden),
                            symlink: false,
                        })
                        .collect();
                    Ok(batch_listing(entries))
                }
                Some((share, rest)) => {
                    let slot = self.get_share_slot(share)?;
                    let listing = slot.fs.list(&rest).await?;
                    Ok(rewrite_listing(listing, format!("{share}/")))
                }
            }
        })
    }

    fn stat<'a>(&'a self, path: &'a str) -> BoxFuture<'a, Result<DirEntry, ProtocolError>> {
        Box::pin(async move {
            match self.split_path(path)? {
                None => Ok(DirEntry {
                    name: String::new(),
                    path: String::new(),
                    kind: EntryKind::Directory,
                    size: None,
                    modified: None,
                    etag: None,
                    hidden: None,
                    symlink: false,
                }),
                Some((share, rest)) => {
                    if rest.is_empty() {
                        let listed = {
                            let cache = self
                                .inner
                                .cache
                                .lock()
                                .unwrap_or_else(|poisoned| poisoned.into_inner());
                            cache
                                .listed
                                .iter()
                                .any(|item| item.name.eq_ignore_ascii_case(share))
                        };
                        if listed {
                            return Ok(DirEntry {
                                name: share.to_string(),
                                path: share.to_string(),
                                kind: EntryKind::Directory,
                                size: None,
                                modified: None,
                                etag: None,
                                hidden: Some(false),
                                symlink: false,
                            });
                        }
                    }
                    let slot = self.get_share_slot(share)?;
                    if rest.is_empty() {
                        slot.fs.connect_normal().await?;
                        return Ok(DirEntry {
                            name: share.to_string(),
                            path: share.to_string(),
                            kind: EntryKind::Directory,
                            size: None,
                            modified: None,
                            etag: None,
                            hidden: Some(share.ends_with('$')),
                            symlink: false,
                        });
                    }
                    let mut entry = slot.fs.stat(&rest).await?;
                    entry.path = format!("{share}/{}", entry.path);
                    Ok(entry)
                }
            }
        })
    }

    fn open<'a>(
        &'a self,
        path: &'a str,
    ) -> BoxFuture<'a, Result<Arc<dyn MediaSource>, ProtocolError>> {
        Box::pin(async move {
            let Some((share, rest)) = self.split_path(path)? else {
                return Err(ProtocolError::Unsupported(
                    "path does not name a file".into(),
                ));
            };
            if rest.is_empty() {
                return Err(ProtocolError::Unsupported(
                    "path does not name a file".into(),
                ));
            }
            let slot = self.get_share_slot(share)?;
            let source = slot.fs.open(&rest).await?;
            slot.active_opens.fetch_add(1, Ordering::SeqCst);
            Ok(Arc::new(TrackedMediaSource {
                inner: source,
                slot,
            }) as Arc<dyn MediaSource>)
        })
    }

    fn read_small<'a>(
        &'a self,
        path: &'a str,
        max_bytes: u64,
    ) -> BoxFuture<'a, Result<Bytes, ProtocolError>> {
        Box::pin(async move {
            let Some((share, rest)) = self.split_path(path)? else {
                return Err(ProtocolError::Unsupported(
                    "path does not name a file".into(),
                ));
            };
            if rest.is_empty() {
                return Err(ProtocolError::Unsupported(
                    "path does not name a file".into(),
                ));
            }
            let slot = self.get_share_slot(share)?;
            slot.fs.read_small(&rest, max_bytes).await
        })
    }

    fn check(&self) -> BoxFuture<'_, Result<(), ProtocolError>> {
        Box::pin(async move {
            let _ = self.fetch_shares(true).await?;
            Ok(())
        })
    }

    fn directory_identity<'a>(&'a self, path: &'a str) -> BoxFuture<'a, Option<String>> {
        Box::pin(async move {
            let Ok(Some((share, rest))) = self.split_path(path) else {
                return None;
            };
            let Ok(slot) = self.get_share_slot(share) else {
                return None;
            };
            slot.fs
                .directory_identity(&rest)
                .await
                .map(|identity| format!("{share}:{identity}"))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fake(AtomicUsize);

    impl MediaSource for Fake {
        fn content_length(&self) -> u64 {
            0
        }
        fn content_type(&self) -> &str {
            ""
        }
        fn read_at(&self, _: u64, _: usize) -> BoxFuture<'_, Result<Bytes, ProtocolError>> {
            Box::pin(async { Ok(Bytes::new()) })
        }
        fn max_parallel_reads(&self) -> usize {
            3
        }
        fn is_unreachable(&self) -> bool {
            true
        }
        fn network_changed(&self) {
            self.0.fetch_add(1, Ordering::SeqCst);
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
    }

    #[test]
    fn an_opened_share_file_passes_the_link_through() {
        let auth = velox_smb::SmbAuth::credentials("user", "secret");
        let config = velox_smb::SmbConfig::new("127.0.0.1", "share", auth);
        let slot = Arc::new(ShareSlot {
            fs: SmbFileSystem::new(config).unwrap(),
            active_opens: AtomicUsize::new(1),
            last_used: AtomicU64::new(0),
        });
        let fake = Arc::new(Fake(AtomicUsize::new(0)));
        let tracked = TrackedMediaSource {
            inner: fake.clone(),
            slot,
        };
        assert_eq!(
            tracked.silence_limit(),
            Some(std::time::Duration::from_secs(33))
        );
        assert_eq!(tracked.max_parallel_reads(), 3);
        assert!(tracked.is_unreachable());
        tracked.network_changed();
        assert_eq!(fake.0.load(Ordering::SeqCst), 1);
        assert_eq!(
            tracked.reconnects(),
            (7, std::time::Duration::from_millis(9))
        );
    }
}
