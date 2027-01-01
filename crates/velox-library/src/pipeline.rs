use crate::plan::{build_groups, prepare_group_metadata, MatchGroup};
use crate::progress::ProgressSink;
use crate::resolve::{resolve_group, ResolvedGroup};
use crate::tmdb::TmdbSession;
use crate::types::{
    LibraryError, LibraryOptions, LibraryProgress, LibraryStage, RunReport, TmdbStatus,
};
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::sync::{mpsc, watch};
use tokio::task::JoinSet;
use tokio_util::sync::CancellationToken;
use velox_metadata::naming::ExternalIds;
use velox_metadata::tmdb::TmdbClient;
use velox_metadata::{MatchDecision, MatchKind, MatchQuery, TmdbError};
use velox_model::library::{ReviewReason, SourceKind};
use velox_protocol::FileSystem;
use velox_scan::{
    scan_source, scan_source_with_folder_events, ScanOptions, ScanOutcome, ScanProgress, ScanReport,
};
use velox_sources::media_server::MediaServerFileSystem;
use velox_storage::{GroupApply, StorageError, VeloxDatabase};

fn now_epoch_sec() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or(0)
}

fn empty_scan_report(outcome: ScanOutcome, elapsed: Duration) -> ScanReport {
    ScanReport {
        elapsed,
        folders_scanned: 0,
        files_scanned: 0,
        files_new: 0,
        files_changed: 0,
        files_unchanged: 0,
        files_moved: 0,
        files_marked_missing: 0,
        unreadable_folders: Vec::new(),
        unsupported: Vec::new(),
        skipped: 0,
        outcome,
        failure: None,
        empty_scan_skipped: false,
        attachments_changed: false,
    }
}

fn status_without_client(client: &Option<TmdbClient>) -> TmdbStatus {
    if client.is_some() {
        TmdbStatus::Ok
    } else {
        TmdbStatus::NotConfigured
    }
}

fn parent_folder(folder: &str) -> &str {
    folder
        .rsplit_once('/')
        .map(|(parent, _)| parent)
        .unwrap_or("")
}

fn chunk_folders(folders: HashSet<String>) -> Vec<Vec<String>> {
    if folders.is_empty() {
        return Vec::new();
    }
    let mut list: Vec<String> = folders.into_iter().collect();
    list.sort();
    let mut chunks = Vec::new();
    let mut current: Vec<String> = Vec::new();
    let mut current_parent: Option<String> = None;
    for folder in list {
        let parent = parent_folder(&folder).to_string();
        let parent_changed = current_parent
            .as_deref()
            .is_some_and(|current| current != parent);
        if !current.is_empty() && ((current.len() >= 200 && parent_changed) || current.len() >= 400)
        {
            chunks.push(std::mem::take(&mut current));
            current_parent = None;
        }
        if current.is_empty() {
            current_parent = Some(parent);
        }
        current.push(folder);
    }
    if !current.is_empty() {
        chunks.push(current);
    }
    chunks
}

fn clone_scan_error(error: &velox_scan::ScanError) -> velox_scan::ScanError {
    match error {
        velox_scan::ScanError::UnsupportedSourceKind { kind } => {
            velox_scan::ScanError::UnsupportedSourceKind { kind: kind.clone() }
        }
        velox_scan::ScanError::SourceNotFound { id } => {
            velox_scan::ScanError::SourceNotFound { id: *id }
        }
        velox_scan::ScanError::InvalidScope(message) => {
            velox_scan::ScanError::InvalidScope(message.clone())
        }
        velox_scan::ScanError::Storage(message) => velox_scan::ScanError::Storage(message.clone()),
        velox_scan::ScanError::TaskFailed(message) => {
            velox_scan::ScanError::TaskFailed(message.clone())
        }
    }
}

fn clone_library_error(error: &LibraryError) -> LibraryError {
    match error {
        LibraryError::Scan(inner) => LibraryError::Scan(clone_scan_error(inner)),
        LibraryError::Storage(inner) => {
            LibraryError::Storage(StorageError::InvalidState(inner.to_string()))
        }
        LibraryError::TaskFailed(message) => LibraryError::TaskFailed(message.clone()),
        LibraryError::SourceNotFound { id } => LibraryError::SourceNotFound { id: *id },
    }
}

#[derive(Default)]
struct ProgressState {
    recognized: AtomicU64,
    files_done: AtomicU64,
    files_total: AtomicU64,
    listing_done: AtomicBool,
    counted: Mutex<HashSet<u64>>,
}

impl ProgressState {
    fn snapshot(&self, stage: LibraryStage) -> LibraryProgress {
        LibraryProgress {
            recognized_items: self.recognized.load(Ordering::Relaxed),
            files_done: self.files_done.load(Ordering::Relaxed),
            files_total: self.files_total.load(Ordering::Relaxed),
            listing_done: self.listing_done.load(Ordering::Relaxed),
            stage,
        }
    }

    fn add_known_files(&self, ids: impl IntoIterator<Item = u64>) {
        let mut guard = match self.counted.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        for id in ids {
            guard.insert(id);
        }
        self.files_total
            .fetch_max(guard.len() as u64, Ordering::Relaxed);
    }

    fn note_scanned_total(&self, total: u64) {
        self.files_total.fetch_max(total, Ordering::Relaxed);
    }
}

#[derive(Default)]
struct RunStats {
    movie_ids: HashSet<u64>,
    show_ids: HashSet<u64>,
    episodes_linked: u64,
    files_ignored: u64,
    skipped_groups: u64,
    skipped_file_ids: HashSet<u64>,
}

struct Job {
    id: u64,
    source_id: u64,
    kind: RequestKind,
    fs: Arc<dyn FileSystem>,
    server: Option<MediaServerFileSystem>,
    cancel: CancellationToken,
    result: Mutex<Option<Result<Arc<RunReport>, Arc<LibraryError>>>>,
    done: watch::Sender<bool>,
    waiters: Mutex<HashMap<u64, Arc<ProgressSink>>>,
    next_waiter: AtomicU64,
    last_emit: Mutex<Instant>,
    runtime: tokio::runtime::Handle,
}

#[derive(Clone, PartialEq, Eq)]
enum RequestKind {
    Run {
        scope: String,
    },
    MatchPending,
    /// A media server source; `full` lists everything again.
    Import {
        scope: String,
        full: bool,
    },
}

impl Job {
    fn broadcast(&self, progress: &LibraryProgress) {
        let subscribers: Vec<Arc<ProgressSink>> = match self.waiters.lock() {
            Ok(guard) => guard.values().cloned().collect(),
            Err(poisoned) => poisoned.into_inner().values().cloned().collect(),
        };
        for sink in subscribers {
            sink.publish(progress.clone());
        }
    }

    fn publish_throttled(&self, progress: &LibraryProgress, force: bool) {
        let now = Instant::now();
        let mut guard = match self.last_emit.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        if force || now.duration_since(*guard) >= Duration::from_millis(100) {
            *guard = now;
            drop(guard);
            self.broadcast(progress);
        }
    }

    fn add_waiter(&self, sink: Arc<ProgressSink>) -> u64 {
        let id = self.next_waiter.fetch_add(1, Ordering::Relaxed);
        match self.waiters.lock() {
            Ok(mut guard) => {
                guard.insert(id, sink);
            }
            Err(poisoned) => {
                poisoned.into_inner().insert(id, sink);
            }
        }
        id
    }

    fn remove_waiter(&self, id: u64) -> usize {
        match self.waiters.lock() {
            Ok(mut guard) => {
                guard.remove(&id);
                guard.len()
            }
            Err(poisoned) => {
                let mut guard = poisoned.into_inner();
                guard.remove(&id);
                guard.len()
            }
        }
    }

    fn has_waiters(&self) -> bool {
        match self.waiters.lock() {
            Ok(guard) => !guard.is_empty(),
            Err(poisoned) => !poisoned.into_inner().is_empty(),
        }
    }

    fn is_finished(&self) -> bool {
        match self.result.lock() {
            Ok(guard) => guard.is_some(),
            Err(poisoned) => poisoned.into_inner().is_some(),
        }
    }

    async fn wait_progress(&self) {
        let subscribers: Vec<Arc<ProgressSink>> = match self.waiters.lock() {
            Ok(guard) => guard.values().cloned().collect(),
            Err(poisoned) => poisoned.into_inner().values().cloned().collect(),
        };
        for sink in subscribers {
            let _ = sink.wait_last_async(Duration::from_millis(20)).await;
        }
    }
}

struct WaiterGuard {
    pipeline: Arc<LibraryPipeline>,
    job: Arc<Job>,
    waiter_id: u64,
    armed: bool,
}

impl WaiterGuard {
    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for WaiterGuard {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        self.armed = false;
        let remaining = self.job.remove_waiter(self.waiter_id);
        if remaining == 0 && !self.job.is_finished() {
            self.job.cancel.cancel();
        }
        self.pipeline.pump();
    }
}

struct CoordState {
    next_job_id: u64,
    jobs: HashMap<u64, Arc<Job>>,
    pending: Vec<u64>,
    active_sources: HashMap<u64, u64>,
    global_active: usize,
}

/// Runs scanning, naming, NFO parsing, TMDB matching and library writes.
pub struct LibraryPipeline {
    db: Arc<VeloxDatabase>,
    options: LibraryOptions,
    tmdb: RwLock<Option<TmdbClient>>,
    state: Mutex<CoordState>,
}

impl LibraryPipeline {
    /// Creates a pipeline sharing a library database.
    pub fn new(db: Arc<VeloxDatabase>, options: LibraryOptions) -> Arc<Self> {
        Arc::new(Self {
            db,
            options,
            tmdb: RwLock::new(None),
            state: Mutex::new(CoordState {
                next_job_id: 1,
                jobs: HashMap::new(),
                pending: Vec::new(),
                active_sources: HashMap::new(),
                global_active: 0,
            }),
        })
    }

    /// Sets or replaces the TMDB client, or clears it when `None`.
    pub fn set_tmdb(&self, client: Option<TmdbClient>) {
        let mut guard = match self.tmdb.write() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        *guard = client;
    }

    /// A library built from names is not missing a key, so it reports none.
    fn reported_status(&self, status: TmdbStatus) -> TmdbStatus {
        if self.options.library_from_names && status == TmdbStatus::NotConfigured {
            TmdbStatus::Ok
        } else {
            status
        }
    }

    /// The metadata client in use, for requests the user waits for.
    pub fn current_tmdb(&self) -> Option<TmdbClient> {
        match self.tmdb.read() {
            Ok(guard) => guard.clone(),
            Err(poisoned) => poisoned.into_inner().clone(),
        }
    }

    /// Scans a source and matches files into the library.
    pub async fn run(
        self: &Arc<Self>,
        source_id: u64,
        fs: Arc<dyn FileSystem>,
        scope: &str,
        cancel: CancellationToken,
        progress: impl FnMut(LibraryProgress) + Send + 'static,
    ) -> Result<RunReport, LibraryError> {
        self.request(
            source_id,
            RequestKind::Run {
                scope: scope.to_string(),
            },
            fs,
            None,
            cancel,
            progress,
        )
        .await
    }

    /// Imports the libraries of a media server source, in place of a scan.
    /// Without `full` only what changed since the last import is listed.
    pub async fn run_server(
        self: &Arc<Self>,
        source_id: u64,
        server: MediaServerFileSystem,
        scope: &str,
        full: bool,
        cancel: CancellationToken,
        progress: impl FnMut(LibraryProgress) + Send + 'static,
    ) -> Result<RunReport, LibraryError> {
        let kind = RequestKind::Import {
            scope: scope.to_string(),
            full,
        };
        let fs = Arc::new(server.clone());
        self.request(source_id, kind, fs, Some(server), cancel, progress)
            .await
    }

    /// Matches pending files of a source without scanning.
    pub async fn match_pending(
        self: &Arc<Self>,
        source_id: u64,
        fs: Arc<dyn FileSystem>,
        cancel: CancellationToken,
        progress: impl FnMut(LibraryProgress) + Send + 'static,
    ) -> Result<RunReport, LibraryError> {
        self.request(
            source_id,
            RequestKind::MatchPending,
            fs,
            None,
            cancel,
            progress,
        )
        .await
    }

    async fn request(
        self: &Arc<Self>,
        source_id: u64,
        kind: RequestKind,
        fs: Arc<dyn FileSystem>,
        server: Option<MediaServerFileSystem>,
        cancel: CancellationToken,
        progress: impl FnMut(LibraryProgress) + Send + 'static,
    ) -> Result<RunReport, LibraryError> {
        let sink = ProgressSink::new(Box::new(progress));
        let (job, waiter_id) = {
            let mut state = match self.state.lock() {
                Ok(guard) => guard,
                Err(poisoned) => poisoned.into_inner(),
            };
            let joinable = state.jobs.values().find_map(|job| {
                if job.source_id != source_id || job.cancel.is_cancelled() || job.kind != kind {
                    return None;
                }
                Some(Arc::clone(job))
            });
            if let Some(job) = joinable {
                let waiter_id = job.add_waiter(Arc::clone(&sink));
                (job, waiter_id)
            } else {
                let id = state.next_job_id;
                state.next_job_id += 1;
                let job = Arc::new(Job {
                    id,
                    source_id,
                    kind,
                    fs,
                    server,
                    cancel: CancellationToken::new(),
                    result: Mutex::new(None),
                    done: watch::channel(false).0,
                    waiters: Mutex::new(HashMap::new()),
                    next_waiter: AtomicU64::new(1),
                    last_emit: Mutex::new(
                        Instant::now()
                            .checked_sub(Duration::from_secs(1))
                            .unwrap_or_else(Instant::now),
                    ),
                    runtime: tokio::runtime::Handle::current(),
                });
                let waiter_id = job.add_waiter(Arc::clone(&sink));
                state.jobs.insert(id, Arc::clone(&job));
                state.pending.push(id);
                (job, waiter_id)
            }
        };
        self.pump();
        let mut guard = WaiterGuard {
            pipeline: Arc::clone(self),
            job: Arc::clone(&job),
            waiter_id,
            armed: true,
        };
        if cancel.is_cancelled() {
            job.remove_waiter(waiter_id);
            guard.disarm();
            if !job.has_waiters() && !job.is_finished() {
                job.cancel.cancel();
            }
            self.pump();
            return Ok(self.cancelled_report(Instant::now()));
        }
        let result = tokio::select! {
            _ = cancel.cancelled() => {
                job.remove_waiter(waiter_id);
                guard.disarm();
                if !job.has_waiters() && !job.is_finished() {
                    job.cancel.cancel();
                }
                self.pump();
                return Ok(self.cancelled_report(Instant::now()));
            }
            result = self.wait_job(Arc::clone(&job)) => result,
        };
        job.remove_waiter(waiter_id);
        guard.disarm();
        drop(sink);
        match result {
            Ok(report) => Ok((*report).clone()),
            Err(error) => Err(clone_library_error(&error)),
        }
    }

    fn cancelled_report(&self, started: Instant) -> RunReport {
        RunReport {
            scan: empty_scan_report(ScanOutcome::Cancelled, started.elapsed()),
            movies_matched: 0,
            shows_matched: 0,
            episodes_linked: 0,
            files_in_review: 0,
            files_ignored: 0,
            skipped_groups: 0,
            tmdb_status: self.reported_status(status_without_client(&self.current_tmdb())),
            tmdb_requests: 0,
            elapsed: started.elapsed(),
        }
    }

    async fn wait_job(&self, job: Arc<Job>) -> Result<Arc<RunReport>, Arc<LibraryError>> {
        let mut rx = job.done.subscribe();
        loop {
            {
                let guard = match job.result.lock() {
                    Ok(guard) => guard,
                    Err(poisoned) => poisoned.into_inner(),
                };
                if let Some(result) = guard.as_ref() {
                    return result.clone();
                }
            }
            if rx.changed().await.is_err() {
                let guard = match job.result.lock() {
                    Ok(guard) => guard,
                    Err(poisoned) => poisoned.into_inner(),
                };
                if let Some(result) = guard.as_ref() {
                    return result.clone();
                }
                return Err(Arc::new(LibraryError::TaskFailed(
                    "pipeline job ended without result".into(),
                )));
            }
        }
    }

    fn pump(self: &Arc<Self>) {
        let mut starts = Vec::new();
        {
            let mut state = match self.state.lock() {
                Ok(guard) => guard,
                Err(poisoned) => poisoned.into_inner(),
            };
            let dead: Vec<u64> = state
                .pending
                .iter()
                .copied()
                .filter(|id| {
                    state
                        .jobs
                        .get(id)
                        .is_some_and(|job| job.cancel.is_cancelled() && !job.has_waiters())
                })
                .collect();
            if !dead.is_empty() {
                state.pending.retain(|id| !dead.contains(id));
                for id in dead {
                    state.jobs.remove(&id);
                }
            }
            while state.global_active < 2 {
                let position = state.pending.iter().position(|id| {
                    state.jobs.get(id).is_some_and(|job| {
                        !state.active_sources.contains_key(&job.source_id)
                            && !(job.cancel.is_cancelled() && !job.has_waiters())
                    })
                });
                let Some(position) = position else {
                    break;
                };
                let id = state.pending.remove(position);
                let Some(job) = state.jobs.get(&id).cloned() else {
                    continue;
                };
                state.active_sources.insert(job.source_id, job.id);
                state.global_active += 1;
                starts.push(job);
            }
        }
        for job in starts {
            let pipeline = Arc::clone(self);
            let runtime = job.runtime.clone();
            runtime.spawn(async move {
                pipeline.run_job(job).await;
            });
        }
    }

    async fn run_job(self: Arc<Self>, job: Arc<Job>) {
        let job_clone = Arc::clone(&job);
        let pipeline = Arc::clone(&self);
        let inner = tokio::spawn(async move { pipeline.execute_job(job_clone).await });
        let result: Result<RunReport, LibraryError> = match inner.await {
            Ok(result) => result,
            Err(error) => Err(LibraryError::TaskFailed(if error.is_panic() {
                "pipeline task panicked".into()
            } else {
                format!("pipeline task failed: {error}")
            })),
        };
        job.wait_progress().await;
        let stored: Result<Arc<RunReport>, Arc<LibraryError>> = match result {
            Ok(report) => Ok(Arc::new(report)),
            Err(error) => Err(Arc::new(error)),
        };
        // The job leaves the table before anyone hears its result, so that a
        // request made after that starts a job of its own.
        {
            let mut state = match self.state.lock() {
                Ok(guard) => guard,
                Err(poisoned) => poisoned.into_inner(),
            };
            if state.active_sources.get(&job.source_id) == Some(&job.id) {
                state.active_sources.remove(&job.source_id);
            }
            if state.global_active > 0 {
                state.global_active -= 1;
            }
            state.jobs.remove(&job.id);
        }
        {
            let mut guard = match job.result.lock() {
                Ok(guard) => guard,
                Err(poisoned) => poisoned.into_inner(),
            };
            *guard = Some(stored);
        }
        let _ = job.done.send(true);
        self.pump();
    }

    async fn load_source(
        &self,
        source_id: u64,
    ) -> Result<Option<velox_model::library::Source>, LibraryError> {
        let db = Arc::clone(&self.db);
        tokio::task::spawn_blocking(move || db.get_source(source_id))
            .await
            .map_err(|error| LibraryError::TaskFailed(error.to_string()))?
            .map_err(LibraryError::Storage)
    }

    async fn source_has_completed_full_scan(&self, source_id: u64) -> Result<bool, LibraryError> {
        let db = Arc::clone(&self.db);
        tokio::task::spawn_blocking(move || db.source_has_completed_full_scan(source_id))
            .await
            .map_err(|error| LibraryError::TaskFailed(error.to_string()))?
            .map_err(LibraryError::Storage)
    }

    async fn should_skip_matching(&self, source_id: u64, now: i64) -> Result<bool, LibraryError> {
        let db = Arc::clone(&self.db);
        tokio::task::spawn_blocking(move || {
            let pending = db.list_pending_files(Some(source_id))?;
            if pending.is_empty() {
                return Ok(true);
            }
            let groups = db.list_review_groups(Some(source_id), true)?;
            let mut by_file: HashMap<u64, &velox_model::library::ReviewGroup> = HashMap::new();
            for group in &groups {
                for file_id in &group.file_ids {
                    by_file.insert(*file_id, group);
                }
            }
            for file in &pending {
                let Some(group) = by_file.get(&file.id) else {
                    return Ok(false);
                };
                let retryable = matches!(
                    group.reason,
                    ReviewReason::NotFound
                        | ReviewReason::Ambiguous
                        | ReviewReason::EpisodeUnknown
                        | ReviewReason::NeedsConversion
                );
                if !retryable
                    || now.saturating_sub(group.last_attempt_at_epoch_sec) >= 7 * 24 * 3600
                {
                    return Ok(false);
                }
            }
            Ok(true)
        })
        .await
        .map_err(|error| LibraryError::TaskFailed(error.to_string()))?
        .map_err(LibraryError::Storage)
    }

    async fn execute_job(&self, job: Arc<Job>) -> Result<RunReport, LibraryError> {
        let started = Instant::now();
        let source_id = job.source_id;
        let source = match self.load_source(source_id).await? {
            Some(source) => source,
            None => return Err(LibraryError::SourceNotFound { id: source_id }),
        };
        if matches!(
            source.kind,
            SourceKind::Jellyfin | SourceKind::Emby | SourceKind::Plex
        ) && (matches!(job.kind, RequestKind::Run { .. })
            || (source.kind == SourceKind::Plex && matches!(job.kind, RequestKind::Import { .. })))
        {
            return Err(LibraryError::Scan(
                velox_scan::ScanError::UnsupportedSourceKind {
                    kind: format!("{:?}", source.kind),
                },
            ));
        }
        if let RequestKind::Import { scope, full } = &job.kind {
            return self.execute_import(&job, scope, *full, started).await;
        }
        // The server has already said what its files are.
        if matches!(source.kind, SourceKind::Jellyfin | SourceKind::Emby) {
            return Ok(RunReport {
                scan: empty_scan_report(ScanOutcome::Completed, started.elapsed()),
                ..self.cancelled_report(started)
            });
        }
        let client = self.current_tmdb();
        let session = TmdbSession::new(Arc::clone(&self.db), client);
        let request_count_start = session.request_count();
        let state = Arc::new(ProgressState::default());
        let mut stats = RunStats::default();
        let scan_report: ScanReport;
        let mut matching_done = false;
        match &job.kind {
            RequestKind::Run { scope } => {
                let first_scan = !self.source_has_completed_full_scan(source_id).await?;
                if first_scan {
                    let (report, first_stats) = self
                        .run_first_scan(&job, &state, &session, source_id, &source.address, scope)
                        .await?;
                    scan_report = report;
                    stats = first_stats;
                    matching_done = true;
                } else {
                    scan_report = self.run_later_scan(&job, &state, source_id, scope).await?;
                }
            }
            // Imports returned above.
            RequestKind::MatchPending | RequestKind::Import { .. } => {
                scan_report = empty_scan_report(ScanOutcome::Completed, Duration::ZERO);
                state.listing_done.store(true, Ordering::Relaxed);
                self.matching_pass(
                    &job,
                    &state,
                    &session,
                    source_id,
                    &source.address,
                    None,
                    &mut stats,
                )
                .await?;
                matching_done = true;
            }
        }
        let now = now_epoch_sec();
        if matches!(scan_report.outcome, ScanOutcome::Completed) && !job.cancel.is_cancelled() {
            if !matching_done {
                let scan_unchanged = scan_report.files_new == 0
                    && scan_report.files_changed == 0
                    && scan_report.files_moved == 0
                    && scan_report.files_marked_missing == 0
                    && !scan_report.attachments_changed;
                let skip = if scan_unchanged {
                    self.should_skip_matching(source_id, now).await?
                } else {
                    false
                };
                if !skip {
                    self.matching_pass(
                        &job,
                        &state,
                        &session,
                        source_id,
                        &source.address,
                        None,
                        &mut stats,
                    )
                    .await?;
                }
            }
            if !job.cancel.is_cancelled() && session.status() == TmdbStatus::Ok {
                self.completion_pass(&job, &session, source_id).await?;
            }
        }
        // Only reads what the scan stored, so it also follows a cancelled run.
        {
            let db = Arc::clone(&self.db);
            tokio::task::spawn_blocking(move || crate::sync_local_artwork(&db, source_id))
                .await
                .map_err(|error| LibraryError::TaskFailed(error.to_string()))?
                .map_err(LibraryError::Storage)?;
        }
        let files_in_review = {
            let db = Arc::clone(&self.db);
            tokio::task::spawn_blocking(move || db.count_review_files(Some(source_id)))
                .await
                .map_err(|error| LibraryError::TaskFailed(error.to_string()))?
                .map_err(LibraryError::Storage)?
        };
        let cutoff = now - 30 * 24 * 3600;
        let db_prune = Arc::clone(&self.db);
        let _ = tokio::task::spawn_blocking(move || db_prune.prune_tmdb_cache(cutoff)).await;
        let tmdb_status = if session.has_client() {
            session.status()
        } else {
            self.reported_status(session.status())
        };
        let tmdb_requests = session.request_count().saturating_sub(request_count_start);
        let stage = match scan_report.outcome {
            ScanOutcome::Completed => LibraryStage::Completed,
            ScanOutcome::Cancelled => LibraryStage::Cancelled,
            ScanOutcome::Offline => LibraryStage::Offline,
            ScanOutcome::Failed => LibraryStage::Failed,
        };
        state.listing_done.store(true, Ordering::Relaxed);
        let final_progress = state.snapshot(stage);
        job.publish_throttled(&final_progress, true);
        // Last, so that everything the scan had to do is behind it.
        let whole_source = matches!(&job.kind, RequestKind::Run { scope } if scope.is_empty());
        if whole_source
            && matches!(scan_report.outcome, ScanOutcome::Completed)
            && !job.cancel.is_cancelled()
        {
            let db = Arc::clone(&self.db);
            tokio::task::spawn_blocking(move || db.record_first_full_scan(source_id))
                .await
                .map_err(|error| LibraryError::TaskFailed(error.to_string()))?
                .map_err(LibraryError::Storage)?;
        }
        let elapsed = started.elapsed();
        if tmdb_status != TmdbStatus::Ok {
            tracing::warn!(
                source_id,
                status = tmdb_status.as_str(),
                requests = tmdb_requests,
                "metadata service stopped"
            );
        }
        tracing::info!(
            source_id,
            movies = stats.movie_ids.len(),
            shows = stats.show_ids.len(),
            episodes = stats.episodes_linked,
            review_files = files_in_review,
            ignored = stats.files_ignored,
            tmdb_requests,
            elapsed_ms = elapsed.as_millis() as u64,
            "library pipeline finished"
        );
        Ok(RunReport {
            scan: scan_report,
            movies_matched: stats.movie_ids.len() as u64,
            shows_matched: stats.show_ids.len() as u64,
            episodes_linked: stats.episodes_linked,
            files_in_review,
            files_ignored: stats.files_ignored,
            skipped_groups: stats.skipped_groups,
            tmdb_status,
            tmdb_requests,
            elapsed,
        })
    }

    async fn execute_import(
        &self,
        job: &Arc<Job>,
        scope: &str,
        full: bool,
        started: Instant,
    ) -> Result<RunReport, LibraryError> {
        let Some(server) = &job.server else {
            return Err(LibraryError::TaskFailed("no server connection".to_string()));
        };
        let progress = |done: u64, total: u64, recognized: u64| {
            job.publish_throttled(
                &LibraryProgress {
                    recognized_items: recognized,
                    files_done: done,
                    files_total: total,
                    listing_done: false,
                    stage: LibraryStage::Scanning,
                },
                false,
            );
        };
        let source_id = job.source_id;
        let summary = crate::import::import(
            &self.db,
            server,
            source_id,
            scope,
            full,
            &job.cancel,
            &progress,
        )
        .await?;
        let stage = match summary.outcome {
            ScanOutcome::Completed => LibraryStage::Completed,
            ScanOutcome::Cancelled => LibraryStage::Cancelled,
            ScanOutcome::Offline => LibraryStage::Offline,
            ScanOutcome::Failed => LibraryStage::Failed,
        };
        job.publish_throttled(
            &LibraryProgress {
                recognized_items: summary.movies + summary.shows,
                files_done: summary.files_seen,
                files_total: summary.files_seen,
                listing_done: true,
                stage,
            },
            true,
        );
        if scope.is_empty() && stage == LibraryStage::Completed && !job.cancel.is_cancelled() {
            let db = Arc::clone(&self.db);
            tokio::task::spawn_blocking(move || db.record_first_full_scan(source_id))
                .await
                .map_err(|error| LibraryError::TaskFailed(error.to_string()))?
                .map_err(LibraryError::Storage)?;
        }
        let mut scan = empty_scan_report(summary.outcome, started.elapsed());
        scan.files_scanned = summary.files_seen;
        scan.files_marked_missing = summary.files_marked_missing;
        Ok(RunReport {
            scan,
            movies_matched: summary.movies,
            shows_matched: summary.shows,
            episodes_linked: summary.episodes,
            ..self.cancelled_report(started)
        })
    }

    async fn run_later_scan(
        &self,
        job: &Arc<Job>,
        state: &Arc<ProgressState>,
        source_id: u64,
        scope: &str,
    ) -> Result<ScanReport, LibraryError> {
        let fs = Arc::clone(&job.fs);
        let db = Arc::clone(&self.db);
        let job_for_progress = Arc::clone(job);
        let state_progress = Arc::clone(state);
        let scan_options: ScanOptions = self.options.scan.clone();
        let cancel_token = job.cancel.clone();
        let scope_owned = scope.to_string();
        let scan = scan_source(
            fs,
            db,
            source_id,
            scope_owned,
            scan_options,
            cancel_token.clone(),
            move |progress: ScanProgress| {
                let stage = match progress.stage {
                    velox_scan::ScanStage::Cancelled => LibraryStage::Cancelled,
                    velox_scan::ScanStage::Offline => LibraryStage::Offline,
                    velox_scan::ScanStage::Failed => LibraryStage::Failed,
                    _ => LibraryStage::Scanning,
                };
                let snapshot = state_progress.snapshot(stage);
                job_for_progress.publish_throttled(&snapshot, false);
            },
        );
        let mut handle = tokio::spawn(scan);
        let result = tokio::select! {
            _ = job.cancel.cancelled() => {
                let _ = (&mut handle).await;
                return Ok(empty_scan_report(ScanOutcome::Cancelled, Duration::ZERO));
            }
            result = &mut handle => match result {
                Ok(Ok(report)) => report,
                Ok(Err(error)) => return Err(LibraryError::Scan(error)),
                Err(error) => return Err(LibraryError::TaskFailed(error.to_string())),
            },
        };
        state.listing_done.store(true, Ordering::Relaxed);
        Ok(result)
    }

    async fn run_first_scan(
        &self,
        job: &Arc<Job>,
        state: &Arc<ProgressState>,
        session: &TmdbSession,
        source_id: u64,
        source_address: &str,
        scope: &str,
    ) -> Result<(ScanReport, RunStats), LibraryError> {
        let (tx, mut rx) = mpsc::unbounded_channel::<String>();
        let fs = Arc::clone(&job.fs);
        let db = Arc::clone(&self.db);
        let scan_options: ScanOptions = self.options.scan.clone();
        let scan_cancel = job.cancel.child_token();
        let cancel_token = scan_cancel.clone();
        let job_progress = Arc::clone(job);
        let state_progress = Arc::clone(state);
        let scope_owned = scope.to_string();
        let scan = scan_source_with_folder_events(
            fs,
            db,
            source_id,
            scope_owned,
            scan_options,
            cancel_token,
            move |progress: ScanProgress| {
                let stage = match progress.stage {
                    velox_scan::ScanStage::Cancelled => LibraryStage::Cancelled,
                    velox_scan::ScanStage::Offline => LibraryStage::Offline,
                    velox_scan::ScanStage::Failed => LibraryStage::Failed,
                    _ => LibraryStage::Scanning,
                };
                state_progress.note_scanned_total(progress.video_files_found);
                let snapshot = state_progress.snapshot(stage);
                job_progress.publish_throttled(&snapshot, false);
            },
            move |folder| {
                let _ = tx.send(folder);
            },
        );
        let mut scan_task = tokio::spawn(scan);
        let mut scan_result: Option<Result<ScanReport, LibraryError>> = None;
        let mut ready: HashSet<String> = HashSet::new();
        let mut stats = RunStats::default();
        loop {
            if job.cancel.is_cancelled() {
                let _ = (&mut scan_task).await;
                return Ok((
                    empty_scan_report(ScanOutcome::Cancelled, Duration::ZERO),
                    stats,
                ));
            }
            tokio::select! {
                _ = job.cancel.cancelled() => {
                    let _ = (&mut scan_task).await;
                    return Ok((empty_scan_report(ScanOutcome::Cancelled, Duration::ZERO), stats));
                }
                result = &mut scan_task, if scan_result.is_none() => {
                    scan_result = Some(match result {
                        Ok(Ok(report)) => Ok(report),
                        Ok(Err(error)) => Err(LibraryError::Scan(error)),
                        Err(error) => Err(LibraryError::TaskFailed(error.to_string())),
                    });
                    state.listing_done.store(true, Ordering::Relaxed);
                    while let Ok(folder) = rx.try_recv() {
                        ready.insert(folder);
                    }
                }
                Some(folder) = rx.recv(), if scan_result.is_none() => {
                    ready.insert(folder);
                    while let Ok(folder) = rx.try_recv() {
                        ready.insert(folder);
                    }
                }
            }
            if !ready.is_empty() {
                let folders = std::mem::take(&mut ready);
                for chunk in chunk_folders(folders) {
                    if job.cancel.is_cancelled() {
                        break;
                    }
                    let set: HashSet<String> = chunk.into_iter().collect();
                    if let Err(error) = self
                        .matching_pass(
                            job,
                            state,
                            session,
                            source_id,
                            source_address,
                            Some(&set),
                            &mut stats,
                        )
                        .await
                    {
                        scan_cancel.cancel();
                        let _ = (&mut scan_task).await;
                        return Err(error);
                    }
                }
            }
            if let Some(result) = &scan_result {
                let report = match result {
                    Ok(report) => report.clone(),
                    Err(LibraryError::Scan(error)) => {
                        return Err(LibraryError::Scan(error.clone()))
                    }
                    Err(other) => return Err(LibraryError::TaskFailed(other.to_string())),
                };
                if !job.cancel.is_cancelled() && matches!(report.outcome, ScanOutcome::Completed) {
                    let db_clone = Arc::clone(&self.db);
                    let skipped: Vec<u64> = stats.skipped_file_ids.iter().copied().collect();
                    let pending = tokio::task::spawn_blocking(move || {
                        db_clone.list_pending_files_not_in_review(source_id)
                    })
                    .await
                    .map_err(|error| LibraryError::TaskFailed(error.to_string()))?
                    .map_err(LibraryError::Storage)?;
                    let folders: HashSet<String> = pending
                        .into_iter()
                        .filter(|file| !skipped.contains(&file.id))
                        .map(|file| file.folder)
                        .collect();
                    if !folders.is_empty() {
                        for chunk in chunk_folders(folders) {
                            if job.cancel.is_cancelled() {
                                break;
                            }
                            let set: HashSet<String> = chunk.into_iter().collect();
                            self.matching_pass(
                                job,
                                state,
                                session,
                                source_id,
                                source_address,
                                Some(&set),
                                &mut stats,
                            )
                            .await?;
                        }
                    }
                }
                return Ok((report, stats));
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn matching_pass(
        &self,
        job: &Arc<Job>,
        state: &Arc<ProgressState>,
        session: &TmdbSession,
        source_id: u64,
        source_address: &str,
        ready_folders: Option<&HashSet<String>>,
        stats: &mut RunStats,
    ) -> Result<(), LibraryError> {
        if let Some(folders) = ready_folders {
            return self
                .matching_pass_chunk(
                    job,
                    state,
                    session,
                    source_id,
                    source_address,
                    folders,
                    stats,
                )
                .await;
        }
        let folders = loop {
            if job.cancel.is_cancelled() {
                return Ok(());
            }
            let db_folders = Arc::clone(&self.db);
            let result =
                tokio::task::spawn_blocking(move || db_folders.list_pending_folders(source_id))
                    .await
                    .map_err(|error| LibraryError::TaskFailed(error.to_string()))?;
            match result {
                Ok(folders) => break folders,
                Err(error) if error.is_busy() => {
                    tokio::time::sleep(Duration::from_millis(2)).await;
                }
                Err(error) => return Err(LibraryError::Storage(error)),
            }
        };
        let folder_set: HashSet<String> = folders.into_iter().collect();
        for chunk in chunk_folders(folder_set) {
            if job.cancel.is_cancelled() {
                break;
            }
            let set: HashSet<String> = chunk.into_iter().collect();
            self.matching_pass_chunk(job, state, session, source_id, source_address, &set, stats)
                .await?;
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    async fn matching_pass_chunk(
        &self,
        job: &Arc<Job>,
        state: &Arc<ProgressState>,
        session: &TmdbSession,
        source_id: u64,
        source_address: &str,
        ready_folders: &HashSet<String>,
        stats: &mut RunStats,
    ) -> Result<(), LibraryError> {
        if job.cancel.is_cancelled() {
            return Ok(());
        }
        let (groups, ignored_ids) = loop {
            if job.cancel.is_cancelled() {
                return Ok(());
            }
            let result = build_groups(&self.db, source_id, Some(ready_folders)).await;
            match result {
                Ok(built) => break built,
                Err(error) if error.is_busy() => {
                    tokio::time::sleep(Duration::from_millis(2)).await;
                }
                Err(error) => return Err(LibraryError::Storage(error)),
            }
        };
        stats.files_ignored += ignored_ids.len() as u64;
        if !ignored_ids.is_empty() {
            state.add_known_files(ignored_ids.iter().copied());
            state
                .files_done
                .fetch_add(ignored_ids.len() as u64, Ordering::Relaxed);
        }
        if groups.is_empty() {
            state.recognized.store(
                (stats.movie_ids.len() + stats.show_ids.len()) as u64,
                Ordering::Relaxed,
            );
            let snapshot = state.snapshot(LibraryStage::Matching);
            job.publish_throttled(&snapshot, false);
            return Ok(());
        }
        let all_pending: Vec<u64> = groups
            .iter()
            .flat_map(|group| group.pending_ids())
            .collect();
        state.add_known_files(all_pending.iter().copied());
        state.recognized.store(
            (stats.movie_ids.len() + stats.show_ids.len()) as u64,
            Ordering::Relaxed,
        );
        let before = state.snapshot(LibraryStage::Matching);
        job.publish_throttled(&before, true);

        // Only read review groups that contain files touched in this pass.
        let ids_for_old = all_pending.clone();
        let old_groups = loop {
            if job.cancel.is_cancelled() {
                return Ok(());
            }
            let db_old = Arc::clone(&self.db);
            let ids_for_old = ids_for_old.clone();
            let result = tokio::task::spawn_blocking(move || {
                db_old.list_review_groups_for_files(source_id, &ids_for_old)
            })
            .await
            .map_err(|error| LibraryError::TaskFailed(error.to_string()))?;
            match result {
                Ok(groups) => break groups,
                Err(error) if error.is_busy() => {
                    tokio::time::sleep(Duration::from_millis(2)).await;
                }
                Err(error) => return Err(LibraryError::Storage(error)),
            }
        };
        let mut old_map: HashMap<u64, Arc<velox_model::library::ReviewGroup>> = HashMap::new();
        for group in old_groups {
            let group = Arc::new(group);
            for file_id in &group.file_ids {
                old_map.insert(*file_id, Arc::clone(&group));
            }
        }

        let old_map = Arc::new(old_map);
        let now = now_epoch_sec();
        let limit = self.options.max_concurrent_groups.max(1);
        let mut iter = groups.into_iter();
        // Groups split off while reading NFO files wait here to be matched.
        let mut prepared: VecDeque<MatchGroup> = VecDeque::new();
        let mut set = JoinSet::new();
        loop {
            while set.len() < limit {
                let (mut group, ready) = match prepared.pop_front() {
                    Some(group) => (group, true),
                    None => match iter.next() {
                        Some(group) => (group, false),
                        None => break,
                    },
                };
                let old_review = old_review_for(&group, &old_map);
                let old_map = Arc::clone(&old_map);
                let session = session.clone();
                let fs = Arc::clone(&job.fs);
                let db = Arc::clone(&self.db);
                let options = self.options.clone();
                let cancel = job.cancel.clone();
                let source_address = source_address.to_string();
                set.spawn(async move {
                    let touched = group.pending_ids();
                    let inner = tokio::spawn(async move {
                        let mut old_review = old_review;
                        if !ready {
                            let mut groups = prepare_group_metadata(
                                &db,
                                &fs,
                                source_id,
                                &source_address,
                                group,
                                &cancel,
                            )
                            .await;
                            if cancel.is_cancelled() {
                                return None;
                            }
                            if groups.len() != 1 {
                                return Some(Step::Split(groups));
                            }
                            group = groups.remove(0);
                            old_review = old_review_for(&group, &old_map);
                        }
                        let touched = group.pending_ids();
                        let separated = group.separated.clone();
                        let resolved = resolve_group(
                            group,
                            &session,
                            &fs,
                            &db,
                            &options,
                            old_review.as_ref(),
                            &cancel,
                            now,
                        )
                        .await;
                        if cancel.is_cancelled() {
                            return None;
                        }
                        Some(Step::Resolved(touched, separated, Box::new(resolved)))
                    });
                    match inner.await {
                        Ok(step) => (touched, step, false),
                        Err(_) => (touched, None, true),
                    }
                });
            }
            if set.is_empty() {
                break;
            }
            let joined = tokio::select! {
                _ = job.cancel.cancelled() => {
                    set.abort_all();
                    return Ok(());
                }
                joined = set.join_next() => joined,
            };
            let (mut touched, step, crashed) = match joined {
                Some(Ok(triple)) => triple,
                Some(Err(_)) => {
                    stats.skipped_groups += 1;
                    (Vec::new(), None, true)
                }
                None => continue,
            };
            if crashed {
                stats.skipped_groups += 1;
                stats.skipped_file_ids.extend(touched.iter().copied());
                state
                    .files_done
                    .fetch_add(touched.len() as u64, Ordering::Relaxed);
                let snapshot = state.snapshot(LibraryStage::Matching);
                job.publish_throttled(&snapshot, false);
                continue;
            }
            let separated;
            let resolved = match step {
                Some(Step::Resolved(ids, apart, resolved)) => {
                    touched = ids;
                    separated = apart;
                    *resolved
                }
                Some(Step::Split(groups)) => {
                    prepared.extend(groups);
                    continue;
                }
                None => continue,
            };
            let resolved = Arc::new(resolved);
            let separated = Arc::new(separated);
            let touched = Arc::new(touched);
            let applied = loop {
                if job.cancel.is_cancelled() {
                    break Ok(None);
                }
                let db_apply = Arc::clone(&self.db);
                let touched_apply = Arc::clone(&touched);
                let resolved_apply = Arc::clone(&resolved);
                let separated_apply = Arc::clone(&separated);
                let cancel_apply = job.cancel.clone();
                let result = tokio::task::spawn_blocking(move || {
                    if cancel_apply.is_cancelled() {
                        return Ok(None);
                    }
                    let input = GroupApply {
                        source_id,
                        touched_file_ids: &touched_apply,
                        disconnect_auto_files: &resolved_apply.disconnect_auto_files,
                        separated_files: &separated_apply,
                        write: resolved_apply.write.as_ref(),
                        review: resolved_apply.review.as_ref(),
                        now,
                    };
                    db_apply.apply_group(&input).map(Some)
                })
                .await
                .map_err(|error| LibraryError::TaskFailed(error.to_string()))?;
                match result {
                    Ok(value) => break Ok(value),
                    Err(error) if error.is_busy() => {
                        tokio::time::sleep(Duration::from_millis(2)).await;
                    }
                    Err(error) if error.is_fatal() => break Err(LibraryError::Storage(error)),
                    Err(error) => {
                        tracing::warn!(source_id, %error, "skipping match group after write error");
                        break Ok(None);
                    }
                }
            };
            match applied {
                Ok(Some(summary)) => {
                    stats.movie_ids.extend(summary.movie_ids);
                    stats.show_ids.extend(summary.show_ids);
                    stats.episodes_linked += summary.episode_files_linked;
                    state
                        .files_done
                        .fetch_add(touched.len() as u64, Ordering::Relaxed);
                }
                Ok(None) => {
                    stats.skipped_groups += 1;
                    stats.skipped_file_ids.extend(touched.iter().copied());
                    state
                        .files_done
                        .fetch_add(touched.len() as u64, Ordering::Relaxed);
                }
                Err(error) => return Err(error),
            }
            state.recognized.store(
                (stats.movie_ids.len() + stats.show_ids.len()) as u64,
                Ordering::Relaxed,
            );
            let snapshot = state.snapshot(LibraryStage::Matching);
            job.publish_throttled(&snapshot, false);
            if job.cancel.is_cancelled() {
                set.abort_all();
                return Ok(());
            }
        }
        let after = state.snapshot(LibraryStage::Matching);
        job.publish_throttled(&after, true);
        Ok(())
    }

    async fn completion_pass(
        &self,
        job: &Arc<Job>,
        session: &TmdbSession,
        source_id: u64,
    ) -> Result<(), LibraryError> {
        let now = now_epoch_sec();
        let cutoff = now - 7 * 24 * 3600;
        let db_for_ids = Arc::clone(&self.db);
        let (movie_ids, show_ids) = tokio::task::spawn_blocking(move || {
            Ok::<_, StorageError>((
                db_for_ids.list_due_incomplete_movie_ids(Some(source_id), cutoff)?,
                db_for_ids.list_due_incomplete_show_ids(Some(source_id), cutoff)?,
            ))
        })
        .await
        .map_err(|error| LibraryError::TaskFailed(error.to_string()))?
        .map_err(LibraryError::Storage)?;
        enum Item {
            Movie(u64),
            Show(u64),
        }
        let mut items: Vec<Item> = movie_ids.into_iter().map(Item::Movie).collect();
        items.extend(show_ids.into_iter().map(Item::Show));
        let limit = 4_usize;
        let mut iter = items.into_iter();
        let mut set = JoinSet::new();
        loop {
            while set.len() < limit
                && session.status() == TmdbStatus::Ok
                && !job.cancel.is_cancelled()
            {
                let Some(item) = iter.next() else {
                    break;
                };
                let db = Arc::clone(&self.db);
                let session = session.clone();
                let cancel = job.cancel.clone();
                set.spawn(async move {
                    match item {
                        Item::Movie(movie_id) => {
                            complete_movie_item(&db, &session, &cancel, movie_id, now).await
                        }
                        Item::Show(show_id) => {
                            complete_show_item(&db, &session, &cancel, show_id, now).await
                        }
                    }
                });
            }
            if set.is_empty() {
                break;
            }
            let joined = tokio::select! {
                _ = job.cancel.cancelled() => {
                    set.abort_all();
                    return Ok(());
                }
                joined = set.join_next() => joined,
            };
            match joined {
                Some(Ok(Ok(()))) | None => {}
                Some(Ok(Err(error))) => return Err(error),
                Some(Err(_)) => {
                    tracing::warn!(source_id, "completion task failed");
                }
            }
            if session.status() != TmdbStatus::Ok || job.cancel.is_cancelled() {
                set.abort_all();
                return Ok(());
            }
        }
        Ok(())
    }
}

/// What a matching task hands back.
enum Step {
    /// Reading the NFO files turned one group into several.
    Split(Vec<MatchGroup>),
    /// The touched files, those separated from a shared movie, and the result.
    Resolved(Vec<u64>, Vec<u64>, Box<ResolvedGroup>),
}

fn old_review_for(
    group: &MatchGroup,
    old_map: &HashMap<u64, Arc<velox_model::library::ReviewGroup>>,
) -> Option<velox_model::library::ReviewGroup> {
    group
        .pending_ids()
        .into_iter()
        .find_map(|file_id| old_map.get(&file_id).map(|g| (**g).clone()))
}

async fn complete_movie_item(
    db: &Arc<VeloxDatabase>,
    session: &TmdbSession,
    cancel: &CancellationToken,
    movie_id: u64,
    now: i64,
) -> Result<(), LibraryError> {
    let db_load = Arc::clone(db);
    let Some(movie) = tokio::task::spawn_blocking(move || db_load.get_movie(movie_id))
        .await
        .map_err(|error| LibraryError::TaskFailed(error.to_string()))?
        .map_err(LibraryError::Storage)?
    else {
        return Ok(());
    };
    let tmdb_id = if let Some(id) = movie.tmdb_id {
        Some(id)
    } else {
        let query = MatchQuery {
            kind: MatchKind::Movie,
            titles: vec![movie.title.clone()],
            year: movie.year,
            ids: ExternalIds {
                tmdb: None,
                imdb: movie.imdb_id.clone(),
                tvdb: None,
            },
            seasons: Vec::new(),
            season_max_episodes: Vec::new(),
            max_running_number: None,
            runtime_ms: None,
        };
        match session.match_query(&query).await {
            Ok(MatchDecision::Accept(candidate)) => Some(candidate.tmdb_id),
            _ => None,
        }
    };
    let Some(tmdb_id) = tmdb_id else {
        let db_mark = Arc::clone(db);
        let _ = tokio::task::spawn_blocking(move || {
            db_mark.mark_movie_completion_attempt(movie_id, now)
        })
        .await;
        return Ok(());
    };
    if cancel.is_cancelled() {
        return Ok(());
    }
    let client = match session.client() {
        Ok(client) => client,
        Err(_) => return Ok(()),
    };
    let scrape = tokio::select! {
        _ = cancel.cancelled() => return Ok(()),
        result = client.scrape_movie(tmdb_id) => result,
    };
    let scrape = match scrape {
        Ok(scrape) => {
            session.record_success();
            scrape
        }
        Err(error) => {
            if matches!(error, TmdbError::NotFound) {
                let db_mark = Arc::clone(db);
                let _ = tokio::task::spawn_blocking(move || {
                    db_mark.mark_movie_completion_attempt(movie_id, now)
                })
                .await;
            } else {
                session.handle_error(&error);
            }
            return Ok(());
        }
    };
    let db_dup = Arc::clone(db);
    let existing = tokio::task::spawn_blocking(move || db_dup.find_movie_id_by_tmdb(tmdb_id))
        .await
        .map_err(|error| LibraryError::TaskFailed(error.to_string()))?
        .map_err(LibraryError::Storage)?;
    let target_id = if let Some(existing_id) = existing {
        if existing_id != movie_id {
            let db_merge = Arc::clone(db);
            tokio::task::spawn_blocking(move || {
                db_merge.merge_movie_duplicate(movie_id, existing_id)
            })
            .await
            .map_err(|error| LibraryError::TaskFailed(error.to_string()))?
            .map_err(LibraryError::Storage)?;
            existing_id
        } else {
            movie_id
        }
    } else {
        movie_id
    };
    let db_enrich = Arc::clone(db);
    tokio::task::spawn_blocking(move || db_enrich.enrich_movie_from_scrape(target_id, &scrape))
        .await
        .map_err(|error| LibraryError::TaskFailed(error.to_string()))?
        .map_err(LibraryError::Storage)?;
    Ok(())
}

async fn complete_show_item(
    db: &Arc<VeloxDatabase>,
    session: &TmdbSession,
    cancel: &CancellationToken,
    show_id: u64,
    now: i64,
) -> Result<(), LibraryError> {
    let db_load = Arc::clone(db);
    let Some(show) = tokio::task::spawn_blocking(move || db_load.get_show(show_id))
        .await
        .map_err(|error| LibraryError::TaskFailed(error.to_string()))?
        .map_err(LibraryError::Storage)?
    else {
        return Ok(());
    };
    let tmdb_id = if let Some(id) = show.tmdb_id {
        Some(id)
    } else {
        let query = MatchQuery {
            kind: MatchKind::Show,
            titles: vec![show.title.clone()],
            year: show.year,
            ids: ExternalIds {
                tmdb: None,
                imdb: show.imdb_id.clone(),
                tvdb: None,
            },
            seasons: Vec::new(),
            season_max_episodes: Vec::new(),
            max_running_number: None,
            runtime_ms: None,
        };
        match session.match_query(&query).await {
            Ok(MatchDecision::Accept(candidate)) => Some(candidate.tmdb_id),
            _ => None,
        }
    };
    let Some(tmdb_id) = tmdb_id else {
        let db_mark = Arc::clone(db);
        let _ =
            tokio::task::spawn_blocking(move || db_mark.mark_show_completion_attempt(show_id, now))
                .await;
        return Ok(());
    };
    if cancel.is_cancelled() {
        return Ok(());
    }
    let db_dup = Arc::clone(db);
    let existing = tokio::task::spawn_blocking(move || db_dup.find_show_id_by_tmdb(tmdb_id))
        .await
        .map_err(|error| LibraryError::TaskFailed(error.to_string()))?
        .map_err(LibraryError::Storage)?;
    let target_id = if let Some(existing_id) = existing {
        if existing_id != show_id {
            let db_merge = Arc::clone(db);
            tokio::task::spawn_blocking(move || {
                db_merge.merge_show_duplicate(show_id, existing_id)
            })
            .await
            .map_err(|error| LibraryError::TaskFailed(error.to_string()))?
            .map_err(LibraryError::Storage)?;
            existing_id
        } else {
            show_id
        }
    } else {
        show_id
    };
    let show_data = match session.library_show(tmdb_id).await {
        Ok(data) => data,
        Err(error) => {
            if matches!(error, TmdbError::NotFound) {
                let db_mark = Arc::clone(db);
                let _ = tokio::task::spawn_blocking(move || {
                    db_mark.mark_show_completion_attempt(target_id, now)
                })
                .await;
            }
            return Ok(());
        }
    };
    let db_enrich = Arc::clone(db);
    let scrape = show_data.scrape.clone();
    tokio::task::spawn_blocking(move || db_enrich.enrich_show_from_scrape(target_id, &scrape))
        .await
        .map_err(|error| LibraryError::TaskFailed(error.to_string()))?
        .map_err(LibraryError::Storage)?;
    let db_seasons = Arc::clone(db);
    let seasons =
        tokio::task::spawn_blocking(move || db_seasons.list_show_linked_seasons(target_id))
            .await
            .map_err(|error| LibraryError::TaskFailed(error.to_string()))?
            .map_err(LibraryError::Storage)?;
    for season_number in seasons {
        if cancel.is_cancelled() || session.status() != TmdbStatus::Ok {
            return Ok(());
        }
        let Ok(season_data) = session
            .library_season_for(tmdb_id, season_number, &[])
            .await
        else {
            if session.status() != TmdbStatus::Ok {
                break;
            }
            continue;
        };
        let db_season = Arc::clone(db);
        let season_scrape = season_data.season.clone();
        let episodes: Vec<(u32, velox_model::library::EpisodeScrape)> = season_data
            .episodes
            .iter()
            .map(|item| (season_number, item.scrape.clone()))
            .collect();
        tokio::task::spawn_blocking(move || {
            let episode_scrapes: Vec<velox_model::library::EpisodeScrape> =
                episodes.into_iter().map(|(_, scrape)| scrape).collect();
            db_season.enrich_season_bundle_from_scrapes(target_id, &season_scrape, &episode_scrapes)
        })
        .await
        .map_err(|error| LibraryError::TaskFailed(error.to_string()))?
        .map_err(LibraryError::Storage)?;
    }
    if cancel.is_cancelled() || session.status() != TmdbStatus::Ok {
        return Ok(());
    }
    let db_check = Arc::clone(db);
    let incomplete =
        tokio::task::spawn_blocking(move || db_check.show_has_incomplete_episodes(target_id))
            .await
            .map_err(|error| LibraryError::TaskFailed(error.to_string()))?
            .map_err(LibraryError::Storage)?;
    let db_finish = Arc::clone(db);
    if incomplete {
        tokio::task::spawn_blocking(move || db_finish.mark_show_completion_attempt(target_id, now))
            .await
            .map_err(|error| LibraryError::TaskFailed(error.to_string()))?
            .map_err(LibraryError::Storage)?;
    } else {
        tokio::task::spawn_blocking(move || db_finish.clear_show_completion(target_id))
            .await
            .map_err(|error| LibraryError::TaskFailed(error.to_string()))?
            .map_err(LibraryError::Storage)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use velox_model::library::SourceInput;
    use velox_test_support::{FakeFolder, FakeFs};

    #[test]
    fn chunk_folders_splits_at_parent_change_after_200_and_forces_at_400() {
        let mut folders = HashSet::new();
        for index in 0..400 {
            folders.insert(format!("Top/Show{index:03}/Season 1"));
        }
        let chunks = chunk_folders(folders);
        assert!(
            chunks.iter().all(|chunk| chunk.len() <= 200),
            "expected parent-boundary chunks: {:?}",
            chunks.iter().map(Vec::len).collect::<Vec<_>>()
        );
        assert!(chunks.len() >= 2);

        let mut same_parent = HashSet::new();
        for index in 0..405 {
            same_parent.insert(format!("Top/Same/S{index:03}"));
        }
        let chunks = chunk_folders(same_parent);
        assert!(chunks.iter().all(|chunk| chunk.len() <= 400));
        assert_eq!(chunks.len(), 2);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_result_is_not_published_while_its_job_can_still_be_joined() {
        let db = Arc::new(VeloxDatabase::open(":memory:").unwrap());
        let source = db
            .create_source(&SourceInput {
                kind: SourceKind::Local,
                name: "test".into(),
                address: "/fictional/library".into(),
                options: String::new(),
                credential_ref: None,
            })
            .unwrap()
            .id;
        let fs = Arc::new(FakeFs::new());
        let mut root = FakeFolder::new(Vec::new());
        // Long enough to take hold of the job table before the scan ends.
        root.list_delay = Duration::from_millis(200);
        fs.set_folder_config("", root);
        let pipeline = LibraryPipeline::new(db, LibraryOptions::default());
        let running = {
            let pipeline = Arc::clone(&pipeline);
            tokio::spawn(async move {
                pipeline
                    .run(source, fs, "", CancellationToken::new(), |_| {})
                    .await
            })
        };
        let job = loop {
            let job = pipeline.state.lock().unwrap().jobs.values().next().cloned();
            if let Some(job) = job {
                break job;
            }
            tokio::time::sleep(Duration::from_millis(1)).await;
        };
        {
            // While the table is held, the job cannot be taken out of it.
            let _table = pipeline.state.lock().unwrap();
            let deadline = Instant::now() + Duration::from_secs(1);
            while Instant::now() < deadline {
                assert!(
                    !job.is_finished(),
                    "the result was published with the job still joinable"
                );
                std::thread::sleep(Duration::from_millis(5));
            }
        }
        running.await.unwrap().unwrap();
        assert!(pipeline.state.lock().unwrap().jobs.is_empty());
    }
}
