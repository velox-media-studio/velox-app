//! Subtitle files beside a video on a network source. Which of them are taken
//! is the session's choice; this only lists and reads.

use std::future::Future;
use std::sync::{Arc, Weak};

use velox_protocol::EntryKind;
use velox_session::{BoxFuture, CompanionEntry, CompanionProvider, ReadPace, SessionError};

use crate::error::CoreSourceError;
use crate::playback::resolve_error;
use crate::VeloxCore;

/// Read at a time, so that a read can stand aside between two pieces.
const PIECE_BYTES: u64 = 256 * 1024;

pub(crate) struct SourceCompanions {
    /// Weak: the session keeps this, and must not keep the core open.
    core: Weak<VeloxCore>,
    source_id: u64,
    /// The video's folder, from the source root; empty at the root.
    folder: String,
    filename: String,
}

impl SourceCompanions {
    pub(crate) fn new(
        core: &Arc<VeloxCore>,
        source_id: u64,
        folder: String,
        filename: String,
    ) -> Self {
        Self {
            core: Arc::downgrade(core),
            source_id,
            folder,
            filename,
        }
    }

    /// `relative` to the video's folder, as a path from the source root.
    fn full_path(&self, relative: &str) -> String {
        join(&self.folder, relative)
    }

    /// Runs on the core's threads, and stops when the caller gives up.
    async fn on_core<T: Send + 'static, F>(
        &self,
        work: impl FnOnce(Arc<VeloxCore>) -> F,
    ) -> Result<T, SessionError>
    where
        F: Future<Output = Result<T, SessionError>> + Send + 'static,
    {
        struct Abort(tokio::task::AbortHandle);
        impl Drop for Abort {
            fn drop(&mut self) {
                self.0.abort();
            }
        }
        let core = self.core.upgrade().ok_or(SessionError::Closed)?;
        let shutdown = core.shutdown.clone();
        let task = core.handle.spawn(work(Arc::clone(&core)));
        let _abort = Abort(task.abort_handle());
        tokio::select! {
            biased;
            _ = shutdown.cancelled() => Err(SessionError::Closed),
            done = task => done.map_err(|_| SessionError::Cancelled)?,
        }
    }

    async fn read(
        &self,
        path: &str,
        max_bytes: u64,
        progress: Arc<dyn Fn(u64) + Send + Sync>,
        pace: Option<ReadPace>,
    ) -> Result<Vec<u8>, SessionError> {
        let source_id = self.source_id;
        let path = self.full_path(path);
        self.on_core(move |core| async move {
            wait(&pace).await;
            let file = core.manager.open_media(source_id, &path).await;
            let file = file.map_err(source_error)?;
            let length = file.content_length();
            if length > max_bytes {
                return Err(SessionError::SubtitleTooLarge { limit: max_bytes });
            }
            let mut bytes = Vec::new();
            while (bytes.len() as u64) < length {
                wait(&pace).await;
                let start = bytes.len() as u64;
                let wanted = PIECE_BYTES.min(length - start) as usize;
                let piece = file.read_at(start, wanted).await?;
                if piece.is_empty() {
                    return Err(SessionError::Io("the file ended early".into()));
                }
                bytes.extend_from_slice(&piece);
                progress(bytes.len() as u64);
            }
            // Nothing is taken from a source removed while it was read.
            let kept = core.manager.source_status(source_id).await;
            if kept.map_err(source_error)?.is_none() {
                return Err(source_error(velox_sources::SourceError::SourceRemoved));
            }
            Ok(bytes)
        })
        .await
    }
}

async fn wait(pace: &Option<ReadPace>) {
    if let Some(pace) = pace {
        pace.wait().await;
    }
}

fn source_error(error: velox_sources::SourceError) -> SessionError {
    resolve_error(CoreSourceError::from(error))
}

fn join(folder: &str, name: &str) -> String {
    match (folder.is_empty(), name.is_empty()) {
        (true, _) => name.to_string(),
        (_, true) => folder.to_string(),
        _ => format!("{folder}/{name}"),
    }
}

impl CompanionProvider for SourceCompanions {
    fn list_names<'a>(
        &'a self,
        dir: &'a str,
    ) -> BoxFuture<'a, Result<Vec<CompanionEntry>, SessionError>> {
        Box::pin(async move {
            let source_id = self.source_id;
            let path = self.full_path(dir);
            // A listing kept from before the video was there is out of date.
            let holding = dir.is_empty().then(|| self.filename.clone());
            let entries = self
                .on_core(move |core| async move {
                    let listed = core
                        .manager
                        .folder_entries(source_id, &path, holding.as_deref())
                        .await;
                    listed.map_err(source_error)
                })
                .await?;
            Ok(entries
                .into_iter()
                .filter(|entry| !entry.hidden.unwrap_or(false) && !entry.name.starts_with('.'))
                .map(|entry| CompanionEntry {
                    path: join(dir, &entry.name),
                    is_dir: entry.kind == EntryKind::Directory,
                    size: entry.size,
                })
                .collect())
        })
    }

    fn read_file<'a>(
        &'a self,
        path: &'a str,
        max_bytes: u64,
    ) -> BoxFuture<'a, Result<Vec<u8>, SessionError>> {
        Box::pin(self.read(path, max_bytes, Arc::new(|_| {}), None))
    }

    fn read_file_with_progress<'a>(
        &'a self,
        path: &'a str,
        max_bytes: u64,
        progress: Arc<dyn Fn(u64) + Send + Sync>,
    ) -> BoxFuture<'a, Result<Vec<u8>, SessionError>> {
        Box::pin(self.read(path, max_bytes, progress, None))
    }

    fn read_file_paced<'a>(
        &'a self,
        path: &'a str,
        max_bytes: u64,
        progress: Arc<dyn Fn(u64) + Send + Sync>,
        pace: ReadPace,
    ) -> BoxFuture<'a, Result<Vec<u8>, SessionError>> {
        Box::pin(self.read(path, max_bytes, progress, Some(pace)))
    }
}
