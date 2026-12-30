use bytes::Bytes;
use futures_util::future::try_join_all;
use smb2::pack::FileTime;
use smb2::FileReader;
use std::sync::Arc;
use tokio::sync::Mutex;
use tokio::time::timeout;
use velox_protocol::source::BoxFuture;
use velox_protocol::{MediaSource, ProtocolError};

use crate::config::SmbConfig;
use crate::error::{map_smb_error, ErrorPhase};
use crate::pool::{LiveHandle, SlotLease};

/// Maximum number of SMB READ requests sent at once for one logical read.
pub(crate) const MAX_PARALLEL_READS: usize = 4;

pub(crate) enum ReadFailure {
    Smb(smb2::Error),
    Short,
}

/// Splits a logical read into requests no larger than the server's read cap.
pub(crate) fn split_read(offset: u64, len: usize, max_read: u32) -> Vec<(u64, usize)> {
    if len == 0 {
        return Vec::new();
    }
    let cap = (max_read.max(1)) as usize;
    let mut chunks = Vec::new();
    let mut pos = offset;
    let mut remaining = len;
    while remaining > 0 {
        let take = remaining.min(cap);
        chunks.push((pos, take));
        pos = pos.saturating_add(take as u64);
        remaining -= take;
    }
    chunks
}

async fn fetch_chunks_with<F, Fut>(
    chunks: Vec<(u64, usize)>,
    mut fetch: F,
) -> Result<Vec<u8>, (Vec<u8>, ReadFailure)>
where
    F: FnMut(u64, usize) -> Fut,
    Fut: std::future::Future<Output = Result<Vec<u8>, smb2::Error>>,
{
    let mut out = Vec::new();
    for group in chunks.chunks(MAX_PARALLEL_READS) {
        let futures = group.iter().map(|(off, take)| fetch(*off, *take));
        let results = match try_join_all(futures).await {
            Ok(results) => results,
            Err(err) => return Err((out, ReadFailure::Smb(err))),
        };
        for (data, (_, expected)) in results.into_iter().zip(group.iter()) {
            if data.len() != *expected {
                return Err((out, ReadFailure::Short));
            }
            out.extend_from_slice(&data);
        }
    }
    Ok(out)
}

pub(crate) async fn read_all_with_reader(
    reader: &Arc<FileReader>,
    max_read: u32,
    offset: u64,
    len: usize,
) -> Result<Vec<u8>, (Vec<u8>, ReadFailure)> {
    let chunks = split_read(offset, len, max_read);
    fetch_chunks_with(chunks, |off, take| {
        let reader = Arc::clone(reader);
        async move { reader.read_at(off, take as u64).await }
    })
    .await
}

struct SourceState {
    reader: Option<Arc<FileReader>>,
    generation: u64,
    max_read: u32,
    needs_reopen: bool,
    changed: bool,
}

pub(crate) struct SmbMediaSource {
    inner: Arc<SourceInner>,
}

struct SourceInner {
    config: Arc<SmbConfig>,
    lease: SlotLease,
    rel_path: String,
    size: u64,
    modified: FileTime,
    mime: String,
    state: Mutex<SourceState>,
    reopen_lock: Mutex<()>,
}

impl SmbMediaSource {
    pub(crate) fn new(
        config: Arc<SmbConfig>,
        lease: SlotLease,
        live: LiveHandle,
        reader: FileReader,
        rel_path: String,
        mime: String,
    ) -> Self {
        let info = reader.info();
        let size = info.size;
        let modified = info.modified;
        let state = SourceState {
            reader: Some(Arc::new(reader)),
            generation: live.generation,
            max_read: live.max_read,
            needs_reopen: false,
            changed: false,
        };
        Self {
            inner: Arc::new(SourceInner {
                config,
                lease,
                rel_path,
                size,
                modified,
                mime,
                state: Mutex::new(state),
                reopen_lock: Mutex::new(()),
            }),
        }
    }
}

impl MediaSource for SmbMediaSource {
    fn content_length(&self) -> u64 {
        self.inner.size
    }

    fn content_type(&self) -> &str {
        &self.inner.mime
    }

    fn read_at(&self, offset: u64, len: usize) -> BoxFuture<'_, Result<Bytes, ProtocolError>> {
        let inner = Arc::clone(&self.inner);
        Box::pin(async move { inner.read_at(offset, len).await })
    }
}

impl SourceInner {
    async fn read_at(&self, offset: u64, len: usize) -> Result<Bytes, ProtocolError> {
        if offset >= self.size || len == 0 {
            return Ok(Bytes::new());
        }
        let to_read = (len as u64).min(self.size - offset) as usize;
        let (reader, generation, max_read) = self.ensure_reader().await?;
        let attempt = timeout(
            self.config.timeout,
            read_all_with_reader(&reader, max_read, offset, to_read),
        )
        .await;
        match attempt {
            Err(_) => Err(ProtocolError::Timeout(self.config.timeout)),
            Ok(Ok(data)) => Ok(Bytes::from(data)),
            Ok(Err((data, failure))) => {
                let is_short = matches!(failure, ReadFailure::Short);
                let mapped = match failure {
                    ReadFailure::Short => ProtocolError::Interrupted("short read from SMB".into()),
                    ReadFailure::Smb(err) => {
                        map_smb_error(err, ErrorPhase::Read, self.config.timeout)
                    }
                };
                if is_connection_error(&mapped) || is_short {
                    self.mark_stale(generation).await;
                }
                if !data.is_empty() {
                    Ok(Bytes::from(data))
                } else {
                    Err(mapped)
                }
            }
        }
    }

    async fn mark_stale(&self, generation: u64) {
        let mut state = self.state.lock().await;
        if state.generation == generation && state.reader.is_some() {
            state.needs_reopen = true;
        }
    }

    async fn ensure_reader(&self) -> Result<(Arc<FileReader>, u64, u32), ProtocolError> {
        {
            let state = self.state.lock().await;
            if state.changed {
                return Err(ProtocolError::SourceChanged);
            }
            if !state.needs_reopen {
                if let Some(reader) = &state.reader {
                    return Ok((Arc::clone(reader), state.generation, state.max_read));
                }
            }
        }

        let _reopen_guard = self.reopen_lock.lock().await;
        {
            let state = self.state.lock().await;
            if state.changed {
                return Err(ProtocolError::SourceChanged);
            }
            if !state.needs_reopen {
                if let Some(reader) = &state.reader {
                    return Ok((Arc::clone(reader), state.generation, state.max_read));
                }
            }
        }

        let failed_generation = {
            let state = self.state.lock().await;
            state.generation
        };
        let live = self.lease.reconnect(failed_generation).await?;
        let tree = Arc::new(live.tree.clone());
        let opened = timeout(
            self.config.timeout,
            tree.open_file_reader(live.conn.clone(), &self.rel_path),
        )
        .await;
        let reader = match opened {
            Err(_) => {
                self.lease.invalidate(live.generation).await;
                let mut state = self.state.lock().await;
                state.generation = live.generation;
                state.needs_reopen = true;
                return Err(ProtocolError::Interrupted("reconnect timed out".into()));
            }
            Ok(Err(err)) => {
                let mapped = map_smb_error(err, ErrorPhase::Read, self.config.timeout);
                if is_connection_error(&mapped) {
                    self.lease.invalidate(live.generation).await;
                    let mut state = self.state.lock().await;
                    state.generation = live.generation;
                    state.needs_reopen = true;
                }
                return Err(mapped);
            }
            Ok(Ok(reader)) => reader,
        };

        let info = reader.info();
        if info.is_directory {
            let _ = reader.close().await;
            return Err(ProtocolError::Unsupported(
                "path is not a regular file".into(),
            ));
        }
        if info.size != self.size || info.modified != self.modified {
            let _ = reader.close().await;
            let mut state = self.state.lock().await;
            state.reader = None;
            state.changed = true;
            state.needs_reopen = false;
            return Err(ProtocolError::SourceChanged);
        }

        let reader = Arc::new(reader);
        {
            let mut state = self.state.lock().await;
            state.reader = Some(Arc::clone(&reader));
            state.generation = live.generation;
            state.max_read = live.max_read;
            state.needs_reopen = false;
        }
        Ok((reader, live.generation, live.max_read))
    }
}

fn is_connection_error(err: &ProtocolError) -> bool {
    matches!(
        err,
        ProtocolError::Interrupted(_) | ProtocolError::Unreachable(_) | ProtocolError::Timeout(_)
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use velox_protocol::ErrorCategory;

    #[test]
    fn splits_large_reads_at_server_limit() {
        assert_eq!(split_read(0, 0, 1024), Vec::new());
        assert_eq!(split_read(100, 1024, 1024), vec![(100, 1024)]);
        assert_eq!(
            split_read(100, 2500, 1024),
            vec![(100, 1024), (1124, 1024), (2148, 452)]
        );
        assert_eq!(
            split_read(4 * 1024 * 1024 * 1024 + 7, 10, 4),
            vec![
                (4 * 1024 * 1024 * 1024 + 7, 4),
                (4 * 1024 * 1024 * 1024 + 11, 4),
                (4 * 1024 * 1024 * 1024 + 15, 2),
            ]
        );
        assert_eq!(split_read(5, 10, 0).len(), 10);
    }

    #[test]
    fn connection_error_marks_reopen() {
        assert!(is_connection_error(&ProtocolError::Interrupted(
            "lost".into()
        )));
        assert!(is_connection_error(&ProtocolError::Unreachable(
            "down".into()
        )));
        assert!(!is_connection_error(&ProtocolError::NotFound(
            "gone".into()
        )));
        assert_eq!(
            ProtocolError::SourceChanged.category(),
            ErrorCategory::SourceChanged
        );
    }
    #[tokio::test]
    async fn later_group_failure_returns_contiguous_prefix() {
        let chunks = split_read(0, 6 * 1024, 1024);
        let result = fetch_chunks_with(chunks, |off, take| async move {
            if off >= 5 * 1024 {
                Err(smb2::Error::Disconnected)
            } else {
                Ok(vec![0x5a; take])
            }
        })
        .await;
        let (data, failure) = result.expect_err("second group must fail");
        assert_eq!(data.len(), 4 * 1024);
        assert!(matches!(failure, ReadFailure::Smb(_)));
    }

    #[tokio::test]
    async fn first_group_failure_returns_no_data() {
        let chunks = split_read(0, 2 * 1024, 1024);
        let result = fetch_chunks_with(chunks, |_off, _take| async move {
            Err::<Vec<u8>, smb2::Error>(smb2::Error::Disconnected)
        })
        .await;
        let (data, _failure) = result.expect_err("first group must fail");
        assert!(data.is_empty());
    }
}
