use crate::progress::ProgressSink;
use crate::scan_source;
use crate::types::{
    normalize_scope, ScanError, ScanOptions, ScanOutcome, ScanProgress, ScanReport, ScanStage,
};
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;
use velox_protocol::FileSystem;
use velox_storage::VeloxDatabase;

struct Job {
    id: u64,
    source_id: u64,
    scope: String,
    fs: Arc<dyn FileSystem>,
    options: ScanOptions,
    cancel: CancellationToken,
    result: Mutex<Option<Result<Arc<ScanReport>, ScanError>>>,
    done: watch::Sender<bool>,
    waiters: Mutex<HashMap<u64, Arc<ProgressSink>>>,
    next_waiter: AtomicU64,
    runtime: tokio::runtime::Handle,
}

impl Job {
    fn broadcast(&self, progress: &ScanProgress) {
        let subscribers: Vec<Arc<ProgressSink>> = match self.waiters.lock() {
            Ok(guard) => guard.values().cloned().collect(),
            Err(poisoned) => poisoned.into_inner().values().cloned().collect(),
        };
        for sink in subscribers {
            sink.publish(progress.clone());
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

    fn remove_waiter(&self, waiter_id: u64) -> usize {
        match self.waiters.lock() {
            Ok(mut guard) => {
                guard.remove(&waiter_id);
                guard.len()
            }
            Err(poisoned) => {
                let mut guard = poisoned.into_inner();
                guard.remove(&waiter_id);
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
            let _ = sink.wait_last_async(Duration::from_millis(50)).await;
        }
    }
}

struct CoordState {
    next_job_id: u64,
    jobs: HashMap<u64, Arc<Job>>,
    pending: VecDeque<u64>,
    active_sources: HashMap<u64, u64>,
    global_active: usize,
}

/// Coordinates scans across sources and scopes.
///
/// At most one scan runs per source and at most two sources scan at the same
/// time. Identical scope requests join the same request; a smaller folder
/// request joins only a queued whole-source scan, never a running one.
pub struct ScanCoordinator {
    db: Arc<VeloxDatabase>,
    state: Mutex<CoordState>,
}

struct WaiterGuard {
    coordinator: Arc<ScanCoordinator>,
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
        self.coordinator.pump();
    }
}

fn cancelled_report() -> ScanReport {
    ScanReport {
        elapsed: Duration::ZERO,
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
        outcome: ScanOutcome::Cancelled,
        failure: None,
        empty_scan_skipped: false,
        attachments_changed: false,
    }
}

impl ScanCoordinator {
    /// Creates a coordinator sharing a library database.
    pub fn new(db: Arc<VeloxDatabase>) -> Self {
        Self {
            db,
            state: Mutex::new(CoordState {
                next_job_id: 1,
                jobs: HashMap::new(),
                pending: VecDeque::new(),
                active_sources: HashMap::new(),
                global_active: 0,
            }),
        }
    }

    /// Requests a scan for `source_id` and `scope`.
    ///
    /// Concurrent requests with the same scope share one scan and receive the
    /// same report while each keeps its own progress callback and
    /// cancellation. A smaller scope joins a queued whole-source scan, but not
    /// a running one.
    pub async fn request(
        self: &Arc<Self>,
        fs: Arc<dyn FileSystem>,
        source_id: u64,
        scope: &str,
        options: ScanOptions,
        cancel: CancellationToken,
        progress: impl FnMut(ScanProgress) + Send + 'static,
    ) -> Result<Arc<ScanReport>, ScanError> {
        let scope = normalize_scope(scope)?;
        let sink = ProgressSink::new(Box::new(progress));
        let (job, waiter_id) = {
            let mut state = match self.state.lock() {
                Ok(guard) => guard,
                Err(poisoned) => poisoned.into_inner(),
            };
            let joinable = state.jobs.values().find_map(|job| {
                if job.source_id != source_id || job.cancel.is_cancelled() {
                    return None;
                }
                let running = state.active_sources.get(&source_id) == Some(&job.id);
                let same_scope = job.scope == scope;
                let pending_full = !running && job.scope.is_empty() && !scope.is_empty();
                if same_scope || pending_full {
                    Some(Arc::clone(job))
                } else {
                    None
                }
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
                    scope: scope.clone(),
                    fs,
                    options,
                    cancel: CancellationToken::new(),
                    result: Mutex::new(None),
                    done: watch::channel(false).0,
                    waiters: Mutex::new(HashMap::new()),
                    next_waiter: AtomicU64::new(1),
                    runtime: tokio::runtime::Handle::current(),
                });
                let waiter_id = job.add_waiter(Arc::clone(&sink));
                state.jobs.insert(id, Arc::clone(&job));
                state.pending.push_back(id);
                (job, waiter_id)
            }
        };
        self.pump();
        let mut guard = WaiterGuard {
            coordinator: Arc::clone(self),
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
            sink.publish(ScanProgress {
                stage: ScanStage::Cancelled,
                folders_scanned: 0,
                folders_pending: 0,
                video_files_found: 0,
                files_new: 0,
                files_changed: 0,
                current_folder: None,
            });
            return Ok(Arc::new(cancelled_report()));
        }
        let result = tokio::select! {
            _ = cancel.cancelled() => {
                job.remove_waiter(waiter_id);
                guard.disarm();
                if !job.has_waiters() && !job.is_finished() {
                    job.cancel.cancel();
                }
                self.pump();
                sink.publish(ScanProgress {
                    stage: ScanStage::Cancelled,
                    folders_scanned: 0,
                    folders_pending: 0,
                    video_files_found: 0,
                    files_new: 0,
                    files_changed: 0,
                    current_folder: None,
                });
                return Ok(Arc::new(cancelled_report()));
            }
            result = self.wait_job(Arc::clone(&job)) => result,
        };
        job.remove_waiter(waiter_id);
        guard.disarm();
        drop(sink);
        result
    }

    async fn wait_job(&self, job: Arc<Job>) -> Result<Arc<ScanReport>, ScanError> {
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
                return Err(ScanError::TaskFailed(
                    "scan job ended without result".to_string(),
                ));
            }
        }
    }

    fn pump(self: &Arc<Self>) {
        let mut starts: Vec<Arc<Job>> = Vec::new();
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
                let id = state.pending.remove(position).unwrap();
                let Some(job) = state.jobs.get(&id).cloned() else {
                    continue;
                };
                state.active_sources.insert(job.source_id, job.id);
                state.global_active += 1;
                starts.push(job);
            }
        }
        for job in starts {
            let coordinator = Arc::clone(self);
            let runtime = job.runtime.clone();
            runtime.spawn(async move {
                coordinator.run_job(job).await;
            });
        }
    }

    async fn run_job(self: Arc<Self>, job: Arc<Job>) {
        let job_for_progress = Arc::clone(&job);
        let fs = Arc::clone(&job.fs);
        let db = Arc::clone(&self.db);
        let source_id = job.source_id;
        let scope = job.scope.clone();
        let options = job.options.clone();
        let cancel = job.cancel.clone();
        let inner = tokio::spawn(async move {
            scan_source(fs, db, source_id, scope, options, cancel, move |progress| {
                job_for_progress.broadcast(&progress)
            })
            .await
        });
        let report = match inner.await {
            Ok(result) => result.map(Arc::new),
            Err(error) => Err(ScanError::TaskFailed(if error.is_panic() {
                "scan task panicked".to_string()
            } else {
                format!("scan task failed: {error}")
            })),
        };
        job.wait_progress().await;
        {
            let mut guard = match job.result.lock() {
                Ok(guard) => guard,
                Err(poisoned) => poisoned.into_inner(),
            };
            *guard = Some(report);
        }
        let _ = job.done.send(true);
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
        self.pump();
    }
}
