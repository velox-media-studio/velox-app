use std::sync::atomic::AtomicU64;
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use tokio::sync::mpsc;
use tokio::time::timeout;
use tokio_util::sync::CancellationToken;
use velox_protocol::source::BoxFuture;
use velox_protocol::{
    DirEntries, DirEntry, EntryKind, FileSystem, MediaSource, ProtocolError, DEFAULT_LIST_BATCH,
};

use crate::config::{SmbAuth, SmbConfig, DEFAULT_TIMEOUT};
use crate::error::{map_smb_error, ErrorPhase};
use crate::path::PathMapper;
use crate::pool::{probe_smb1, should_probe_smb1, Acquired, LiveHandle, Pool, PoolKind};
use crate::source::{read_all_with_reader, ReadFailure, SmbMediaSource};

/// One share advertised by an SMB server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SmbShare {
    /// Share name.
    pub name: String,
    /// Server-provided comment.
    pub comment: String,
    /// Whether the share is a hidden administrative share (name ends in `$`
    /// or the server marked it `STYPE_SPECIAL`).
    pub hidden: bool,
}

/// Lists all disk shares on `server` (host or host:port) including hidden
/// administrative shares, which are marked with [`SmbShare::hidden`].
pub async fn list_shares(server: &str, auth: &SmbAuth) -> Result<Vec<SmbShare>, ProtocolError> {
    let config = crate::config::build_client_config(server_addr(server), auth, DEFAULT_TIMEOUT);
    let work = async {
        let mut client = smb2::SmbClient::connect(config).await?;
        client
            .list_shares_with(smb2::ShareListOptions::new().include_hidden(true))
            .await
    };
    match timeout(DEFAULT_TIMEOUT, work).await {
        Err(_) => Err(ProtocolError::Unreachable("connection timed out".into())),
        Ok(Ok(shares)) => Ok(shares
            .into_iter()
            .map(|share| SmbShare {
                hidden: share.name.ends_with('$') || (share.share_type & 0x8000_0000) != 0,
                name: share.name,
                comment: share.comment,
            })
            .collect()),
        Ok(Err(err)) => {
            if should_probe_smb1(&err) && probe_host_smb1(server, DEFAULT_TIMEOUT).await {
                return Err(ProtocolError::NotSupportedServer(
                    "server only supports SMB1".into(),
                ));
            }
            Err(map_smb_error(err, ErrorPhase::Connect, DEFAULT_TIMEOUT))
        }
    }
}

async fn probe_host_smb1(server: &str, timeout_duration: Duration) -> bool {
    let addr = server_addr(server);
    if let Some((host, port)) = split_addr(&addr) {
        probe_smb1(&host, port, timeout_duration).await
    } else {
        false
    }
}

fn server_addr(server: &str) -> String {
    let server = server.trim();
    if let Some(rest) = server.strip_prefix('[') {
        if rest.contains("]:") {
            server.to_string()
        } else {
            format!("{server}:445")
        }
    } else {
        let colons = server.matches(':').count();
        if colons == 0 {
            format!("{server}:445")
        } else if colons == 1 {
            let (_, port) = server.rsplit_once(':').unwrap_or_default();
            if !port.is_empty() && port.chars().all(|c| c.is_ascii_digit()) {
                server.to_string()
            } else {
                format!("{server}:445")
            }
        } else {
            format!("[{server}]:445")
        }
    }
}

fn split_addr(addr: &str) -> Option<(String, u16)> {
    if let Some(rest) = addr.strip_prefix('[') {
        let (host, port_part) = rest.split_once("]:")?;
        let port = port_part.parse().ok()?;
        Some((host.to_string(), port))
    } else {
        let (host, port) = addr.rsplit_once(':')?;
        if host.contains(':') {
            return None;
        }
        let port = port.parse().ok()?;
        Some((host.to_string(), port))
    }
}

struct FsInner {
    config: Arc<SmbConfig>,
    mapper: PathMapper,
    pool: Pool,
}

/// Read-only SMB2/3 [`FileSystem`] backend.
///
/// Symbolic links and other reparse points reported by the server are not
/// followed: listings and [`stat`](FileSystem::stat) return them as
/// [`EntryKind::Other`] with `symlink = true`. Servers that flatten a server-side
/// symlink to its target in directory listings (Samba does) report the target
/// type instead.
#[derive(Clone)]
pub struct SmbFileSystem {
    inner: Arc<FsInner>,
}

impl std::fmt::Debug for SmbFileSystem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SmbFileSystem")
            .field("host", &self.inner.config.host)
            .field("port", &self.inner.config.port)
            .field("share", &self.inner.config.share)
            .finish()
    }
}

impl SmbFileSystem {
    /// Creates a filesystem bound to an SMB share.
    pub fn new(config: SmbConfig) -> Result<Self, ProtocolError> {
        if config.host.trim().is_empty()
            || config.port == 0
            || config.share.is_empty()
            || config.share.contains(['/', '\\', '\0'])
            || config.timeout.is_zero()
            || config.max_connections == 0
        {
            return Err(ProtocolError::InvalidPath(
                "invalid SMB configuration".into(),
            ));
        }
        if let SmbAuth::Credentials { username, .. } = &config.auth {
            if username.is_empty() {
                return Err(ProtocolError::InvalidPath(
                    "invalid SMB configuration".into(),
                ));
            }
        }
        let mapper = PathMapper::new(&config.root)?;
        let config = Arc::new(config);
        let pool = Pool::new(Arc::clone(&config));
        Ok(Self {
            inner: Arc::new(FsInner {
                config,
                mapper,
                pool,
            }),
        })
    }

    /// Underlying configuration.
    pub fn config(&self) -> &SmbConfig {
        &self.inner.config
    }

    fn resolve(&self, path: &str) -> Result<String, ProtocolError> {
        self.inner.mapper.resolve(path)
    }

    async fn open_metadata_with_retry<F, Fut, T>(&self, mut op: F) -> Result<T, ProtocolError>
    where
        F: FnMut(LiveHandle) -> Fut,
        Fut: std::future::Future<Output = Result<T, smb2::Error>>,
    {
        let Acquired { mut live, lease } = self.inner.pool.acquire(PoolKind::Metadata).await?;
        let mut retries = 0u8;
        loop {
            match op(live.clone()).await {
                Ok(value) => return Ok(value),
                Err(err) => {
                    let mapped =
                        map_smb_error(err, ErrorPhase::Operation, self.inner.config.timeout);
                    if retries == 0 && is_transport_error(&mapped) {
                        retries += 1;
                        live = lease.reconnect(live.generation).await?;
                        continue;
                    }
                    return Err(mapped);
                }
            }
        }
    }
}

fn is_transport_error(err: &ProtocolError) -> bool {
    matches!(
        err,
        ProtocolError::Interrupted(_) | ProtocolError::Unreachable(_)
    )
}

fn map_directory_entry(base: &str, entry: smb2::DirectoryEntry) -> DirEntry {
    let symlink = entry.is_link();
    let kind = if symlink {
        EntryKind::Other
    } else if entry.is_directory {
        EntryKind::Directory
    } else {
        EntryKind::File
    };
    let name = entry.name;
    let path = if base.is_empty() {
        name.clone()
    } else {
        format!("{base}/{name}")
    };
    let size = if kind == EntryKind::File {
        Some(entry.size)
    } else {
        None
    };
    let hidden = Some(entry.attributes.is_hidden() || name.starts_with('.'));
    DirEntry {
        name,
        path,
        kind,
        size,
        modified: entry.modified.to_system_time(),
        etag: None,
        hidden,
        symlink,
    }
}

fn stat_entry(path: &str, info: &smb2::FileInfo) -> DirEntry {
    let name = path.rsplit('/').next().unwrap_or("").to_string();
    let symlink = info.is_link();
    let kind = if symlink {
        EntryKind::Other
    } else if info.is_directory {
        EntryKind::Directory
    } else {
        EntryKind::File
    };
    DirEntry {
        name: name.clone(),
        path: path.to_string(),
        kind,
        size: if kind == EntryKind::File {
            Some(info.size)
        } else {
            None
        },
        modified: info.modified.to_system_time(),
        etag: None,
        hidden: Some(info.attributes.is_hidden() || name.starts_with('.')),
        symlink,
    }
}

impl FileSystem for SmbFileSystem {
    fn list<'a>(&'a self, path: &'a str) -> BoxFuture<'a, Result<DirEntries, ProtocolError>> {
        Box::pin(async move {
            let rel = self.resolve(path)?;
            let Acquired { mut live, lease } = self.inner.pool.acquire(PoolKind::Metadata).await?;
            let mut retries = 0u8;
            let reader = loop {
                let tree = live.tree.clone();
                match tree.open_directory_reader(live.conn.clone(), &rel).await {
                    Ok(reader) => break reader,
                    Err(err) => {
                        let mapped =
                            map_smb_error(err, ErrorPhase::Operation, self.inner.config.timeout);
                        if retries == 0 && is_transport_error(&mapped) {
                            retries += 1;
                            live = lease.reconnect(live.generation).await?;
                            continue;
                        }
                        return Err(mapped);
                    }
                }
            };

            let config = Arc::clone(&self.inner.config);
            let base_path = path.to_string();
            let (tx, rx) = mpsc::channel::<Result<Vec<DirEntry>, ProtocolError>>(4);
            let skipped = Arc::new(AtomicU64::new(0));
            let cancel = CancellationToken::new();
            let producer_cancel = cancel.clone();
            let handle = tokio::spawn(async move {
                let _lease = lease;
                let mut reader = reader;
                loop {
                    let next = tokio::select! {
                        _ = producer_cancel.cancelled() => return,
                        next = reader.next_batch() => next,
                    };
                    match next {
                        Ok(Some(batch)) => {
                            let mut entries = Vec::with_capacity(batch.len());
                            for entry in batch {
                                if entry.name == "." || entry.name == ".." {
                                    continue;
                                }
                                entries.push(map_directory_entry(&base_path, entry));
                            }
                            for chunk in entries.chunks(DEFAULT_LIST_BATCH) {
                                if producer_cancel.is_cancelled() {
                                    return;
                                }
                                if tx.send(Ok(chunk.to_vec())).await.is_err() {
                                    return;
                                }
                            }
                        }
                        Ok(None) => break,
                        Err(err) => {
                            let mapped = map_smb_error(err, ErrorPhase::Operation, config.timeout);
                            let _ = tx.send(Err(mapped)).await;
                            break;
                        }
                    }
                }
            });
            Ok(DirEntries::new(rx, skipped, handle, cancel))
        })
    }

    fn stat<'a>(&'a self, path: &'a str) -> BoxFuture<'a, Result<DirEntry, ProtocolError>> {
        Box::pin(async move {
            let rel = self.resolve(path)?;
            let live_result = self
                .open_metadata_with_retry(|live| {
                    let rel = rel.clone();
                    async move {
                        let mut conn = live.conn;
                        live.tree.stat(&mut conn, &rel).await
                    }
                })
                .await?;
            Ok(stat_entry(path, &live_result))
        })
    }

    fn open<'a>(
        &'a self,
        path: &'a str,
    ) -> BoxFuture<'a, Result<Arc<dyn MediaSource>, ProtocolError>> {
        Box::pin(async move {
            let rel = self.resolve(path)?;
            let Acquired { mut live, lease } = self.inner.pool.acquire(PoolKind::Playback).await?;
            let mut retries = 0u8;
            let reader = loop {
                let tree = Arc::new(live.tree.clone());
                match tree.open_file_reader(live.conn.clone(), &rel).await {
                    Ok(reader) => {
                        if reader.info().is_directory {
                            let _ = reader.close().await;
                            return Err(ProtocolError::Unsupported(
                                "path is not a regular file".into(),
                            ));
                        }
                        break reader;
                    }
                    Err(err) => {
                        let mapped =
                            map_smb_error(err, ErrorPhase::Operation, self.inner.config.timeout);
                        if retries == 0 && is_transport_error(&mapped) {
                            retries += 1;
                            live = lease.reconnect(live.generation).await?;
                            continue;
                        }
                        return Err(mapped);
                    }
                }
            };
            let mime = velox_protocol::guess_mime(std::path::Path::new(path)).to_string();
            let source = SmbMediaSource::new(
                Arc::clone(&self.inner.config),
                lease,
                live,
                reader,
                rel,
                mime,
            );
            Ok(Arc::new(source) as Arc<dyn MediaSource>)
        })
    }

    fn read_small<'a>(
        &'a self,
        path: &'a str,
        max_bytes: u64,
    ) -> BoxFuture<'a, Result<Bytes, ProtocolError>> {
        Box::pin(async move {
            let rel = self.resolve(path)?;
            let Acquired { mut live, lease } = self.inner.pool.acquire(PoolKind::Metadata).await?;
            let mut retries = 0u8;
            loop {
                let result =
                    read_small_with_live(&live, &rel, max_bytes, self.inner.config.timeout).await;
                match result {
                    Ok(bytes) => return Ok(bytes),
                    Err(err) => {
                        if retries == 0 && is_transport_error(&err) {
                            retries += 1;
                            live = lease.reconnect(live.generation).await?;
                            continue;
                        }
                        return Err(err);
                    }
                }
            }
        })
    }

    fn check(&self) -> BoxFuture<'_, Result<(), ProtocolError>> {
        Box::pin(async move {
            let root = self.inner.mapper.resolve("")?;
            let Acquired { mut live, lease } = self.inner.pool.acquire_check().await?;
            let mut retries = 0u8;
            loop {
                let tree = live.tree.clone();
                match tree.open_directory_reader(live.conn.clone(), &root).await {
                    Ok(reader) => {
                        let _ = reader.close().await;
                        drop(lease);
                        return Ok(());
                    }
                    Err(err) => {
                        let mapped =
                            map_smb_error(err, ErrorPhase::Check, self.inner.config.timeout);
                        if retries == 0 && is_transport_error(&mapped) {
                            retries += 1;
                            live = lease.reconnect_check(live.generation).await?;
                            continue;
                        }
                        return Err(mapped);
                    }
                }
            }
        })
    }
}

async fn read_small_with_live(
    live: &LiveHandle,
    rel: &str,
    max_bytes: u64,
    timeout_duration: Duration,
) -> Result<Bytes, ProtocolError> {
    let tree = Arc::new(live.tree.clone());
    let reader = match timeout(
        timeout_duration,
        tree.open_file_reader(live.conn.clone(), rel),
    )
    .await
    {
        Err(_) => return Err(ProtocolError::Timeout(timeout_duration)),
        Ok(Err(err)) => return Err(map_smb_error(err, ErrorPhase::Operation, timeout_duration)),
        Ok(Ok(reader)) => reader,
    };
    let info = reader.info();
    if info.is_directory {
        let _ = reader.close().await;
        return Err(ProtocolError::Unsupported(
            "path is not a regular file".into(),
        ));
    }
    if info.size > max_bytes {
        let _ = reader.close().await;
        return Err(ProtocolError::TooLarge(format!(
            "file exceeds {max_bytes} bytes"
        )));
    }
    let len = usize::try_from(info.size)
        .map_err(|_| ProtocolError::TooLarge("file is too large for this platform".into()))?;
    let reader = Arc::new(reader);
    let read_result = timeout(
        timeout_duration,
        read_all_with_reader(&reader, live.max_read, 0, len),
    )
    .await;
    let close_result = match Arc::try_unwrap(reader) {
        Ok(reader) => reader.close().await,
        Err(_) => Ok(()),
    };
    let data = match read_result {
        Err(_) => return Err(ProtocolError::Timeout(timeout_duration)),
        Ok(Ok(data)) => data,
        Ok(Err((_, ReadFailure::Smb(err)))) => {
            return Err(map_smb_error(err, ErrorPhase::Operation, timeout_duration))
        }
        Ok(Err((_, ReadFailure::Short))) => {
            return Err(ProtocolError::Interrupted("short read from SMB".into()))
        }
    };
    if let Err(err) = close_result {
        let mapped = map_smb_error(err, ErrorPhase::Operation, timeout_duration);
        if is_transport_error(&mapped) {
            return Err(mapped);
        }
    }
    Ok(Bytes::from(data))
}

impl SmbFileSystem {
    /// Lists shares on the configured host using the configured credentials.
    pub async fn list_shares(&self) -> Result<Vec<SmbShare>, ProtocolError> {
        let server = if self.inner.config.port == 445 {
            self.inner.config.host.clone()
        } else {
            format!("{}:{}", self.inner.config.host, self.inner.config.port)
        };
        list_shares(&server, &self.inner.config.auth).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use smb2::pack::FileTime;
    use smb2::{DirectoryEntry, FileAttributes, ReparseTag};

    fn directory_entry(name: &str) -> DirectoryEntry {
        let mut entry = DirectoryEntry::default();
        entry.name = name.into();
        entry.modified = FileTime::ZERO;
        entry
    }

    #[test]
    fn maps_hidden_attributes_and_dot_names() {
        let mut entry = directory_entry("dos-hidden.txt");
        entry.size = 10;
        entry.attributes = FileAttributes::new(FileAttributes::HIDDEN);
        let mapped = map_directory_entry("folder", entry);
        assert_eq!(mapped.name, "dos-hidden.txt");
        assert_eq!(mapped.path, "folder/dos-hidden.txt");
        assert_eq!(mapped.kind, EntryKind::File);
        assert_eq!(mapped.size, Some(10));
        assert_eq!(mapped.hidden, Some(true));

        let entry = directory_entry(".dot");
        let mapped = map_directory_entry("", entry);
        assert_eq!(mapped.path, ".dot");
        assert_eq!(mapped.hidden, Some(true));

        let mut entry = directory_entry("visible.txt");
        entry.attributes = FileAttributes::new(FileAttributes::NORMAL);
        let mapped = map_directory_entry("", entry);
        assert_eq!(mapped.hidden, Some(false));

        // Raw Unicode names (including NFD) are preserved byte-for-byte.
        let nfd = "cafe\u{301} 😀 #%?.txt";
        let entry = directory_entry(nfd);
        let mapped = map_directory_entry("dir", entry);
        assert_eq!(mapped.name, nfd);
        assert_eq!(mapped.path, format!("dir/{nfd}"));
    }

    #[test]
    fn maps_symlinks_as_other_and_preserves_directory_kind() {
        let mut link = directory_entry("shortcut");
        link.attributes = FileAttributes::new(FileAttributes::REPARSE_POINT);
        link.reparse_tag = Some(ReparseTag::SYMLINK);
        let mapped = map_directory_entry("", link);
        assert_eq!(mapped.kind, EntryKind::Other);
        assert!(mapped.symlink);
        assert_eq!(mapped.size, None);

        let mut dir = directory_entry("subdir");
        dir.is_directory = true;
        let mapped = map_directory_entry("", dir);
        assert_eq!(mapped.kind, EntryKind::Directory);
        assert!(!mapped.symlink);
        assert_eq!(mapped.size, None);
    }
}
