//! Connecting to a file of a source and finding where its progress goes, and
//! playing that one file without a list.

use std::io::ErrorKind;
use std::path::Path;
use std::sync::{Arc, Mutex, Weak};
use std::time::{SystemTime, UNIX_EPOCH};

use tokio_util::sync::CancellationToken;
use velox_library::PlayingSource;
use velox_protocol::{path_segments, MediaSource, ProtocolError};
use velox_session::{
    BoxFuture, MediaHold, MediaLocation, MediaResolver, PlayingMark, PreviewIdentity,
    ResolvedMedia, SessionError,
};
use velox_sources::LocalFile;
use velox_storage::VeloxDatabase;

use super::companions::SourceCompanions;
use super::track_memory::remembering;
use super::{CoreShared, FfiAddressProblem, FfiCore, FfiSourceError};
use crate::{open_request, FfiPlayerSession, FfiStartAt};

#[uniffi::export]
impl FfiPlayerSession {
    /// Plays a file of a source and returns its `open_id`, the same one the
    /// other `open_*` methods return and states and positions carry.
    ///
    /// A file of a local folder is read directly,
    /// with its companion subtitles; anything else streams through the local
    /// proxy. Without `file_id` the file is looked up, and recorded outside
    /// the library if it is new, so that progress is kept.
    ///
    /// While a file that streams is loaded, pictures are read from its source
    /// one at a time, so that they do not compete with it. That ends on its
    /// own when playback stops, fails or ends, or other media takes over.
    ///
    /// Connecting happens on the core's threads. Any later open, `stop` or
    /// `shutdown` on the session makes this fail with `Cancelled` or `Closed`
    /// and load nothing. What happens after loading arrives on the listener.
    #[allow(clippy::too_many_arguments)]
    pub async fn open_source_file(
        &self,
        core: Arc<FfiCore>,
        source_id: u64,
        path: String,
        file_id: Option<u64>,
        title: Option<String>,
        start_at: FfiStartAt,
        paused: bool,
    ) -> Result<u64, FfiSourceError> {
        let shared = Arc::clone(&core.shared);
        if shared.is_closed() {
            return Err(FfiSourceError::Closed);
        }
        // Claimed before the first wait, so calls count in the order they start.
        let pending = self.inner.begin_open().map_err(open_error)?;
        let cancel = pending.cancellation();
        let _abandoned = cancel.clone().drop_guard();
        // Weak, so that the core's threads never release the session.
        let session = Arc::downgrade(&self.inner);
        let worker = Arc::clone(&shared);
        shared
            .run(async move {
                let prepared = tokio::select! {
                    biased;
                    _ = cancel.cancelled() => return Err(FfiSourceError::Cancelled),
                    prepared = prepare(&worker, source_id, &path, file_id) => prepared,
                };
                // A failure that arrives after a later operation is moot.
                if cancel.is_cancelled() {
                    return Err(FfiSourceError::Cancelled);
                }
                let (media, file_id) = prepared?;
                let request = open_request(file_id, title, start_at, paused);
                let resolver = Arc::new(SourceFile {
                    ready: Mutex::new(Some(remembering(
                        media.resolved(&worker, source_id),
                        &worker.db,
                        source_id,
                        &path,
                        file_id,
                    ))),
                    core: Arc::downgrade(&worker),
                    source_id,
                    path,
                    file_id,
                });
                tokio::task::spawn_blocking(move || {
                    let session = session.upgrade().ok_or(FfiSourceError::Closed)?;
                    session
                        .open_pending(pending, resolver, request)
                        .map_err(open_error)
                })
                .await
                .map_err(|_| FfiSourceError::Other)?
            })
            .await
    }
}

pub(super) fn open_error(error: SessionError) -> FfiSourceError {
    match error {
        SessionError::Cancelled => FfiSourceError::Cancelled,
        SessionError::Closed => FfiSourceError::Closed,
        _ => FfiSourceError::Other,
    }
}

/// Hands the session the file that is ready, and finds it again for a retry.
struct SourceFile {
    ready: Mutex<Option<ResolvedMedia>>,
    core: Weak<CoreShared>,
    source_id: u64,
    path: String,
    file_id: Option<u64>,
}

/// The same file once more, for the seek bar pictures: nothing is recorded and
/// no connection is made afresh.
pub(super) async fn resolve_beside(
    core: Arc<CoreShared>,
    source_id: u64,
    path: String,
    cancel: CancellationToken,
) -> Result<ResolvedMedia, SessionError> {
    let worker = Arc::clone(&core);
    let loading = core.run(async move {
        // A number that is given keeps `prepare` from looking the file up.
        let (media, _) = prepare(&worker, source_id, &path, Some(0)).await?;
        let streams = matches!(media, Media::Stream { .. });
        let media = media.resolved(&worker, source_id);
        if !streams {
            return Ok(media);
        }
        let stat = worker.manager.stat(source_id, &path).await.ok();
        let modified = stat
            .and_then(|entry| entry.modified)
            .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
            .and_then(|since| i64::try_from(since.as_secs()).ok());
        Ok(media.with_preview_identity(PreviewIdentity {
            source: format!("s{source_id}"),
            path,
            // The session puts the size of the opened source here.
            size: 0,
            modified,
        }))
    });
    tokio::select! {
        biased;
        _ = cancel.cancelled() => Err(SessionError::Cancelled),
        media = loading => media.map_err(resolve_error),
    }
}

impl MediaResolver for SourceFile {
    fn resolve_beside<'a>(
        &'a self,
        cancel: CancellationToken,
    ) -> BoxFuture<'a, Result<ResolvedMedia, SessionError>> {
        Box::pin(async move {
            let core = self.core.upgrade().ok_or(SessionError::Closed)?;
            resolve_beside(core, self.source_id, self.path.clone(), cancel).await
        })
    }

    fn resolve<'a>(
        &'a self,
        cancel: CancellationToken,
    ) -> BoxFuture<'a, Result<ResolvedMedia, SessionError>> {
        let ready = self.take_ready();
        self.load(ready, false, cancel)
    }

    fn resolve_again<'a>(
        &'a self,
        cancel: CancellationToken,
    ) -> BoxFuture<'a, Result<ResolvedMedia, SessionError>> {
        // What was connected for the first load is not a new connection.
        self.take_ready();
        self.load(None, true, cancel)
    }
}

impl SourceFile {
    fn take_ready(&self) -> Option<ResolvedMedia> {
        self.ready
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take()
    }

    fn load(
        &self,
        ready: Option<ResolvedMedia>,
        again: bool,
        cancel: CancellationToken,
    ) -> BoxFuture<'_, Result<ResolvedMedia, SessionError>> {
        Box::pin(async move {
            if let Some(ready) = ready {
                return Ok(ready);
            }
            let core = self.core.upgrade().ok_or(SessionError::Closed)?;
            let worker = Arc::clone(&core);
            let (source_id, file_id) = (self.source_id, self.file_id);
            let path = self.path.clone();
            let loading = core.run(async move {
                if again {
                    reconnect(&worker, source_id).await?;
                }
                let (media, file_id) = prepare(&worker, source_id, &path, file_id).await?;
                let media = media.resolved(&worker, source_id);
                Ok(remembering(media, &worker.db, source_id, &path, file_id))
            });
            tokio::select! {
                biased;
                _ = cancel.cancelled() => Err(SessionError::Cancelled),
                media = loading => media.map_err(resolve_error),
            }
        })
    }
}

/// Connects to the source afresh with what is saved now, as a retry asks. One
/// attempt: when it fails, so does the retry, with its reason.
pub(super) async fn reconnect(core: &CoreShared, source_id: u64) -> Result<(), FfiSourceError> {
    core.manager.reconnect(source_id).await?;
    Ok(())
}

/// Keeps the reason, so the state a failed retry shows says what went wrong.
pub(super) fn resolve_error(error: FfiSourceError) -> SessionError {
    let text = error.to_string();
    let protocol = match error {
        FfiSourceError::Closed => return SessionError::Closed,
        FfiSourceError::Cancelled => return SessionError::Cancelled,
        FfiSourceError::Offline => ProtocolError::Unreachable(text),
        FfiSourceError::TemporarilyUnavailable => ProtocolError::Transient(text),
        FfiSourceError::WrongPassword => ProtocolError::Unauthorized,
        FfiSourceError::PermissionDenied { .. } => ProtocolError::PermissionDenied(text),
        FfiSourceError::NotFound => ProtocolError::NotFound(text),
        _ => return SessionError::Io(text),
    };
    SessionError::Protocol(protocol)
}

/// A file that is ready to be loaded.
pub(super) enum Media {
    Local(LocalFile),
    Stream {
        source: Arc<dyn MediaSource>,
        /// From the source root; empty at the root.
        folder: String,
        filename: String,
        /// The record, once prepared.
        file_id: Option<u64>,
    },
}

impl Media {
    pub(super) fn resolved(self, core: &Arc<CoreShared>, source_id: u64) -> ResolvedMedia {
        match self {
            Media::Local(file) => {
                let name = file.path.file_name().unwrap_or_default();
                let name = name.to_string_lossy().into_owned();
                let media = ResolvedMedia::new(MediaLocation::LocalPath(file.path), name);
                match file.guard {
                    Some(guard) => media.with_hold(Box::new(guard)),
                    None => media,
                }
            }
            Media::Stream {
                source,
                folder,
                filename,
                file_id,
            } => {
                let companions = SourceCompanions::new(core, source_id, folder, filename.clone());
                let images = core.images.clone();
                let core = Arc::downgrade(core);
                let mark: PlayingMark = Box::new(move || {
                    Box::new(ReadAfterPlaying {
                        core: core.clone(),
                        file_id,
                        _playing: images.playing_source(source_id),
                    }) as MediaHold
                });
                let location = MediaLocation::Source {
                    source,
                    filename: filename.clone(),
                };
                ResolvedMedia::new(location, filename)
                    .with_playing_mark(mark)
                    .with_subtitle_provider(Arc::new(companions))
            }
        }
    }
}

/// Held while a server's file is playing; asks for its header when let go.
struct ReadAfterPlaying {
    core: Weak<CoreShared>,
    file_id: Option<u64>,
    _playing: PlayingSource,
}

impl Drop for ReadAfterPlaying {
    fn drop(&mut self) {
        if let (Some(core), Some(file_id)) = (self.core.upgrade(), self.file_id) {
            core.media_info.request_played(file_id);
        }
    }
}

/// Size and modification time.
type Facts = (u64, Option<i64>);

/// Connects, and finds the record progress is saved under.
pub(super) async fn prepare(
    core: &CoreShared,
    source_id: u64,
    path: &str,
    file_id: Option<u64>,
) -> Result<(Media, Option<u64>), FfiSourceError> {
    let invalid = || FfiSourceError::InvalidAddress {
        problem: FfiAddressProblem::InvalidPath,
    };
    let segments = path_segments(path).map_err(|_| invalid())?;
    let filename = segments.last().ok_or_else(invalid)?.to_string();
    let locator = segments.join("/");

    let (media, facts) = match core.manager.local_file(source_id, &locator).await? {
        Some(file) => {
            // The grant travels with the check, and is returned if it fails.
            let (file, facts) = tokio::task::spawn_blocking(move || {
                let facts = readable_file(&file.root, &file.path)?;
                Ok::<_, FfiSourceError>((file, facts))
            })
            .await
            .map_err(|_| FfiSourceError::Other)??;
            (Media::Local(file), Some(facts))
        }
        None => {
            let source = core.manager.open_media(source_id, &locator).await?;
            let folder = segments[..segments.len() - 1].join("/");
            let stream = Media::Stream {
                source,
                folder,
                filename,
                file_id: None,
            };
            (stream, None)
        }
    };
    let file_id = match file_id {
        Some(file_id) => Some(file_id),
        None => file_record(core, source_id, &locator, &media, facts).await,
    };
    // Badges of a file that has been played go by its header, not its name.
    let mut media = media;
    match &mut media {
        // Read from a server: asked for once playback lets go of it.
        Media::Stream { file_id: kept, .. } => *kept = file_id,
        Media::Local(_) => {
            if let Some(file_id) = file_id {
                core.media_info.request_played(file_id);
            }
        }
    }
    Ok((media, file_id))
}

/// Fails for what the player could only report as a playback error.
fn readable_file(root: &Path, path: &Path) -> Result<Facts, FfiSourceError> {
    let explain = |error: std::io::Error| match error.kind() {
        ErrorKind::NotFound if !root.is_dir() => FfiSourceError::Offline,
        ErrorKind::NotFound => FfiSourceError::NotFound,
        ErrorKind::PermissionDenied => FfiSourceError::PermissionDenied { account: None },
        _ => FfiSourceError::Other,
    };
    let metadata = std::fs::metadata(path).map_err(explain)?;
    if !metadata.is_file() {
        return Err(FfiSourceError::NotFound);
    }
    std::fs::File::open(path).map_err(explain)?;
    Ok((metadata.len(), epoch_seconds(metadata.modified().ok())))
}

fn epoch_seconds(time: Option<SystemTime>) -> Option<i64> {
    let since = time?.duration_since(UNIX_EPOCH).ok()?;
    i64::try_from(since.as_secs()).ok()
}

/// Looks the file up, registering it outside the library if it is new. A
/// failure only costs the progress, never the playback.
async fn file_record(
    core: &CoreShared,
    source_id: u64,
    locator: &str,
    media: &Media,
    facts: Option<Facts>,
) -> Option<u64> {
    let name = locator.to_string();
    let known = on_database(core, move |db| db.find_file(source_id, &name)).await;
    let record = match known {
        Some(Some(file_id)) => return Some(file_id),
        Some(None) => {
            let facts = match (facts, media) {
                (Some(facts), _) => facts,
                (None, Media::Stream { source, .. }) => {
                    match core.manager.stat(source_id, locator).await {
                        Ok(entry) => (
                            entry.size.unwrap_or_else(|| source.content_length()),
                            epoch_seconds(entry.modified),
                        ),
                        Err(_) => (source.content_length(), None),
                    }
                }
                (None, Media::Local(_)) => (0, None),
            };
            let name = locator.to_string();
            on_database(core, move |db| {
                db.register_file_with_facts(source_id, &name, facts.0, facts.1)
            })
            .await
        }
        None => None,
    };
    if record.is_none() {
        // No path or error text: either could name the user's files.
        tracing::warn!(source_id, "file not recorded; progress will not be saved");
    }
    record
}

/// Runs a query on a blocking thread; `None` when it fails.
async fn on_database<T: Send + 'static>(
    core: &CoreShared,
    query: impl FnOnce(&VeloxDatabase) -> Result<T, velox_storage::StorageError> + Send + 'static,
) -> Option<T> {
    let db = Arc::clone(&core.db);
    tokio::task::spawn_blocking(move || query(&db))
        .await
        .ok()?
        .ok()
}
