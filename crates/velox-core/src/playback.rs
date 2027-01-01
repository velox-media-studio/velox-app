//! Connecting to a file of a source and finding where its progress goes, and
//! playing that one file without a list.

use std::io::ErrorKind;
use std::path::Path;
use std::sync::{Arc, Mutex, Weak};
use std::time::{SystemTime, UNIX_EPOCH};

use tokio_util::sync::CancellationToken;
use velox_library::{PlaybackReporter, PlayingSource};
use velox_protocol::{path_segments, MediaSource, ProtocolError};
use velox_session::{
    BoxFuture, MediaHold, MediaLocation, MediaResolver, OpenRequest, PlaybackWatch, PlayerSession,
    PlayingMark, PreviewIdentity, ResolvedMedia, SessionError, StartAt,
};
use velox_sources::{AddressErrorCode, LocalFile};
use velox_storage::VeloxDatabase;

use crate::companions::SourceCompanions;
use crate::error::CoreSourceError;
use crate::track_memory::remembering;
use crate::VeloxCore;

/// Opens a single file of a source on `session` and returns its `open_id`.
#[allow(clippy::too_many_arguments)]
pub async fn open_source_file(
    core: &Arc<VeloxCore>,
    session: &Arc<PlayerSession>,
    source_id: u64,
    path: String,
    file_id: Option<u64>,
    title: Option<String>,
    start_at: StartAt,
    paused: bool,
) -> Result<u64, CoreSourceError> {
    if core.is_closed() {
        return Err(CoreSourceError::Closed);
    }
    // Claimed before the first wait, so calls count in the order they start.
    let pending = session.begin_open().map_err(open_error)?;
    let cancel = pending.cancellation();
    let _abandoned = cancel.clone().drop_guard();
    // Weak, so that the core's threads never release the session.
    let session = Arc::downgrade(session);
    let worker = Arc::clone(core);
    core.run(async move {
        let prepared = tokio::select! {
            biased;
            _ = cancel.cancelled() => return Err(CoreSourceError::Cancelled),
            prepared = prepare(&worker, source_id, &path, file_id) => prepared,
        };
        // A failure that arrives after a later operation is moot.
        if cancel.is_cancelled() {
            return Err(CoreSourceError::Cancelled);
        }
        let (media, file_id) = prepared?;
        let request = OpenRequest {
            file_id,
            title,
            start_at,
            paused,
        };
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
            let session = session.upgrade().ok_or(CoreSourceError::Closed)?;
            session
                .open_pending(pending, resolver, request)
                .map_err(open_error)
        })
        .await
        .map_err(|_| CoreSourceError::Other)?
    })
    .await
}

pub(crate) fn open_error(error: SessionError) -> CoreSourceError {
    match error {
        SessionError::Cancelled => CoreSourceError::Cancelled,
        SessionError::Closed => CoreSourceError::Closed,
        _ => CoreSourceError::Other,
    }
}

/// Hands the session the file that is ready, and finds it again for a retry.
struct SourceFile {
    ready: Mutex<Option<ResolvedMedia>>,
    core: Weak<VeloxCore>,
    source_id: u64,
    path: String,
    file_id: Option<u64>,
}

/// The same file once more, for the seek bar pictures: nothing is recorded and
/// no connection is made afresh.
pub(crate) async fn resolve_beside(
    core: Arc<VeloxCore>,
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
pub(crate) async fn reconnect(core: &VeloxCore, source_id: u64) -> Result<(), CoreSourceError> {
    core.manager.reconnect(source_id).await?;
    Ok(())
}

/// Keeps the reason, so the state a failed retry shows says what went wrong.
pub(crate) fn resolve_error(error: CoreSourceError) -> SessionError {
    let text = error.to_string();
    let protocol = match error {
        CoreSourceError::Closed => return SessionError::Closed,
        CoreSourceError::Cancelled => return SessionError::Cancelled,
        CoreSourceError::Offline => ProtocolError::Unreachable(text),
        CoreSourceError::TemporarilyUnavailable => ProtocolError::Transient(text),
        CoreSourceError::WrongPassword => ProtocolError::Unauthorized,
        CoreSourceError::PermissionDenied { .. } => ProtocolError::PermissionDenied(text),
        CoreSourceError::NotFound => ProtocolError::NotFound(text),
        _ => return SessionError::Io(text),
    };
    SessionError::Protocol(protocol)
}

/// A file that is ready to be loaded.
pub(crate) enum Media {
    Local(LocalFile),
    Stream {
        source: Arc<dyn MediaSource>,
        /// From the source root; empty at the root.
        folder: String,
        filename: String,
        /// The last segment of the path.
        segment: String,
        /// The record, once prepared.
        file_id: Option<u64>,
    },
}

impl Media {
    pub(crate) fn resolved(self, core: &Arc<VeloxCore>, source_id: u64) -> ResolvedMedia {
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
                segment,
                file_id,
            } => {
                let companions =
                    SourceCompanions::new(core, source_id, folder, filename.clone(), segment);
                let images = core.images.clone();
                let core = Arc::downgrade(core);
                let reporting = core.clone();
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
                let media = match file_id {
                    Some(file_id) => {
                        let core = reporting.clone();
                        ResolvedMedia::new(location, filename.clone()).with_watch(Box::new(
                            move || -> Box<dyn PlaybackWatch> {
                                match core.upgrade() {
                                    Some(core) => Box::new(Reported(core.server_progress.report(
                                        &core.handle,
                                        Arc::clone(&core.manager),
                                        source_id,
                                        file_id,
                                    ))),
                                    None => Box::new(Unreported),
                                }
                            },
                        ))
                    }
                    None => ResolvedMedia::new(location, filename),
                };
                media
                    .with_playing_mark(mark)
                    .with_subtitle_provider(Arc::new(companions))
            }
        }
    }
}

/// A playback told to its media server, if the source is one.
struct Reported(PlaybackReporter);

impl PlaybackWatch for Reported {
    fn at(&mut self, position_ms: u64, paused: bool) {
        self.0.at(position_ms, paused);
    }
}

struct Unreported;

impl PlaybackWatch for Unreported {
    fn at(&mut self, _: u64, _: bool) {}
}

/// Held while a server's file is playing; asks for its header when let go.
struct ReadAfterPlaying {
    core: Weak<VeloxCore>,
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
pub(crate) async fn prepare(
    core: &VeloxCore,
    source_id: u64,
    path: &str,
    file_id: Option<u64>,
) -> Result<(Media, Option<u64>), CoreSourceError> {
    let invalid = || CoreSourceError::InvalidAddress {
        problem: AddressErrorCode::InvalidPath,
    };
    let segments = path_segments(path).map_err(|_| invalid())?;
    let segment = segments.last().ok_or_else(invalid)?.to_string();
    let locator = segments.join("/");

    let (media, facts) = match core.manager.local_file(source_id, &locator).await? {
        Some(file) => {
            // The grant travels with the check, and is returned if it fails.
            let (file, facts) = tokio::task::spawn_blocking(move || {
                let facts = readable_file(&file.root, &file.path)?;
                Ok::<_, CoreSourceError>((file, facts))
            })
            .await
            .map_err(|_| CoreSourceError::Other)??;
            (Media::Local(file), Some(facts))
        }
        None => {
            let source = core.manager.open_media(source_id, &locator).await?;
            let folder = segments[..segments.len() - 1].join("/");
            core.manager.load_name(source_id, &locator).await;
            let stream = Media::Stream {
                source,
                folder,
                filename: crate::names::file_name(core, source_id, &locator),
                segment,
                file_id: None,
            };
            (stream, None)
        }
    };
    let file_id = match file_id {
        Some(file_id) => Some(file_id),
        None => file_record(core, source_id, &locator, &media, facts).await,
    };
    // Only a media server knows a name other than the path.
    if let Some(name) = core.manager.known_name(source_id, &locator) {
        let (db, path) = (Arc::clone(&core.db), locator.clone());
        let _ = tokio::task::spawn_blocking(move || {
            db.set_display_name_if_empty(source_id, &path, &name)
        })
        .await;
    }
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
fn readable_file(root: &Path, path: &Path) -> Result<Facts, CoreSourceError> {
    let explain = |error: std::io::Error| match error.kind() {
        ErrorKind::NotFound if !root.is_dir() => CoreSourceError::Offline,
        ErrorKind::NotFound => CoreSourceError::NotFound,
        ErrorKind::PermissionDenied => CoreSourceError::PermissionDenied { account: None },
        _ => CoreSourceError::Other,
    };
    let metadata = std::fs::metadata(path).map_err(explain)?;
    if !metadata.is_file() {
        return Err(CoreSourceError::NotFound);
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
    core: &VeloxCore,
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
    core: &VeloxCore,
    query: impl FnOnce(&VeloxDatabase) -> Result<T, velox_storage::StorageError> + Send + 'static,
) -> Option<T> {
    let db = Arc::clone(&core.db);
    tokio::task::spawn_blocking(move || query(&db))
        .await
        .ok()?
        .ok()
}
