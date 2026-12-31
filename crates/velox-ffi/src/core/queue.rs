//! Playing a movie, an episode or a file of a source with the list around it,
//! and what the UI reads and changes about that list.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, Weak};

use tokio_util::sync::CancellationToken;
use velox_metadata::naming::{parse_folder, ParsedKind};
use velox_model::library::{FolderKind, MediaRef};
use velox_player::{
    AfterPlayback, OpenErrorCategory, OpenErrorInfo, QueueMode, QueueState, SleepTimer,
};
use velox_protocol::path_segments;
use velox_session::{
    BoxFuture, MediaResolver, PlayerSession, PlaysOnItsOwn, QueueContents, QueueItem,
    ResolvedMedia, SessionError,
};
use velox_sources::{FileCategory, FolderCursor, FolderQuery, FolderSnapshot, SourceError};
use velox_storage::{
    choose_playlist_file, natural_sort_key, FileProfile, PlaylistFile, PlaylistMovie, PlaylistShow,
    StorageError, VeloxDatabase,
};

use super::playback::{open_error, prepare, reconnect, resolve_error};
use super::track_memory::remembering;
use super::{CoreShared, FfiCore, FfiSourceError};
use crate::library::FfiArtRef;
use crate::{session_error, FfiPlayerSession, FfiStartAt, VeloxFfiError};

/// What to play. `file_id` is the version the user picked.
#[derive(Debug, Clone, uniffi::Enum)]
pub enum FfiPlayTarget {
    /// A movie: its parts, then the other videos in its folder, the other
    /// movies there among them.
    Movie { movie_id: u64, file_id: Option<u64> },
    /// An episode: every episode of the show that has a file, or every
    /// special when the episode is one.
    Episode {
        episode_id: u64,
        file_id: Option<u64>,
    },
    /// A file of a source: the videos of its folder.
    File {
        source_id: u64,
        path: String,
        file_id: Option<u64>,
    },
}

/// How the list moves on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiQueueMode {
    Sequential,
    RepeatOne,
    RepeatAll,
    Shuffle,
}

impl From<QueueMode> for FfiQueueMode {
    fn from(value: QueueMode) -> Self {
        match value {
            QueueMode::Sequential => Self::Sequential,
            QueueMode::RepeatOne => Self::RepeatOne,
            QueueMode::RepeatAll => Self::RepeatAll,
            QueueMode::Shuffle => Self::Shuffle,
        }
    }
}

impl From<FfiQueueMode> for QueueMode {
    fn from(value: FfiQueueMode) -> Self {
        match value {
            FfiQueueMode::Sequential => Self::Sequential,
            FfiQueueMode::RepeatOne => Self::RepeatOne,
            FfiQueueMode::RepeatAll => Self::RepeatAll,
            FfiQueueMode::Shuffle => Self::Shuffle,
        }
    }
}

/// What happens when an item finishes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiAfterPlayback {
    Next,
    Pause,
    Close,
}

impl From<AfterPlayback> for FfiAfterPlayback {
    fn from(value: AfterPlayback) -> Self {
        match value {
            AfterPlayback::Next => Self::Next,
            AfterPlayback::Pause => Self::Pause,
            AfterPlayback::Close => Self::Close,
        }
    }
}

impl From<FfiAfterPlayback> for AfterPlayback {
    fn from(value: FfiAfterPlayback) -> Self {
        match value {
            FfiAfterPlayback::Next => Self::Next,
            FfiAfterPlayback::Pause => Self::Pause,
            FfiAfterPlayback::Close => Self::Close,
        }
    }
}

/// The sleep timer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiSleepTimer {
    Off,
    Minutes {
        minutes: u32,
    },
    /// Pause when the current item finishes.
    EndOfItem,
}

impl From<SleepTimer> for FfiSleepTimer {
    fn from(value: SleepTimer) -> Self {
        match value {
            SleepTimer::Off => Self::Off,
            SleepTimer::Minutes(minutes) => Self::Minutes { minutes },
            SleepTimer::EndOfItem => Self::EndOfItem,
        }
    }
}

impl From<FfiSleepTimer> for SleepTimer {
    fn from(value: FfiSleepTimer) -> Self {
        match value {
            FfiSleepTimer::Off => Self::Off,
            FfiSleepTimer::Minutes { minutes } => Self::Minutes(minutes),
            FfiSleepTimer::EndOfItem => Self::EndOfItem,
        }
    }
}

/// The list's place in the player state. The items themselves are read with
/// `queue_contents`.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiQueueState {
    pub current_key: Option<String>,
    /// Zero-based place of the current item.
    pub index: Option<u32>,
    pub total: u32,
    pub has_previous: bool,
    pub has_next: bool,
    pub next_key: Option<String>,
    /// Goes up whenever the items or their order change.
    pub revision: u64,
    pub mode: FfiQueueMode,
    pub after_playback: FfiAfterPlayback,
    pub sleep_timer: FfiSleepTimer,
    /// Time left when this state was made. A state is not sent only because
    /// time passed: ask `refresh_sleep_remaining`.
    pub sleep_remaining_ms: Option<u64>,
    /// Playback reached the end of the list.
    pub finished: bool,
    /// The list is set to close the player and the item finished.
    pub close_requested: bool,
}

impl From<QueueState> for FfiQueueState {
    fn from(value: QueueState) -> Self {
        let count = |number: usize| u32::try_from(number).unwrap_or(u32::MAX);
        Self {
            current_key: value.current_key,
            index: value.index.map(count),
            total: count(value.total),
            has_previous: value.has_previous,
            has_next: value.has_next,
            next_key: value.next_key,
            revision: value.revision,
            mode: value.mode.into(),
            after_playback: value.after_playback.into(),
            sleep_timer: value.sleep_timer.into(),
            sleep_remaining_ms: value.sleep_remaining_ms,
            finished: value.finished,
            close_requested: value.close_requested,
        }
    }
}

/// Why finding or connecting to an item failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiOpenErrorCategory {
    Io,
    Unauthorized,
    PermissionDenied,
    NotFound,
    Unreachable,
    Timeout,
    Interrupted,
    SourceChanged,
    Unsupported,
    InvalidResponse,
    InvalidRange,
    Transient,
    CertificateUntrusted,
    TooLarge,
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiOpenError {
    pub category: FfiOpenErrorCategory,
    pub message: String,
}

impl From<OpenErrorInfo> for FfiOpenError {
    fn from(value: OpenErrorInfo) -> Self {
        use FfiOpenErrorCategory as Out;
        use OpenErrorCategory as In;
        let category = match value.category {
            In::Io => Out::Io,
            In::Unauthorized => Out::Unauthorized,
            In::PermissionDenied => Out::PermissionDenied,
            In::NotFound => Out::NotFound,
            In::Unreachable => Out::Unreachable,
            In::Timeout => Out::Timeout,
            In::Interrupted => Out::Interrupted,
            In::SourceChanged => Out::SourceChanged,
            In::Unsupported => Out::Unsupported,
            In::InvalidResponse => Out::InvalidResponse,
            In::InvalidRange => Out::InvalidRange,
            In::Transient => Out::Transient,
            In::CertificateUntrusted => Out::CertificateUntrusted,
            In::TooLarge => Out::TooLarge,
            In::Other => Out::Other,
        };
        Self {
            category,
            message: value.message,
        }
    }
}

/// What an item is, for the UI to name it in its own words.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum FfiQueueItemKind {
    Movie {
        title: String,
        /// Set for a film split into parts.
        part: Option<u32>,
    },
    Episode {
        show_title: String,
        season_number: u32,
        episode_number: u32,
        /// Set when one file holds several episodes.
        end_episode_number: Option<u32>,
        title: String,
    },
    File {
        name: String,
    },
}

/// Whether the list moves on to an item without the user picking it. Picking,
/// `next` and `previous` reach every item, except that shuffle skips `Never`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiPlaysOnItsOwn {
    /// The list goes on to it in every mode, as to a movie's next part.
    Always,
    /// Playing in order stops before it; repeating the list and shuffle take
    /// it. Another movie that happens to share the folder.
    WhenRepeatingOrShuffling,
    /// Only when picked: a trailer, a featurette, a sample.
    Never,
}

impl From<PlaysOnItsOwn> for FfiPlaysOnItsOwn {
    fn from(value: PlaysOnItsOwn) -> Self {
        match value {
            PlaysOnItsOwn::Always => Self::Always,
            PlaysOnItsOwn::WhenRepeatingOrShuffling => Self::WhenRepeatingOrShuffling,
            PlaysOnItsOwn::Never => Self::Never,
        }
    }
}

/// One item of the list as it is now.
#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiQueueItem {
    pub key: String,
    /// The file that plays this item, or would if it were opened now.
    pub source_id: Option<u64>,
    pub path: Option<String>,
    pub file_id: Option<u64>,
    pub kind: FfiQueueItemKind,
    pub plays_on_its_own: FfiPlaysOnItsOwn,
    pub duration_ms: Option<u64>,
    pub watched: bool,
    /// Where it would resume.
    pub position_ms: Option<u64>,
    pub source_available: bool,
    /// An episode's still or a movie's backdrop.
    pub still: Option<FfiArtRef>,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiQueueContents {
    /// Matches `FfiQueueState.revision` while the list has not changed.
    pub revision: u64,
    /// The open the list belongs to.
    pub open_id: u64,
    pub items: Vec<FfiQueueItem>,
}

/// What an item of the list stands for.
#[derive(Debug, Clone)]
enum Subject {
    Movie { movie_id: u64, part: Option<u32> },
    Episodes { ids: Vec<u64> },
    File { source_id: u64, path: String },
}

impl Subject {
    fn key(&self) -> String {
        match self {
            Subject::Movie { movie_id, part } => {
                format!("movie:{movie_id}:{}", part.unwrap_or(0))
            }
            Subject::Episodes { ids } => {
                format!("episode:{}", ids.first().copied().unwrap_or(0))
            }
            Subject::File { source_id, path } => format!("file:{source_id}:{path}"),
        }
    }
}

/// One item of the list. Which file it plays is settled when it is loaded.
struct Entry {
    subject: Subject,
    /// The started file's source, folder and resolution.
    like: Option<FileProfile>,
    /// The file asked for, or the only one for `Subject::File`.
    asked: Option<u64>,
    plays: PlaysOnItsOwn,
    core: Weak<CoreShared>,
    /// What `play` already connected, handed to the first load.
    ready: Mutex<Option<ResolvedMedia>>,
    /// The file the last load used.
    used: Mutex<Option<u64>>,
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

impl Entry {
    fn new(core: &Arc<CoreShared>, subject: Subject) -> Self {
        Self {
            subject,
            like: None,
            asked: None,
            plays: PlaysOnItsOwn::Always,
            core: Arc::downgrade(core),
            ready: Mutex::new(None),
            used: Mutex::new(None),
        }
    }

    /// The asked file while its source is online, otherwise the one that
    /// matches the started file best.
    fn choose<'a>(&self, files: &[&'a PlaylistFile]) -> Option<&'a PlaylistFile> {
        files
            .iter()
            .copied()
            .find(|file| Some(file.file_id) == self.asked && file.source_available())
            .or_else(|| choose_playlist_file(files, self.like.as_ref()))
    }

    /// Source, path and record of the file to load now. With `again`, the file
    /// loaded last, even while its source is still marked unavailable.
    async fn locate(
        &self,
        core: &Arc<CoreShared>,
        again: bool,
    ) -> Result<(u64, String, Option<u64>), FfiSourceError> {
        let last = if again { *lock(&self.used) } else { None };
        let pick = |files: &[&PlaylistFile]| {
            files
                .iter()
                .copied()
                .find(|file| Some(file.file_id) == last)
                .or_else(|| self.choose(files))
                .map(|file| (file.source_id, file.path.clone(), Some(file.file_id)))
        };
        let found = match &self.subject {
            Subject::File { source_id, path } => {
                let known = self.asked.or(*lock(&self.used));
                return Ok((*source_id, path.clone(), known));
            }
            Subject::Movie { movie_id, part } => {
                let (movie_id, part) = (*movie_id, *part);
                let movie = query(core, move |db| db.playlist_movie(movie_id)).await?;
                movie.and_then(|movie| pick(&movie.part_files(part)))
            }
            Subject::Episodes { ids } => {
                let first = ids.first().copied().unwrap_or(0);
                let show = query(core, move |db| db.playlist_show(first)).await?;
                show.and_then(|show| pick(&show.entry_files(ids)))
            }
        };
        found.ok_or(FfiSourceError::NotFound)
    }
}

impl MediaResolver for Entry {
    fn resolve_beside<'a>(
        &'a self,
        cancel: CancellationToken,
    ) -> BoxFuture<'a, Result<ResolvedMedia, SessionError>> {
        Box::pin(async move {
            let core = self.core.upgrade().ok_or(SessionError::Closed)?;
            // The file loaded last, without noting anything about this load.
            let (source_id, path, _) = self.locate(&core, true).await.map_err(resolve_error)?;
            super::playback::resolve_beside(core, source_id, path, cancel).await
        })
    }

    fn resolve<'a>(
        &'a self,
        cancel: CancellationToken,
    ) -> BoxFuture<'a, Result<ResolvedMedia, SessionError>> {
        let ready = lock(&self.ready).take();
        self.load(ready, false, cancel)
    }

    fn resolve_again<'a>(
        &'a self,
        cancel: CancellationToken,
    ) -> BoxFuture<'a, Result<ResolvedMedia, SessionError>> {
        // What was connected for the first load is not a new connection.
        lock(&self.ready).take();
        self.load(None, true, cancel)
    }

    fn plays_on_its_own(&self) -> PlaysOnItsOwn {
        self.plays
    }

    fn as_any(&self) -> Option<&dyn std::any::Any> {
        Some(self)
    }
}

impl Entry {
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
            let loading = async {
                let (source_id, path, file_id) = self.locate(&core, again).await?;
                let worker = Arc::clone(&core);
                core.run(async move {
                    if again {
                        reconnect(&worker, source_id).await?;
                    }
                    let (media, file_id) = prepare(&worker, source_id, &path, file_id).await?;
                    let media = media.resolved(&worker, source_id);
                    let media = remembering(media, &worker.db, source_id, &path, file_id);
                    Ok((media, file_id))
                })
                .await
            };
            tokio::select! {
                biased;
                _ = cancel.cancelled() => Err(SessionError::Cancelled),
                loaded = loading => {
                    let (media, file_id) = loaded.map_err(resolve_error)?;
                    *lock(&self.used) = file_id;
                    Ok(media.with_file_id(file_id))
                }
            }
        })
    }
}

async fn query<T: Send + 'static>(
    core: &CoreShared,
    work: impl FnOnce(&VeloxDatabase) -> Result<T, StorageError> + Send + 'static,
) -> Result<T, FfiSourceError> {
    let db = Arc::clone(&core.db);
    tokio::task::spawn_blocking(move || work(&db))
        .await
        .map_err(|_| FfiSourceError::Other)?
        .map_err(|_| FfiSourceError::Storage)
}

/// A list about to be opened.
struct Plan {
    entries: Vec<Entry>,
    titles: Vec<String>,
    start: usize,
    /// The started item's file.
    source_id: u64,
    path: String,
    file_id: Option<u64>,
}

fn file_name(path: &str) -> String {
    path.rsplit('/').next().unwrap_or(path).to_string()
}

fn locator(path: &str) -> Result<String, FfiSourceError> {
    path_segments(path)
        .map(|segments| segments.join("/"))
        .map_err(|_| FfiSourceError::InvalidAddress {
            problem: super::FfiAddressProblem::InvalidPath,
        })
}

/// The file the start plays: the one asked for, which must still be one of
/// `files`, or else the usual choice.
fn starting_file<'a>(
    files: &[&'a PlaylistFile],
    asked: Option<u64>,
) -> Result<&'a PlaylistFile, FfiSourceError> {
    match asked {
        Some(id) => files.iter().copied().find(|file| file.file_id == id),
        None => choose_playlist_file(files, None),
    }
    .ok_or(FfiSourceError::NotFound)
}

/// How a video beside a movie is reached, when the library does not know it
/// as a movie: by its name, an extra is only ever picked, and anything else
/// may be another movie.
fn plays_beside(folder: &str, name: &str) -> PlaysOnItsOwn {
    let parsed = parse_folder(folder, &[name], FolderKind::Movie);
    let extra = matches!(
        parsed.first().map(|media| &media.kind),
        Some(ParsedKind::Extra(_))
    );
    if extra || is_extra_alone(name) {
        PlaysOnItsOwn::Never
    } else {
        PlaysOnItsOwn::WhenRepeatingOrShuffling
    }
}

/// Whether the whole name says what kind of extra the file is. The parser
/// looks for these after a title.
fn is_extra_alone(name: &str) -> bool {
    let stem = name.rsplit_once('.').map_or(name, |(stem, _)| stem);
    let words = stem.to_lowercase().replace(['.', '_', '-'], " ");
    let words = words.split_whitespace().collect::<Vec<_>>().join(" ");
    let words = words.trim_end_matches(|c: char| c.is_ascii_digit() || c == ' ');
    words.ends_with("making of")
        || matches!(
            words,
            "behind the scenes" | "deleted scenes" | "interview" | "interviews" | "bonus"
        )
}

fn plan_movie(
    core: &Arc<CoreShared>,
    movie_id: u64,
    asked: Option<u64>,
) -> Result<Plan, FfiSourceError> {
    let storage = |_| FfiSourceError::Storage;
    let movie = core
        .db
        .playlist_movie(movie_id)
        .map_err(storage)?
        .ok_or(FfiSourceError::NotFound)?;
    let all: Vec<&PlaylistFile> = movie.files.iter().map(|(_, file)| file).collect();
    let mut started = starting_file(&all, asked)?;
    // The usual choice can land on any part; a film not yet watched starts at
    // its first.
    if asked.is_none() && !all.iter().any(|file| file.watched || file.in_progress) {
        if let Some(&first) = movie.parts(started.file_id).first() {
            started = starting_file(&movie.part_files(first), None)?;
        }
    }
    let like = started.profile();
    let started_part = movie
        .files
        .iter()
        .find(|(_, file)| file.file_id == started.file_id)
        .and_then(|(part, _)| *part);

    let mut entries = Vec::new();
    let mut titles = Vec::new();
    let mut start = 0;
    let parts = movie.parts(started.file_id);
    for (index, part) in parts.iter().copied().enumerate() {
        let mut entry = Entry::new(core, Subject::Movie { movie_id, part });
        entry.like = Some(like.clone());
        if parts.len() == 1 || part == started_part {
            entry.asked = Some(started.file_id);
            start = index;
        }
        entries.push(entry);
        titles.push(movie.title.clone());
    }
    let beside = core
        .db
        .playlist_extras(movie_id, started.source_id, &started.folder)
        .map_err(storage)?;
    let mut listed = HashSet::new();
    for (file, other) in &beside {
        let Some(other) = *other else {
            let mut entry = Entry::new(
                core,
                Subject::File {
                    source_id: file.source_id,
                    path: file.path.clone(),
                },
            );
            let name = file_name(&file.path);
            entry.asked = Some(file.file_id);
            entry.plays = plays_beside(&started.folder, &name);
            entries.push(entry);
            titles.push(name);
            continue;
        };
        // Another movie is listed once, where its first file sorts.
        if !listed.insert(other) {
            continue;
        }
        let Some(found) = core.db.playlist_movie(other).map_err(storage)? else {
            continue;
        };
        // The copies in this folder say how that movie is split.
        let here: Vec<&PlaylistFile> = beside
            .iter()
            .filter(|(_, movie)| *movie == Some(other))
            .map(|(file, _)| file)
            .collect();
        let Some(copy) = choose_playlist_file(&here, Some(&like)) else {
            continue;
        };
        for (index, part) in found.parts(copy.file_id).into_iter().enumerate() {
            let subject = Subject::Movie {
                movie_id: other,
                part,
            };
            let mut entry = Entry::new(core, subject);
            entry.like = Some(like.clone());
            // Its later parts follow its first, however that one was reached.
            if index == 0 {
                entry.plays = PlaysOnItsOwn::WhenRepeatingOrShuffling;
            }
            entries.push(entry);
            titles.push(found.title.clone());
        }
    }
    Ok(Plan {
        entries,
        titles,
        start,
        source_id: started.source_id,
        path: started.path.clone(),
        file_id: Some(started.file_id),
    })
}

fn plan_episode(
    core: &Arc<CoreShared>,
    episode_id: u64,
    asked: Option<u64>,
) -> Result<Plan, FfiSourceError> {
    let show = core
        .db
        .playlist_show(episode_id)
        .map_err(|_| FfiSourceError::Storage)?
        .ok_or(FfiSourceError::NotFound)?;
    let wanted = show
        .episodes
        .iter()
        .find(|episode| episode.episode_id == episode_id)
        .ok_or(FfiSourceError::NotFound)?;
    let files: Vec<&PlaylistFile> = wanted.files.iter().collect();
    let started = starting_file(&files, asked)?;
    let like = started.profile();

    let mut entries = Vec::new();
    let mut titles = Vec::new();
    let mut start = 0;
    for group in show.entries(episode_id, Some(started.file_id)) {
        let ids: Vec<u64> = group
            .iter()
            .map(|&index| show.episodes[index].episode_id)
            .collect();
        let holds_start = ids.contains(&episode_id);
        let mut entry = Entry::new(core, Subject::Episodes { ids });
        entry.like = Some(like.clone());
        if holds_start {
            entry.asked = Some(started.file_id);
            start = entries.len();
        }
        if let Some(episode) = group.first().map(|&index| &show.episodes[index]) {
            titles.push(format!(
                "{} S{}E{}",
                show.title, episode.season_number, episode.episode_number
            ));
        }
        entries.push(entry);
    }
    Ok(Plan {
        entries,
        titles,
        start,
        source_id: started.source_id,
        path: started.path.clone(),
        file_id: Some(started.file_id),
    })
}

fn plan_file(
    core: &Arc<CoreShared>,
    source_id: u64,
    path: &str,
    file_id: Option<u64>,
) -> Result<Plan, FfiSourceError> {
    let path = locator(path)?;
    let mut entry = Entry::new(
        core,
        Subject::File {
            source_id,
            path: path.clone(),
        },
    );
    entry.asked = file_id;
    Ok(Plan {
        titles: vec![file_name(&path)],
        entries: vec![entry],
        start: 0,
        source_id,
        path,
        file_id,
    })
}

fn queue_item(key: String, title: String, resolver: Arc<Entry>) -> QueueItem {
    let file_id = resolver.asked;
    QueueItem {
        key,
        title,
        subtitle: None,
        file_id,
        resolver,
    }
}

/// Where the snapshots of a folder come from.
trait Snapshots {
    async fn next_snapshot(&mut self) -> Option<Result<FolderSnapshot, SourceError>>;
}

impl Snapshots for FolderCursor {
    async fn next_snapshot(&mut self) -> Option<Result<FolderSnapshot, SourceError>> {
        self.next().await
    }
}

/// The videos, in name order, of the first complete snapshot that shows
/// `current`. An earlier one can be a cached listing from before the file was
/// there, so it is passed over.
async fn videos_beside(
    listing: &mut impl Snapshots,
    current: &str,
) -> Option<Vec<(String, Option<u64>)>> {
    while let Some(snapshot) = listing.next_snapshot().await {
        let snapshot = snapshot.ok()?;
        if !snapshot.complete {
            continue;
        }
        let mut videos: Vec<(String, Option<u64>)> = snapshot
            .entries
            .into_iter()
            .filter(|entry| !entry.is_folder && entry.category == Some(FileCategory::Video))
            .filter_map(|entry| Some((locator(&entry.path).ok()?, entry.file_id)))
            .collect();
        if videos.iter().any(|(path, _)| path == current) {
            videos.sort_by_cached_key(|(path, _)| natural_sort_key(&file_name(path)));
            return Some(videos);
        }
    }
    None
}

/// The videos beside `current`, in name order. `None` when the folder cannot
/// be listed or does not show the file being played.
async fn folder_items(
    core: &Arc<CoreShared>,
    source_id: u64,
    current: &str,
    playing: &QueueItem,
) -> Option<Vec<QueueItem>> {
    let folder = current.rsplit_once('/').map_or("", |(folder, _)| folder);
    let mut cursor = core
        .manager
        .open_folder(source_id, folder, FolderQuery::default())
        .await
        .ok()?;
    let videos = videos_beside(&mut cursor, current).await?;
    let items = videos
        .into_iter()
        .map(|(path, file_id)| {
            if path == current {
                return playing.clone();
            }
            let title = file_name(&path);
            let mut entry = Entry::new(core, Subject::File { source_id, path });
            entry.asked = file_id;
            queue_item(entry.subject.key(), title, Arc::new(entry))
        })
        .collect();
    Some(items)
}

#[uniffi::export]
impl FfiPlayerSession {
    /// Opens `target` with the list around it and returns the `open_id` that
    /// states and positions carry.
    ///
    /// Usable until `shutdown`. It fails, and leaves what was playing alone,
    /// when the target or its file cannot be found or reached. Connecting
    /// happens on the core's threads. Any later open, `jump_to`, `next`,
    /// `previous`, `stop` or `shutdown` makes this fail with `Cancelled` or
    /// `Closed` and load nothing.
    ///
    /// For a movie or an episode the whole list is there on return, and each
    /// item's file is picked when it is loaded. For a file the list holds that
    /// file alone and grows to its folder once the folder has been read; if it
    /// cannot be read, the list stays as it is. `start_at` applies to the
    /// started item; items reached later resume on their own.
    ///
    /// While a file that streams is loaded, pictures are read from its source
    /// one at a time.
    pub async fn play_target(
        &self,
        core: Arc<FfiCore>,
        target: FfiPlayTarget,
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
                let lists_folder = matches!(target, FfiPlayTarget::File { .. });
                let planned = async {
                    let core = Arc::clone(&worker);
                    let plan = tokio::task::spawn_blocking(move || match target {
                        FfiPlayTarget::Movie { movie_id, file_id } => {
                            plan_movie(&core, movie_id, file_id)
                        }
                        FfiPlayTarget::Episode {
                            episode_id,
                            file_id,
                        } => plan_episode(&core, episode_id, file_id),
                        FfiPlayTarget::File {
                            source_id,
                            path,
                            file_id,
                        } => plan_file(&core, source_id, &path, file_id),
                    })
                    .await
                    .map_err(|_| FfiSourceError::Other)??;
                    let prepared =
                        prepare(&worker, plan.source_id, &plan.path, plan.file_id).await?;
                    Ok::<_, FfiSourceError>((plan, prepared))
                };
                let prepared = tokio::select! {
                    biased;
                    _ = cancel.cancelled() => return Err(FfiSourceError::Cancelled),
                    prepared = planned => prepared,
                };
                // A failure that arrives after a later operation is moot.
                if cancel.is_cancelled() {
                    return Err(FfiSourceError::Cancelled);
                }
                let (mut plan, (media, file_id)) = prepared?;
                if let Some(entry) = plan.entries.get_mut(plan.start) {
                    entry.asked = file_id;
                    let media = media.resolved(&worker, plan.source_id);
                    let media = remembering(media, &worker.db, plan.source_id, &plan.path, file_id);
                    *lock(&entry.ready) = Some(media.with_file_id(file_id));
                    *lock(&entry.used) = file_id;
                }
                let items: Vec<QueueItem> = plan
                    .entries
                    .into_iter()
                    .zip(plan.titles)
                    .map(|(entry, title)| queue_item(entry.subject.key(), title, Arc::new(entry)))
                    .collect();
                let playing = items.get(plan.start).cloned();
                let (start, start_at) = (plan.start, start_at.into());
                let opening = Weak::clone(&session);
                let open_id = tokio::task::spawn_blocking(move || {
                    let session = opening.upgrade().ok_or(FfiSourceError::Closed)?;
                    session
                        .open_pending_queue(pending, items, start, start_at, paused)
                        .map_err(open_error)
                })
                .await
                .map_err(|_| FfiSourceError::Other)??;
                if let (true, Some(playing)) = (lists_folder, playing) {
                    complete_list(worker, session, open_id, plan.source_id, plan.path, playing);
                }
                Ok(open_id)
            })
            .await
    }

    /// The list with the latest watch progress.
    ///
    /// Blocking work runs on the core's threads. Empty when nothing is open.
    /// Fails with `Closed` after the core is closed, or `Storage`.
    pub async fn queue_contents(
        &self,
        core: Arc<FfiCore>,
    ) -> Result<FfiQueueContents, FfiSourceError> {
        let shared = Arc::clone(&core.shared);
        let contents = self.inner.queue_contents();
        let current = self.inner.state().queue.and_then(|queue| queue.current_key);
        let worker = Arc::clone(&shared);
        shared
            .run(async move {
                tokio::task::spawn_blocking(move || describe(&worker.db, contents, current))
                    .await
                    .map_err(|_| FfiSourceError::Other)?
                    .map_err(|_| FfiSourceError::Storage)
            })
            .await
    }

    /// Plays the next item. With none, nothing happens. Takes over from an
    /// open still in progress. Returns at once; what happens arrives on the
    /// listener, as do failures to load the item. Fails only after `shutdown`.
    pub fn next(&self) -> Result<(), VeloxFfiError> {
        self.inner.next().map_err(session_error)
    }

    /// Plays the item before the current one (in shuffle, the one played
    /// before it). Otherwise like `next`.
    pub fn previous(&self) -> Result<(), VeloxFfiError> {
        self.inner.previous().map_err(session_error)
    }

    /// Plays the item with `key`. An unknown key does nothing. Otherwise like
    /// `next`.
    pub fn jump_to(&self, key: String) -> Result<(), VeloxFfiError> {
        self.inner.jump(key).map_err(session_error)
    }

    /// Moves an item to `index`, counted in the list after taking it out.
    /// Playback goes on. An unknown key does nothing. Returns at once; fails
    /// only after `shutdown`.
    pub fn move_queue_item(&self, key: String, index: u32) -> Result<(), VeloxFfiError> {
        self.inner
            .move_item(key, index as usize)
            .map_err(session_error)
    }

    /// Takes an item out of the list. Removing the one playing lets it play to
    /// its end. Otherwise like `move_queue_item`.
    pub fn remove_queue_item(&self, key: String) -> Result<(), VeloxFfiError> {
        self.inner.remove_item(key).map_err(session_error)
    }

    /// Sets how the list moves on. Kept for later lists too. Usable any time
    /// before `shutdown`; returns at once.
    pub fn set_queue_mode(&self, mode: FfiQueueMode) -> Result<(), VeloxFfiError> {
        self.inner
            .set_queue_mode(mode.into())
            .map_err(session_error)
    }

    /// Sets what happens when an item finishes. Like `set_queue_mode`.
    pub fn set_after_playback(&self, after: FfiAfterPlayback) -> Result<(), VeloxFfiError> {
        self.inner
            .set_after_playback(after.into())
            .map_err(session_error)
    }

    /// Sets or clears the sleep timer. A timer of minutes starts counting now.
    /// Zero minutes pauses at once. Like `set_queue_mode`.
    pub fn set_sleep_timer(&self, timer: FfiSleepTimer) -> Result<(), VeloxFfiError> {
        self.inner
            .set_sleep_timer(timer.into())
            .map_err(session_error)
    }

    /// Time left on a timer of minutes, as of now; `None` without one. Also
    /// pauses if the time is up and the pause has not happened yet. Returns at
    /// once, so a countdown on screen can ask every second.
    pub fn refresh_sleep_remaining(&self) -> Option<u64> {
        self.inner.refresh_sleep_timer();
        self.inner
            .state()
            .queue
            .and_then(|queue| queue.sleep_remaining_ms)
    }
}

/// Reads the folder of the file just opened and puts the whole of it in the
/// list, unless the list was replaced or closed meanwhile.
fn complete_list(
    core: Arc<CoreShared>,
    session: Weak<PlayerSession>,
    open_id: u64,
    source_id: u64,
    path: String,
    playing: QueueItem,
) {
    let handle = core.handle.clone();
    let shutdown = core.shutdown.clone();
    handle.spawn(async move {
        let items = tokio::select! {
            biased;
            _ = shutdown.cancelled() => return,
            items = folder_items(&core, source_id, &path, &playing) => items,
        };
        let Some(items) = items else {
            return;
        };
        let _ = tokio::task::spawn_blocking(move || {
            if let Some(session) = session.upgrade() {
                // Only a closed session refuses, and then there is no list.
                let _ = session.replace_queue_for(open_id, items);
            }
        })
        .await;
    });
}

fn describe(
    db: &VeloxDatabase,
    contents: QueueContents,
    current: Option<String>,
) -> Result<FfiQueueContents, StorageError> {
    let entries: Vec<Option<&Entry>> = contents
        .items
        .iter()
        .map(|item| {
            item.resolver
                .as_any()
                .and_then(|any| any.downcast_ref::<Entry>())
        })
        .collect();

    // One read of the show or movie serves every item of it.
    let mut show: Option<PlaylistShow> = None;
    let mut movies: HashMap<u64, Option<PlaylistMovie>> = HashMap::new();
    let mut file_ids = Vec::new();
    for entry in entries.iter().flatten() {
        match &entry.subject {
            Subject::Episodes { ids } if show.is_none() => {
                if let Some(&first) = ids.first() {
                    show = db.playlist_show(first)?;
                }
            }
            Subject::Movie { movie_id, .. } if !movies.contains_key(movie_id) => {
                movies.insert(*movie_id, db.playlist_movie(*movie_id)?);
            }
            Subject::File { .. } => file_ids.extend(lock(&entry.used).or(entry.asked)),
            _ => {}
        }
    }
    let files = db.playlist_files(&file_ids)?;
    let online: HashMap<u64, bool> = db
        .list_sources()?
        .into_iter()
        .map(|source| (source.id, source.available))
        .collect();
    let mut items = Vec::with_capacity(entries.len());
    let mut owners = Vec::with_capacity(entries.len());
    let mut resumable = Vec::new();
    for (item, entry) in contents.items.iter().zip(&entries) {
        let mut described = FfiQueueItem {
            key: item.key.clone(),
            source_id: None,
            path: None,
            file_id: None,
            kind: FfiQueueItemKind::File {
                name: item.title.clone(),
            },
            plays_on_its_own: FfiPlaysOnItsOwn::Always,
            duration_ms: None,
            watched: false,
            position_ms: None,
            source_available: true,
            still: None,
        };
        let mut owner = None;
        if let Some(entry) = entry {
            described.plays_on_its_own = entry.plays.into();
            // The playing item reports what it loaded, not what it would now.
            let loaded = if current.as_ref() == Some(&item.key) {
                *lock(&entry.used)
            } else {
                None
            };
            let pick = |candidates: &[&PlaylistFile]| {
                candidates
                    .iter()
                    .copied()
                    .find(|file| Some(file.file_id) == loaded)
                    .or_else(|| entry.choose(candidates))
                    .cloned()
            };
            let mut file = None;
            // Positions follow other versions, one lookup each, so an episode
            // is only asked about when some version stopped part way.
            let mut ask = true;
            match &entry.subject {
                Subject::Episodes { ids } => {
                    let held: Vec<_> = ids
                        .iter()
                        .filter_map(|&id| show.as_ref()?.episode(id))
                        .collect();
                    if let (Some(show), Some(first)) = (&show, held.first()) {
                        file = pick(&show.entry_files(ids));
                        described.kind = FfiQueueItemKind::Episode {
                            show_title: show.title.clone(),
                            season_number: first.season_number,
                            episode_number: first.episode_number,
                            end_episode_number: (held.len() > 1)
                                .then(|| held[held.len() - 1].episode_number),
                            title: first.title.clone(),
                        };
                        described.watched = held
                            .iter()
                            .all(|episode| episode.files.iter().any(|file| file.watched));
                        ask = held
                            .iter()
                            .any(|episode| episode.files.iter().any(|file| file.in_progress));
                        owner = Some(MediaRef::Episode(first.episode_id));
                    }
                }
                Subject::Movie { movie_id, part } => {
                    if let Some(Some(movie)) = movies.get(movie_id) {
                        let candidates = movie.part_files(*part);
                        file = pick(&candidates);
                        described.kind = FfiQueueItemKind::Movie {
                            title: movie.title.clone(),
                            part: *part,
                        };
                        described.watched = candidates.iter().any(|file| file.watched);
                        owner = Some(MediaRef::Movie(*movie_id));
                    }
                }
                Subject::File { source_id, path } => {
                    let record = lock(&entry.used).or(entry.asked);
                    file = record.and_then(|id| files.get(&id).cloned());
                    described.source_id = Some(*source_id);
                    described.path = Some(path.clone());
                    described.file_id = record;
                    described.kind = FfiQueueItemKind::File {
                        name: file_name(path),
                    };
                    described.watched = file.as_ref().is_some_and(|file| file.watched);
                    described.source_available = online.get(source_id).copied().unwrap_or(false);
                }
            }
            match file {
                Some(file) => {
                    described.source_id = Some(file.source_id);
                    described.path = Some(file.path.clone());
                    described.file_id = Some(file.file_id);
                    described.duration_ms = file.duration_ms;
                    described.source_available = file.source_available();
                    if ask {
                        resumable.push((items.len(), file.file_id));
                    }
                }
                // Nothing left that could play it.
                None if !matches!(entry.subject, Subject::File { .. }) => {
                    described.source_available = false;
                }
                None => {}
            }
        }
        owners.push(owner);
        items.push(described);
    }

    let ask: Vec<u64> = resumable.iter().map(|&(_, id)| id).collect();
    let positions = db.playlist_positions(&ask)?;
    for (index, file_id) in resumable {
        items[index].position_ms = positions.get(&file_id).copied();
    }

    let wanted: Vec<MediaRef> = owners.iter().flatten().copied().collect();
    let art = db.playlist_art(&wanted)?;
    for (item, owner) in items.iter_mut().zip(owners) {
        item.still = owner
            .and_then(|owner| art.get(&owner).cloned())
            .map(FfiArtRef::from);
    }

    Ok(FfiQueueContents {
        revision: contents.revision,
        open_id: contents.open_id,
        items,
    })
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;

    use velox_sources::FolderEntry;

    use super::*;

    impl Snapshots for VecDeque<FolderSnapshot> {
        async fn next_snapshot(&mut self) -> Option<Result<FolderSnapshot, SourceError>> {
            self.pop_front().map(Ok)
        }
    }

    fn snapshot(names: &[&str], stale: bool) -> FolderSnapshot {
        let entries = names
            .iter()
            .map(|name| FolderEntry {
                name: (*name).into(),
                path: format!("Clips/{name}"),
                is_folder: false,
                category: Some(FileCategory::Video),
                size_bytes: None,
                modified_at_epoch_sec: None,
                hidden: false,
                in_library: None,
                folder_kind: None,
                pinned: false,
                file_id: None,
                title: None,
                movie_id: None,
                episode_id: None,
                progress: None,
                watched: false,
                duration_ms: None,
                quality: None,
            })
            .collect();
        FolderSnapshot {
            path: "Clips".into(),
            entries,
            complete: true,
            hidden_other_count: 0,
            read_at_epoch_sec: 0,
            read_elapsed_ms: 0,
            stale,
            truncated: false,
            refresh_error: None,
        }
    }

    #[tokio::test]
    async fn a_cached_listing_without_the_file_waits_for_the_fresh_one() {
        let mut listing = VecDeque::from([
            snapshot(&["b.mkv"], true),
            snapshot(&["b.mkv", "a10.mkv", "a2.mkv"], false),
        ]);
        let videos = videos_beside(&mut listing, "Clips/a2.mkv").await;
        let paths: Vec<String> = videos
            .expect("the fresh listing")
            .into_iter()
            .map(|(path, _)| path)
            .collect();
        assert_eq!(paths, ["Clips/a2.mkv", "Clips/a10.mkv", "Clips/b.mkv"]);
    }

    #[tokio::test]
    async fn a_listing_that_never_shows_the_file_is_given_up() {
        let mut listing = VecDeque::from([snapshot(&["b.mkv"], true)]);
        assert!(videos_beside(&mut listing, "Clips/a.mkv").await.is_none());
    }

    #[test]
    fn only_extras_beside_a_movie_wait_to_be_picked() {
        for name in [
            "Harbor-trailer.mkv",
            "Behind the Scenes.mkv",
            "Making Of.mp4",
            "deleted.scenes 2.mkv",
            "Interviews.mkv",
        ] {
            assert_eq!(
                plays_beside("Harbor (2019)", name),
                PlaysOnItsOwn::Never,
                "{name}"
            );
        }
        for name in ["Lantern (2004).mkv", "The Interview (2001).mkv", "clip.mkv"] {
            assert_eq!(
                plays_beside("Harbor (2019)", name),
                PlaysOnItsOwn::WhenRepeatingOrShuffling,
                "{name}"
            );
        }
    }
}
