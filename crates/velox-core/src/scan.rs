//! Scan queue: at most one scan per source and two at once.

use std::collections::{BTreeMap, HashSet, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use tokio_util::sync::CancellationToken;
use velox_library::Pull;
use velox_library::{LibraryError, LibraryProgress, LibraryStage, TmdbStatus};
use velox_model::library::SourceKind;
use velox_model::library::{LibraryFilter, LibraryQuery, MediaType};
use velox_sources::{SourceOptions, SourceState};
use velox_storage::VeloxDatabase;

use crate::media_info::scan_activity;
use crate::VeloxCore;

/// The pipeline runs this many jobs at once; the rest wait here as queued.
const MAX_RUNNING: usize = 2;
/// How long automatic scanning leaves a source alone after a failed scan.
const FAILED_COOLDOWN: Duration = Duration::from_secs(5 * 60);
/// The same after the user cancelled one.
const CANCELLED_COOLDOWN: Duration = Duration::from_secs(30 * 60);

/// State of the metadata service during a finished scan.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MetadataStatus {
    Ok,
    Offline,
    /// No key is set; only file names and NFO files were used.
    NotConfigured,
    KeyRejected,
}

impl From<TmdbStatus> for MetadataStatus {
    fn from(value: TmdbStatus) -> Self {
        match value {
            TmdbStatus::Ok => Self::Ok,
            TmdbStatus::Offline => Self::Offline,
            TmdbStatus::NotConfigured => Self::NotConfigured,
            TmdbStatus::KeyRejected => Self::KeyRejected,
        }
    }
}

/// Why a scan failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScanFailure {
    Offline,
    WrongPassword,
    /// The server's certificate needs confirmation.
    Certificate,
    KeychainUnavailable,
    NotFound,
    SourceRemoved,
    Storage,
    Other,
}

/// Where a scan is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScanPhase {
    Queued,
    /// Reading folders; nothing recognized yet.
    Listing,
    Identifying {
        recognized: u64,
        files_done: u64,
        /// Grows until `listing_done`.
        files_total: u64,
        listing_done: bool,
    },
    Completed {
        /// Movies and shows that are new to the library.
        added: u64,
        /// Files of this source waiting for a manual match.
        unmatched: u64,
        metadata: MetadataStatus,
    },
    Failed {
        reason: ScanFailure,
    },
    Cancelled,
}

impl ScanPhase {
    pub fn is_final(&self) -> bool {
        matches!(
            self,
            Self::Completed { .. } | Self::Failed { .. } | Self::Cancelled
        )
    }
}

/// The latest state of a source's scan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScanState {
    pub source_id: u64,
    /// Scanned folder; `None` for the whole source.
    pub path: Option<String>,
    pub phase: ScanPhase,
}

struct Running {
    run_id: u64,
    path: Option<String>,
    full: bool,
    cancel: CancellationToken,
}

impl Running {
    /// Whether this run already does what a user asking for `path` wants. An
    /// automatic import of a server only lists changes, so it does not.
    fn covers(&self, path: Option<&str>, server: bool) -> bool {
        !self.cancel.is_cancelled() && self.path.as_deref() == path && (self.full || !server)
    }
}

fn is_media_server(kind: SourceKind) -> bool {
    matches!(kind, SourceKind::Jellyfin | SourceKind::Emby)
}

#[derive(Default)]
struct SourceScan {
    state: Option<ScanState>,
    running: Option<Running>,
    pending: Vec<Option<String>>,
    /// The queued scan was not asked for, so a server only lists changes.
    auto: bool,
    cooldown_until: Option<Instant>,
}

#[derive(Default)]
struct Queue {
    sources: BTreeMap<u64, SourceScan>,
    order: VecDeque<u64>,
    running: usize,
    next_run_id: u64,
    /// Counts finished scans, to notice one ending while an automatic scan is
    /// being decided.
    finished: u64,
}

#[derive(Default)]
pub(crate) struct ScanQueue {
    queue: Mutex<Queue>,
}

impl ScanQueue {
    fn lock(&self) -> MutexGuard<'_, Queue> {
        self.queue
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub(crate) fn states(&self) -> Vec<ScanState> {
        self.lock()
            .sources
            .values()
            .filter_map(|source| source.state.clone())
            .collect()
    }

    pub(crate) fn finished_count(&self) -> u64 {
        self.lock().finished
    }

    pub(crate) fn is_idle(&self) -> bool {
        self.lock().running == 0
    }

    pub(crate) fn cancel_all(&self) {
        let mut queue = self.lock();
        queue.order.clear();
        for source in queue.sources.values_mut() {
            source.pending.clear();
            if let Some(running) = &source.running {
                running.cancel.cancel();
            }
        }
    }
}

fn publish(
    core: &VeloxCore,
    source: &mut SourceScan,
    source_id: u64,
    path: Option<String>,
    phase: ScanPhase,
) {
    let state = ScanState {
        source_id,
        path,
        phase,
    };
    if source.state.as_ref() != Some(&state) {
        source.state = Some(state.clone());
        core.media_info
            .set_scan(source_id, scan_activity(&state.phase));
        core.events.scan_changed(state);
    }
}

/// Queues a scan the user asked for.
pub(crate) fn request(core: &Arc<VeloxCore>, source_id: u64, path: Option<String>) {
    let path = path
        .map(|path| path.trim_matches('/').to_string())
        .filter(|path| !path.is_empty());
    // Only a media server has a smaller scan than the one asked for.
    let server = matches!(
        core.db.get_source(source_id),
        Ok(Some(source)) if is_media_server(source.kind)
    );
    let mut queue = core.scans.lock();
    let source = queue.sources.entry(source_id).or_default();
    source.cooldown_until = None;
    source.auto = false;
    let already_running = source
        .running
        .as_ref()
        .is_some_and(|running| running.covers(path.as_deref(), server));
    if already_running || source.pending.contains(&None) || source.pending.contains(&path) {
        return;
    }
    enqueue(core, &mut queue, source_id, path);
}

/// Queues an automatic whole-source scan, unless one is already on its way,
/// one finished since `finished_before` was read, or the source is cooling
/// down.
pub(crate) fn request_auto(core: &Arc<VeloxCore>, source_id: u64, finished_before: u64) {
    let mut queue = core.scans.lock();
    if queue.finished != finished_before {
        return;
    }
    let source = queue.sources.entry(source_id).or_default();
    let cooling = source
        .cooldown_until
        .is_some_and(|until| Instant::now() < until);
    if source.running.is_some() || !source.pending.is_empty() || cooling {
        return;
    }
    source.auto = true;
    enqueue(core, &mut queue, source_id, None);
}

fn enqueue(core: &Arc<VeloxCore>, queue: &mut Queue, source_id: u64, path: Option<String>) {
    let source = queue.sources.entry(source_id).or_default();
    if path.is_none() {
        source.pending.clear();
    }
    source.pending.push(path.clone());
    if source.running.is_none() && source.pending.len() == 1 {
        publish(core, source, source_id, path, ScanPhase::Queued);
        queue.order.push_back(source_id);
    }
    pump(core, queue);
}

fn pump(core: &Arc<VeloxCore>, queue: &mut Queue) {
    while queue.running < MAX_RUNNING && !core.is_closed() {
        let Some(source_id) = queue.order.pop_front() else {
            return;
        };
        let run_id = queue.next_run_id;
        let Some(source) = queue.sources.get_mut(&source_id) else {
            continue;
        };
        if source.running.is_some() || source.pending.is_empty() {
            continue;
        }
        let path = source.pending.remove(0);
        let cancel = CancellationToken::new();
        let full = !std::mem::take(&mut source.auto);
        source.running = Some(Running {
            run_id,
            full,
            path: path.clone(),
            cancel: cancel.clone(),
        });
        publish(core, source, source_id, path.clone(), ScanPhase::Listing);
        queue.next_run_id += 1;
        queue.running += 1;
        let core_clone = Arc::clone(core);
        core.handle.spawn(async move {
            let work = Arc::clone(&core_clone);
            // A separate task, so a panic still frees the slot.
            let phase =
                tokio::spawn(
                    async move { run(&work, source_id, run_id, path, full, cancel).await },
                )
                .await
                .unwrap_or_else(|_| failed(ScanFailure::Other));
            // A scan may have replaced or dropped local pictures.
            let _ = core_clone.images.remove_unused().await;
            finish(&core_clone, source_id, run_id, phase);
        });
    }
}

pub(crate) fn cancel(core: &Arc<VeloxCore>, source_id: u64) {
    let mut queue = core.scans.lock();
    let Some(source) = queue.sources.get_mut(&source_id) else {
        return;
    };
    source.pending.clear();
    if let Some(running) = &source.running {
        running.cancel.cancel();
    } else if let Some(state) = source.state.clone() {
        if state.phase == ScanPhase::Queued {
            source.cooldown_until = Some(Instant::now() + CANCELLED_COOLDOWN);
            publish(core, source, source_id, state.path, ScanPhase::Cancelled);
        }
    }
    queue.order.retain(|id| *id != source_id);
}

/// Drops everything known about a removed source.
pub(crate) fn forget(core: &Arc<VeloxCore>, source_id: u64) {
    let mut queue = core.scans.lock();
    queue.order.retain(|id| *id != source_id);
    if let Some(running) = queue
        .sources
        .remove(&source_id)
        .and_then(|source| source.running)
    {
        running.cancel.cancel();
    }
    core.events.forget(source_id);
    core.media_info.forget(source_id);
}

fn finish(core: &Arc<VeloxCore>, source_id: u64, run_id: u64, phase: ScanPhase) {
    let mut queue = core.scans.lock();
    queue.running = queue.running.saturating_sub(1);
    queue.finished += 1;
    if let Some(source) = queue.sources.get_mut(&source_id) {
        if source
            .running
            .as_ref()
            .is_some_and(|running| running.run_id == run_id)
        {
            let path = source.running.take().and_then(|running| running.path);
            source.cooldown_until = match phase {
                ScanPhase::Failed { .. } => Some(Instant::now() + FAILED_COOLDOWN),
                ScanPhase::Cancelled => Some(Instant::now() + CANCELLED_COOLDOWN),
                _ => None,
            };
            publish(core, source, source_id, path, phase);
            if let Some(next) = source.pending.first().cloned() {
                publish(core, source, source_id, next, ScanPhase::Queued);
                queue.order.push_back(source_id);
            }
        }
    }
    pump(core, &mut queue);
}

fn progress(core: &VeloxCore, source_id: u64, run_id: u64, progress: LibraryProgress) {
    if !matches!(
        progress.stage,
        LibraryStage::Scanning | LibraryStage::Matching
    ) {
        return;
    }
    let mut queue = core.scans.lock();
    let Some(source) = queue.sources.get_mut(&source_id) else {
        return;
    };
    let Some(path) = source
        .running
        .as_ref()
        .filter(|running| running.run_id == run_id && !running.cancel.is_cancelled())
        .map(|running| running.path.clone())
    else {
        return;
    };
    let identifying = progress.listing_done
        || progress.files_done > 0
        || progress.recognized_items > 0
        || progress.stage == LibraryStage::Matching;
    let phase = if identifying {
        ScanPhase::Identifying {
            recognized: progress.recognized_items,
            files_done: progress.files_done,
            files_total: progress.files_total,
            listing_done: progress.listing_done,
        }
    } else {
        ScanPhase::Listing
    };
    publish(core, source, source_id, path, phase);
}

/// Movies and shows of one source.
pub fn library_items(
    db: &VeloxDatabase,
    source_id: u64,
) -> Result<HashSet<(bool, u64)>, velox_storage::StorageError> {
    let page = db.get_library_page(&LibraryQuery {
        filter: LibraryFilter {
            source_id: Some(source_id),
            ..LibraryFilter::default()
        },
        limit: 1_000_000,
        ..LibraryQuery::default()
    })?;
    Ok(page
        .items
        .iter()
        .map(|item| (matches!(item.media_type, MediaType::Movie), item.id))
        .collect())
}

async fn items(core: &VeloxCore, source_id: u64) -> Option<HashSet<(bool, u64)>> {
    let db = Arc::clone(&core.db);
    tokio::task::spawn_blocking(move || library_items(&db, source_id).ok())
        .await
        .ok()
        .flatten()
}

async fn run(
    core: &Arc<VeloxCore>,
    source_id: u64,
    run_id: u64,
    path: Option<String>,
    full: bool,
    cancel: CancellationToken,
) -> ScanPhase {
    let Some(before) = items(core, source_id).await else {
        return failed(ScanFailure::Storage);
    };
    let db = Arc::clone(&core.db);
    let source = match tokio::task::spawn_blocking(move || db.get_source(source_id)).await {
        Ok(Ok(source)) => source,
        _ => return failed(ScanFailure::Storage),
    };
    let server = source.is_some_and(|source| is_media_server(source.kind));
    let weak = Arc::downgrade(core);
    let on_progress = move |update| {
        if let Some(core) = weak.upgrade() {
            progress(&core, source_id, run_id, update);
        }
    };
    let scope = path.as_deref().unwrap_or("");
    let result = if server {
        let Ok(Some(server)) = core.manager.media_server(source_id).await else {
            return failed(failure_reason(core, source_id, ScanFailure::Offline).await);
        };
        core.pipeline
            .run_server(source_id, server, scope, full, cancel.clone(), on_progress)
            .await
    } else {
        let file_system = core.manager.file_system(source_id);
        core.pipeline
            .run(source_id, file_system, scope, cancel.clone(), on_progress)
            .await
    };
    if cancel.is_cancelled() {
        return ScanPhase::Cancelled;
    }
    let report = match result {
        Ok(report) => report,
        Err(LibraryError::SourceNotFound { .. }) => return failed(ScanFailure::SourceRemoved),
        Err(LibraryError::Storage(_)) => return failed(ScanFailure::Storage),
        Err(_) => return failed(failure_reason(core, source_id, ScanFailure::Other).await),
    };
    use velox_scan::{ScanFailureKind, ScanOutcome};
    let fallback = match report.scan.outcome {
        ScanOutcome::Completed => {
            if server {
                // A full import is also what the user asks for by hand.
                core.sync_server(source_id, if full { Pull::Now } else { Pull::IfDue });
            }
            let Some(after) = items(core, source_id).await else {
                return failed(ScanFailure::Storage);
            };
            return ScanPhase::Completed {
                added: after.difference(&before).count() as u64,
                unmatched: report.files_in_review,
                metadata: report.tmdb_status.into(),
            };
        }
        ScanOutcome::Cancelled => return ScanPhase::Cancelled,
        ScanOutcome::Offline => ScanFailure::Offline,
        ScanOutcome::Failed => match report.scan.failure.map(|failure| failure.kind) {
            Some(ScanFailureKind::Unauthorized) => ScanFailure::WrongPassword,
            Some(ScanFailureKind::Network) => ScanFailure::Offline,
            _ => ScanFailure::Other,
        },
    };
    failed(failure_reason(core, source_id, fallback).await)
}

fn failed(reason: ScanFailure) -> ScanPhase {
    ScanPhase::Failed { reason }
}

/// The connection state says more precisely why a scan could not read.
async fn failure_reason(core: &VeloxCore, source_id: u64, fallback: ScanFailure) -> ScanFailure {
    match core.manager.source_status(source_id).await {
        Ok(None) => ScanFailure::SourceRemoved,
        Ok(Some(status)) => match status.state {
            SourceState::Offline => ScanFailure::Offline,
            SourceState::WrongPassword => ScanFailure::WrongPassword,
            SourceState::CertificateUntrusted(_) | SourceState::CertificateChanged { .. } => {
                ScanFailure::Certificate
            }
            SourceState::KeychainUnavailable => ScanFailure::KeychainUnavailable,
            SourceState::NotFound => ScanFailure::NotFound,
            SourceState::Unknown | SourceState::Connecting | SourceState::Online => fallback,
        },
        Err(_) => fallback,
    }
}

/// Starts an automatic scan if the source is online, asks to be checked on
/// open, has something in the library to scan and has not been fully scanned
/// recently.
pub(crate) async fn consider_auto(core: Arc<VeloxCore>, source_id: u64) {
    if !core.is_foreground() || core.is_closed() {
        return;
    }
    let finished_before = core.scans.finished_count();
    let online = matches!(
        core.manager.source_status(source_id).await,
        Ok(Some(status)) if status.state.is_online()
    );
    if !online {
        return;
    }
    let db = Arc::clone(&core.db);
    let rescan_after = core.rescan_after.as_secs() as i64;
    let due = tokio::task::spawn_blocking(move || -> Result<bool, velox_storage::StorageError> {
        let Some(source) = db.get_source(source_id)? else {
            return Ok(false);
        };
        if !SourceOptions::from_json_str(&source.options).check_on_open {
            return Ok(false);
        }
        let rules = db.list_library_folders(source_id)?;
        if !rules.is_empty() && rules.iter().all(|rule| !rule.included) {
            return Ok(false);
        }
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_secs() as i64);
        Ok(db
            .last_completed_full_scan_at(source_id)?
            .is_none_or(|at| now.saturating_sub(at) >= rescan_after))
    })
    .await;
    if matches!(due, Ok(Ok(true))) && core.is_foreground() {
        request_auto(&core, source_id, finished_before);
    }
}

#[cfg(test)]
mod running_tests {
    use super::*;

    fn running(full: bool) -> Running {
        Running {
            run_id: 1,
            path: None,
            full,
            cancel: CancellationToken::new(),
        }
    }

    #[test]
    fn only_a_server_scans_again_while_an_automatic_scan_runs() {
        assert!(running(false).covers(None, false), "a folder source");
        assert!(!running(false).covers(None, true), "a server");
        assert!(running(true).covers(None, true), "already a full import");
        assert!(
            !running(true).covers(Some("Films"), false),
            "another folder"
        );
    }
}
