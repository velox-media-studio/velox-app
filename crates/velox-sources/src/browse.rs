use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use tokio::sync::mpsc;
use tokio::task::AbortHandle;
use tokio_util::sync::CancellationToken;
use velox_model::library::SourceKind;
use velox_model::library::{
    AttachmentKind, BrowsedEntry, FolderFile, FolderKind, LibraryFolderRule, PlayState,
};
use velox_model::quality::QualityFacts;
use velox_protocol::{DirEntry, EntryKind, FileSystem, ProtocolError};
use velox_storage::{natural_sort_key, VeloxDatabase};

use crate::cache::{CachedFolder, DirectoryCache};
use crate::clock::Clock;
use crate::error::SourceError;

/// Maximum number of entries delivered in one folder snapshot.
pub const MAX_FOLDER_ENTRIES: usize = 50_000;
/// Maximum number of raw entries read from a directory before truncating.
pub const MAX_RAW_ENTRIES: usize = 200_000;

/// Visible file classification used by the folder browser.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum FileCategory {
    Video,
    Photo,
    Subtitle,
    Other,
}

/// Sort field for folder listings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum FolderSort {
    #[default]
    Name,
    Modified,
    Size,
    Duration,
}

/// Folder listing options.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FolderQuery {
    pub sort: FolderSort,
    pub descending: bool,
    pub show_all: bool,
}

impl Default for FolderQuery {
    fn default() -> Self {
        Self {
            sort: FolderSort::Name,
            descending: false,
            show_all: false,
        }
    }
}

/// One entry in a folder snapshot, merging remote filesystem data with local
/// library metadata.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FolderEntry {
    pub name: String,
    pub path: String,
    pub is_folder: bool,
    /// `None` for folders.
    pub category: Option<FileCategory>,
    pub size_bytes: Option<u64>,
    pub modified_at_epoch_sec: Option<i64>,
    pub hidden: bool,
    /* Folder metadata */
    pub in_library: Option<bool>,
    pub folder_kind: Option<FolderKind>,
    pub pinned: bool,
    /* File metadata from the local database when known */
    pub file_id: Option<u64>,
    pub title: Option<String>,
    pub movie_id: Option<u64>,
    pub episode_id: Option<u64>,
    pub progress: Option<PlayState>,
    pub watched: bool,
    pub duration_ms: Option<u64>,
    /// What the header of a known file said; `None` until it has been read.
    pub quality: Option<QualityFacts>,
}

/// Why refreshing a stale folder snapshot failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RefreshError {
    WrongPassword,
    CertificateUntrusted,
    CertificateChanged,
    Offline,
    TemporarilyUnavailable,
    PermissionDenied,
    NotFound,
    Other,
}

impl From<&SourceError> for RefreshError {
    fn from(error: &SourceError) -> Self {
        match error {
            SourceError::WrongPassword => RefreshError::WrongPassword,
            SourceError::CertificateUntrusted(_) => RefreshError::CertificateUntrusted,
            SourceError::CertificateChanged { .. } => RefreshError::CertificateChanged,
            SourceError::Offline => RefreshError::Offline,
            SourceError::TemporarilyUnavailable => RefreshError::TemporarilyUnavailable,
            SourceError::PermissionDenied { .. } => RefreshError::PermissionDenied,
            SourceError::NotFound => RefreshError::NotFound,
            _ => RefreshError::Other,
        }
    }
}

/// Complete folder snapshot delivered by [`FolderCursor::next`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FolderSnapshot {
    pub path: String,
    pub entries: Vec<FolderEntry>,
    pub complete: bool,
    /// Number of non-video files hidden by the default filter.
    pub hidden_other_count: u64,
    pub read_at_epoch_sec: i64,
    pub read_elapsed_ms: u64,
    /// True when entries come from the offline cache.
    pub stale: bool,
    /// True when more than [`MAX_FOLDER_ENTRIES`] visible entries existed.
    pub truncated: bool,
    /// Why the most recent refresh failed, when this snapshot is stale.
    pub refresh_error: Option<RefreshError>,
}

/// Streaming folder listing cursor. Each call returns a full replacement
/// snapshot; dropping it cancels the network request.
pub struct FolderCursor {
    rx: mpsc::Receiver<Result<FolderSnapshot, SourceError>>,
    cancel: CancellationToken,
    abort: Option<AbortHandle>,
    done: bool,
}

impl FolderCursor {
    pub async fn next(&mut self) -> Option<Result<FolderSnapshot, SourceError>> {
        if self.done {
            return None;
        }
        match self.rx.recv().await {
            Some(Ok(snapshot)) => Some(Ok(snapshot)),
            Some(Err(error)) => {
                self.done = true;
                Some(Err(error))
            }
            None => {
                self.done = true;
                None
            }
        }
    }
}

impl Drop for FolderCursor {
    fn drop(&mut self) {
        self.cancel.cancel();
        if let Some(abort) = self.abort.take() {
            abort.abort();
        }
    }
}

#[derive(Default, Clone)]
pub(crate) struct DbFolderInfo {
    pub rules: Vec<LibraryFolderRule>,
    pub pinned: HashSet<String>,
    pub files: HashMap<String, FolderFile>,
}

impl DbFolderInfo {
    pub(crate) fn load(
        db: &Arc<VeloxDatabase>,
        source_id: u64,
        path: &str,
    ) -> Result<Self, SourceError> {
        let rules = db
            .list_library_folders(source_id)
            .map_err(SourceError::from)?;
        let pinned = db
            .list_pinned_folders()
            .map_err(SourceError::from)?
            .into_iter()
            .filter(|pin| pin.source_id == source_id)
            .map(|pin| pin.path)
            .collect();
        let files = db
            .list_folder(source_id, path)
            .map_err(SourceError::from)?
            .into_iter()
            .map(|file| (file.locator.clone(), file))
            .collect();
        Ok(Self {
            rules,
            pinned,
            files,
        })
    }

    fn effective_rule(&self, folder: &str) -> (bool, FolderKind) {
        let mut best: Option<&LibraryFolderRule> = None;
        for rule in &self.rules {
            let matches = if rule.path.is_empty() {
                true
            } else {
                folder == rule.path
                    || folder
                        .strip_prefix(&rule.path)
                        .is_some_and(|rest| rest.starts_with('/'))
            };
            if matches && best.is_none_or(|current| rule.path.len() > current.path.len()) {
                best = Some(rule);
            }
        }
        best.map(|rule| (rule.included, rule.kind))
            .unwrap_or((true, FolderKind::Auto))
    }
}

enum ProducerMsg {
    Batch(Vec<DirEntry>),
    Done,
    Failed(SourceError),
}

struct SortSlot {
    name_key: String,
    modified: i64,
    size: u64,
    duration: u64,
    path: String,
}

/// Classify a raw entry for display/counting. Dot-prefixed files, symbolic
/// links and special files are never videos.
pub(crate) fn classify_entry(entry: &DirEntry) -> FileCategory {
    if velox_scan::media::is_video_entry(entry) {
        return FileCategory::Video;
    }
    if !velox_scan::media::is_regular_named_entry(entry) {
        return FileCategory::Other;
    }
    match velox_scan::media::attachment_kind(&entry.name) {
        Some(AttachmentKind::Image) => FileCategory::Photo,
        Some(AttachmentKind::Subtitle) => FileCategory::Subtitle,
        _ => FileCategory::Other,
    }
}

fn modified_epoch(entry: &DirEntry) -> Option<i64> {
    entry
        .modified
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map(|duration| duration.as_secs() as i64)
}

fn entry_is_displayed_folder(entry: &DirEntry, show_all: bool) -> bool {
    let left_out = if show_all {
        velox_scan::media::is_dot_or_system_folder(entry)
    } else {
        velox_scan::media::is_hidden_or_system_folder(entry)
    };
    entry.kind == EntryKind::Directory && !left_out
}

pub(crate) fn should_stop_reading(raw_count: usize, visible_count: usize) -> bool {
    raw_count >= MAX_RAW_ENTRIES || visible_count >= MAX_FOLDER_ENTRIES
}

pub(crate) fn batch_visible_delta(batch: &[DirEntry], show_all: bool) -> usize {
    let mut count = 0usize;
    for entry in batch {
        if entry.name == "." || entry.name == ".." {
            continue;
        }
        if entry.kind == EntryKind::Directory {
            if entry_is_displayed_folder(entry, show_all) {
                count += 1;
            }
            continue;
        }
        if entry.name.starts_with('.') {
            continue;
        }
        let category = classify_entry(entry);
        if show_all || category == FileCategory::Video {
            count += 1;
        }
    }
    count
}

#[allow(clippy::too_many_arguments)]
fn build_snapshot(
    path: &str,
    raw: &[DirEntry],
    query: FolderQuery,
    info: &DbFolderInfo,
    read_at_epoch_sec: i64,
    read_elapsed_ms: u64,
    complete: bool,
    stale: bool,
    raw_truncated: bool,
    refresh_error: Option<RefreshError>,
) -> FolderSnapshot {
    let mut entries = Vec::new();
    let mut hidden_other_count = 0u64;
    let mut truncated = raw_truncated;
    let mut sort_slots = Vec::new();

    for entry in raw {
        if entry.name == "." || entry.name == ".." {
            continue;
        }
        let is_folder = entry.kind == EntryKind::Directory;
        if is_folder {
            if !entry_is_displayed_folder(entry, query.show_all) {
                continue;
            }
            if entries.len() >= MAX_FOLDER_ENTRIES {
                truncated = true;
                break;
            }
            let (in_library, folder_kind) = info.effective_rule(&entry.path);
            let name_key = natural_sort_key(&entry.name);
            let modified = modified_epoch(entry).unwrap_or(i64::MIN);
            sort_slots.push(SortSlot {
                name_key,
                modified,
                size: 0,
                duration: 0,
                path: entry.path.clone(),
            });
            entries.push(FolderEntry {
                name: entry.name.clone(),
                path: entry.path.clone(),
                is_folder: true,
                category: None,
                size_bytes: entry.size,
                modified_at_epoch_sec: modified_epoch(entry),
                hidden: entry.hidden.unwrap_or(false) || entry.name.starts_with('.'),
                in_library: Some(in_library),
                folder_kind: Some(folder_kind),
                pinned: info.pinned.contains(&entry.path),
                file_id: None,
                title: None,
                movie_id: None,
                episode_id: None,
                progress: None,
                watched: false,
                duration_ms: None,
                quality: None,
            });
            continue;
        }
        if entry.name.starts_with('.') {
            continue;
        }
        let category = classify_entry(entry);
        if !query.show_all && category != FileCategory::Video {
            hidden_other_count += 1;
            continue;
        }
        if entries.len() >= MAX_FOLDER_ENTRIES {
            truncated = true;
            break;
        }
        let db_file = info.files.get(&entry.path);
        let duration_ms = db_file.and_then(|file| file.duration_ms);
        let title = db_file.and_then(|file| {
            file.movie_title
                .clone()
                .or_else(|| file.episode_title.clone())
        });
        let progress = db_file.and_then(|file| file.progress.clone());
        let watched = db_file.is_some_and(|file| file.watched);
        let name_key = natural_sort_key(&entry.name);
        let modified = modified_epoch(entry).unwrap_or(i64::MIN);
        sort_slots.push(SortSlot {
            name_key,
            modified,
            size: entry.size.unwrap_or(0),
            duration: duration_ms.unwrap_or(0),
            path: entry.path.clone(),
        });
        entries.push(FolderEntry {
            name: entry.name.clone(),
            path: entry.path.clone(),
            is_folder: false,
            category: Some(category),
            size_bytes: entry.size,
            modified_at_epoch_sec: modified_epoch(entry),
            hidden: entry.hidden.unwrap_or(false) || entry.name.starts_with('.'),
            in_library: None,
            folder_kind: None,
            pinned: false,
            file_id: db_file.map(|file| file.file_id),
            title,
            movie_id: db_file.and_then(|file| file.movie_id),
            episode_id: db_file.and_then(|file| file.episode_id),
            progress,
            watched,
            duration_ms,
            quality: db_file.and_then(|file| file.quality),
        });
    }

    let mut indices: Vec<usize> = (0..entries.len()).collect();
    indices.sort_by(|&left, &right| {
        let a = &entries[left];
        let b = &entries[right];
        let folder_order = b.is_folder.cmp(&a.is_folder);
        if folder_order != std::cmp::Ordering::Equal {
            return folder_order;
        }
        let sa = &sort_slots[left];
        let sb = &sort_slots[right];
        let primary = match query.sort {
            FolderSort::Name => sa.name_key.cmp(&sb.name_key),
            FolderSort::Modified => sa.modified.cmp(&sb.modified),
            FolderSort::Size => sa.size.cmp(&sb.size),
            FolderSort::Duration => sa.duration.cmp(&sb.duration),
        };
        let primary = if query.descending {
            primary.reverse()
        } else {
            primary
        };
        primary
            .then_with(|| sa.name_key.cmp(&sb.name_key))
            .then_with(|| sa.path.cmp(&sb.path))
    });
    let sorted = indices
        .into_iter()
        .map(|index| entries[index].clone())
        .collect();
    FolderSnapshot {
        path: path.to_string(),
        entries: sorted,
        complete,
        hidden_other_count,
        read_at_epoch_sec,
        read_elapsed_ms,
        stale,
        truncated,
        refresh_error,
    }
}

fn error_blocks_cache(error: &SourceError) -> bool {
    matches!(
        error,
        SourceError::PermissionDenied { .. }
            | SourceError::WrongPassword
            | SourceError::SourceRemoved
            | SourceError::Cancelled
            | SourceError::KeychainLocked
            | SourceError::KeychainUnavailable
    )
}

pub(crate) type ErrorMapper = Arc<dyn Fn(ProtocolError) -> SourceError + Send + Sync>;

pub(crate) struct OpenFolderParams {
    pub fs: Arc<dyn FileSystem>,
    pub source_id: Option<u64>,
    pub cache: Option<Arc<DirectoryCache>>,
    pub db: Arc<VeloxDatabase>,
    pub clock: Arc<dyn Clock>,
    pub path: String,
    pub query: FolderQuery,
    pub map_error: ErrorMapper,
}

/// What search remembers of a listed entry: the folders and videos a browser
/// shows.
pub(crate) fn browsed_entry(entry: &DirEntry) -> Option<BrowsedEntry> {
    let shown = !entry.hidden.unwrap_or(false)
        && !entry.name.starts_with('.')
        && (entry_is_displayed_folder(entry, false) || velox_scan::media::is_video_entry(entry));
    shown.then(|| BrowsedEntry {
        name: entry.name.clone(),
        is_dir: entry.kind == EntryKind::Directory,
        size_bytes: entry.size.unwrap_or(0),
    })
}

/// Lets search find what this listing showed. Runs on its own, so browsing
/// never waits for the database.
fn record_for_search(
    db: Arc<VeloxDatabase>,
    source_id: u64,
    path: &str,
    raw: Arc<Vec<DirEntry>>,
    complete: bool,
) {
    let path = path.to_string();
    tokio::task::spawn_blocking(move || {
        // Search shows and matches paths, and a server's are made of ids.
        let server = matches!(
            db.get_source(source_id),
            Ok(Some(source)) if matches!(source.kind, SourceKind::Jellyfin | SourceKind::Emby)
        );
        if server {
            return;
        }
        let entries: Vec<BrowsedEntry> = raw.iter().filter_map(browsed_entry).collect();
        if let Err(error) = db.record_browsed_folder(source_id, &path, &entries, complete) {
            tracing::warn!(%error, "browsed folder was not recorded for search");
        }
    });
}

/// Drops what search remembered of a folder that is no longer there.
fn forget_for_search(db: Arc<VeloxDatabase>, source_id: u64, path: &str) {
    let path = path.to_string();
    tokio::task::spawn_blocking(move || {
        if let Err(error) = db.forget_browsed(source_id, &path) {
            tracing::warn!(%error, "browsed folder was not forgotten");
        }
    });
}

#[allow(clippy::too_many_arguments)]
async fn build_snapshot_blocking(
    path: String,
    raw: Arc<Vec<DirEntry>>,
    query: FolderQuery,
    info: Arc<DbFolderInfo>,
    read_at_epoch_sec: i64,
    read_elapsed_ms: u64,
    complete: bool,
    stale: bool,
    raw_truncated: bool,
    refresh_error: Option<RefreshError>,
) -> Result<FolderSnapshot, SourceError> {
    tokio::task::spawn_blocking(move || {
        build_snapshot(
            &path,
            &raw,
            query,
            &info,
            read_at_epoch_sec,
            read_elapsed_ms,
            complete,
            stale,
            raw_truncated,
            refresh_error,
        )
    })
    .await
    .map_err(|_| SourceError::Other)
}

pub(crate) async fn open_folder_cursor(
    params: OpenFolderParams,
) -> Result<FolderCursor, SourceError> {
    let OpenFolderParams {
        fs,
        source_id,
        cache,
        db,
        clock,
        path,
        query,
        map_error,
    } = params;
    let (out_tx, out_rx) = mpsc::channel::<Result<FolderSnapshot, SourceError>>(8);
    let (prod_tx, mut prod_rx) = mpsc::channel::<ProducerMsg>(8);
    let cancel = CancellationToken::new();
    let cache_epoch = match (source_id, cache.as_ref()) {
        (Some(id), Some(cache)) => Some(cache.source_epoch(id)),
        _ => None,
    };

    // Start the network listing immediately, without waiting for cache or DB.
    let fs_clone = Arc::clone(&fs);
    let path_clone = path.clone();
    let producer_cancel = cancel.clone();
    let producer_map = Arc::clone(&map_error);
    let producer_handle = tokio::spawn(async move {
        let listing = tokio::select! {
            _ = producer_cancel.cancelled() => return,
            result = fs_clone.list(&path_clone) => result,
        };
        let mut listing = match listing {
            Ok(listing) => listing,
            Err(error) => {
                let _ = prod_tx.send(ProducerMsg::Failed(producer_map(error))).await;
                return;
            }
        };
        loop {
            let next = tokio::select! {
                _ = producer_cancel.cancelled() => return,
                next = listing.next_batch() => next,
            };
            match next {
                Some(Ok(batch)) => {
                    if prod_tx.send(ProducerMsg::Batch(batch)).await.is_err() {
                        return;
                    }
                }
                Some(Err(error)) => {
                    let _ = prod_tx.send(ProducerMsg::Failed(producer_map(error))).await;
                    return;
                }
                None => {
                    let _ = prod_tx.send(ProducerMsg::Done).await;
                    return;
                }
            }
        }
    });
    let producer_abort = producer_handle.abort_handle();
    drop(producer_handle);

    let worker_cancel = cancel.clone();
    let worker_start = clock.now_monotonic();
    let worker_path = path.clone();
    let worker_clock = Arc::clone(&clock);
    let worker_db = Arc::clone(&db);
    let worker_cache = cache.clone();
    let worker_handle = tokio::spawn(async move {
        let start = worker_start;
        let info = match source_id {
            Some(id) => {
                let db_clone = Arc::clone(&worker_db);
                let path_clone = worker_path.clone();
                match tokio::task::spawn_blocking(move || {
                    DbFolderInfo::load(&db_clone, id, &path_clone)
                })
                .await
                {
                    Ok(Ok(info)) => Arc::new(info),
                    Ok(Err(error)) => {
                        let _ = out_tx.send(Err(error)).await;
                        return;
                    }
                    Err(_) => {
                        let _ = out_tx.send(Err(SourceError::Other)).await;
                        return;
                    }
                }
            }
            None => Arc::new(DbFolderInfo::default()),
        };

        let (cache_tx, mut cache_rx) = mpsc::channel::<Option<CachedFolder>>(1);
        let mut cache_task = None;
        let mut cache_done = true;
        if let (Some(id), Some(cache)) = (source_id, worker_cache.clone()) {
            cache_done = false;
            let path_clone = worker_path.clone();
            let handle = tokio::spawn(async move {
                let result = cache.load_raw(id, &path_clone).await;
                let _ = cache_tx.send(result).await;
            });
            cache_task = Some(handle);
        }

        let mut raw: Arc<Vec<DirEntry>> = Arc::new(Vec::new());
        let mut total_raw = 0usize;
        let mut visible_count = 0usize;
        let mut raw_truncated = false;
        let mut cached: Option<CachedFolder> = None;
        let mut cached_emitted = false;
        let mut last_stale: Option<FolderSnapshot> = None;
        let mut sent_any = false;
        let mut next_progress = start + Duration::from_millis(300);
        let mut progress_gap = Duration::from_millis(300);
        loop {
            let deadline = if !cached_emitted && cached.is_some() {
                start + Duration::from_millis(300)
            } else {
                next_progress
            };
            tokio::select! {
                _ = worker_cancel.cancelled() => return,
                _ = worker_clock.sleep_until(deadline) => {
                    if !cache_done {
                        match cache_rx.try_recv() {
                            Ok(result) => {
                                cache_done = true;
                                if let Some(result) = result {
                                    cached = Some(result);
                                }
                            }
                            Err(tokio::sync::mpsc::error::TryRecvError::Empty) => {
                                if let Ok(result) = tokio::time::timeout(
                                    Duration::from_millis(5),
                                    cache_rx.recv(),
                                )
                                .await
                                {
                                    cache_done = true;
                                    if let Some(Some(result)) = result {
                                        cached = Some(result);
                                    }
                                }
                            }
                            Err(tokio::sync::mpsc::error::TryRecvError::Disconnected) => {
                                cache_done = true;
                            }
                        }
                    }
                    let elapsed = worker_clock.now_monotonic().saturating_sub(start).as_millis() as u64;
                    if !cached_emitted {
                        if let Some(stale) = cached.take() {
                            let snapshot = match build_snapshot_blocking(
                                worker_path.clone(),
                                Arc::new(stale.entries),
                                query,
                                Arc::clone(&info),
                                stale.read_at_epoch_sec,
                                elapsed,
                                true,
                                true,
                                stale.truncated,
                                None,
                            ).await {
                                Ok(snapshot) => snapshot,
                                Err(error) => {
                                    let _ = out_tx.send(Err(error)).await;
                                    return;
                                }
                            };
                            last_stale = Some(snapshot.clone());
                            let _ = out_tx.send(Ok(snapshot)).await;
                            cached_emitted = true;
                            sent_any = true;
                            next_progress = worker_clock.now_monotonic() + progress_gap;
                            continue;
                        }
                    }
                    if !cached_emitted && (!raw.is_empty() || !sent_any) {
                        let snapshot = match build_snapshot_blocking(
                            worker_path.clone(),
                            Arc::clone(&raw),
                            query,
                            Arc::clone(&info),
                            worker_clock.now_epoch_sec(),
                            elapsed,
                            false,
                            false,
                            raw_truncated,
                            None,
                        ).await {
                            Ok(snapshot) => snapshot,
                            Err(error) => {
                                let _ = out_tx.send(Err(error)).await;
                                return;
                            }
                        };
                        let _ = out_tx.send(Ok(snapshot)).await;
                        sent_any = true;
                    }
                    progress_gap = (progress_gap * 2).min(Duration::from_secs(2));
                    next_progress = worker_clock.now_monotonic() + progress_gap;
                }
                cache_result = cache_rx.recv(), if !cache_done => {
                    cache_done = true;
                    if let Some(Some(result)) = cache_result {
                        cached = Some(result);
                    }
                    if let Some(handle) = cache_task.take() {
                        let _ = handle.await;
                    }
                }
                message = prod_rx.recv() => {
                    let Some(message) = message else {
                        let _ = out_tx.send(Err(SourceError::Other)).await;
                        return;
                    };
                    match message {
                        ProducerMsg::Batch(batch) => {
                            total_raw = total_raw.saturating_add(batch.len());
                            visible_count = visible_count.saturating_add(batch_visible_delta(&batch, query.show_all));
                            Arc::make_mut(&mut raw).extend(batch);
                            if should_stop_reading(total_raw, visible_count) {
                                raw_truncated = true;
                                producer_abort.abort();
                                break;
                            }
                        }
                        ProducerMsg::Done => {
                            break;
                        }
                        ProducerMsg::Failed(error) => {
                            if !cache_done {
                                if let Some(Some(result)) = cache_rx.recv().await {
                                    cached = Some(result);
                                }
                            }
                            if matches!(error, SourceError::NotFound) {
                                if let (Some(id), Some(cache)) = (source_id, worker_cache.clone()) {
                                    let _ = cache.remove_entry(id, &worker_path).await;
                                }
                                if let Some(id) = source_id {
                                    forget_for_search(Arc::clone(&worker_db), id, &worker_path);
                                }
                                let _ = out_tx.send(Err(error)).await;
                                return;
                            }
                            if cached_emitted {
                                if let Some(mut snapshot) = last_stale.take() {
                                    snapshot.refresh_error = Some(RefreshError::from(&error));
                                    let _ = out_tx.send(Ok(snapshot)).await;
                                }
                                return;
                            }
                            if error_blocks_cache(&error) {
                                let _ = out_tx.send(Err(error)).await;
                                return;
                            }
                            if let Some(stale) = cached.take() {
                                let elapsed = worker_clock.now_monotonic().saturating_sub(start).as_millis() as u64;
                                let snapshot = match build_snapshot_blocking(
                                    worker_path.clone(),
                                    Arc::new(stale.entries),
                                    query,
                                    Arc::clone(&info),
                                    stale.read_at_epoch_sec,
                                    elapsed,
                                    true,
                                    true,
                                    stale.truncated,
                                    Some(RefreshError::from(&error)),
                                ).await {
                                    Ok(snapshot) => snapshot,
                                    Err(err) => {
                                        let _ = out_tx.send(Err(err)).await;
                                        return;
                                    }
                                };
                                let _ = out_tx.send(Ok(snapshot)).await;
                            } else if !cached_emitted {
                                let _ = out_tx.send(Err(error)).await;
                            }
                            return;
                        }
                    }
                }
            }
        }

        if !cache_done {
            if let Some(handle) = cache_task.take() {
                handle.abort();
            }
        }
        let elapsed = worker_clock
            .now_monotonic()
            .saturating_sub(start)
            .as_millis() as u64;
        let read_at = worker_clock.now_epoch_sec();
        let snapshot = match build_snapshot_blocking(
            worker_path.clone(),
            Arc::clone(&raw),
            query,
            Arc::clone(&info),
            read_at,
            elapsed,
            true,
            false,
            raw_truncated,
            None,
        )
        .await
        {
            Ok(snapshot) => snapshot,
            Err(error) => {
                let _ = out_tx.send(Err(error)).await;
                return;
            }
        };
        // Deliver the complete result before writing the cache.
        let cache_guard = match (source_id, worker_cache, cache_epoch) {
            (Some(id), Some(cache), Some(epoch)) => Some((
                id,
                cache.clone(),
                cache.begin_write_for_epoch(id, &worker_path, epoch),
            )),
            _ => None,
        };
        let _ = out_tx.send(Ok(snapshot)).await;
        if let Some(id) = source_id {
            record_for_search(
                Arc::clone(&worker_db),
                id,
                &worker_path,
                Arc::clone(&raw),
                !raw_truncated,
            );
        }
        if let Some((id, cache, guard)) = cache_guard {
            let path_for_store = worker_path.clone();
            let raw_for_store = Arc::clone(&raw);
            tokio::spawn(async move {
                let _ = cache
                    .store_raw_guarded(
                        guard,
                        id,
                        &path_for_store,
                        &raw_for_store,
                        raw_truncated,
                        read_at,
                    )
                    .await;
            });
        }
    });
    let abort = Some(worker_handle.abort_handle());
    drop(worker_handle);
    Ok(FolderCursor {
        rx: out_rx,
        cancel,
        abort,
        done: false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(name: &str, kind: EntryKind, hidden: bool) -> DirEntry {
        DirEntry {
            name: name.into(),
            path: name.into(),
            kind,
            size: Some(1),
            modified: None,
            etag: None,
            hidden: Some(hidden),
            symlink: false,
        }
    }

    fn shown(raw: &[DirEntry], show_all: bool) -> Vec<(String, bool)> {
        let info = DbFolderInfo {
            rules: Vec::new(),
            pinned: Default::default(),
            files: Default::default(),
        };
        let query = FolderQuery {
            show_all,
            ..FolderQuery::default()
        };
        let snapshot = build_snapshot("", raw, query, &info, 0, 0, true, false, false, None);
        assert_eq!(batch_visible_delta(raw, show_all), snapshot.entries.len());
        snapshot
            .entries
            .into_iter()
            .map(|entry| (entry.name, entry.hidden))
            .collect()
    }

    #[test]
    fn a_folder_the_server_marks_hidden_shows_only_with_show_all() {
        let raw = [
            entry("Marked", EntryKind::Directory, true),
            entry("Plain", EntryKind::Directory, false),
            entry(".dot", EntryKind::Directory, true),
            entry("@eaDir", EntryKind::Directory, false),
            entry("#recycle", EntryKind::Directory, true),
        ];
        assert_eq!(shown(&raw, false), [("Plain".to_string(), false)]);
        assert_eq!(
            shown(&raw, true),
            [("Marked".to_string(), true), ("Plain".to_string(), false)]
        );
        assert!(browsed_entry(&raw[0]).is_none());
    }
}
