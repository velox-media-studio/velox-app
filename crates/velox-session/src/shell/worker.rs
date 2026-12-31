//! The bounded pool that runs background work: one `JobDone` per job.

use super::Handle;
use crate::core::types::{EndEvidence, Input, JobId, JobResult, Prepared, Route, Work};
use std::collections::HashMap;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, Weak};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use tokio_util::sync::CancellationToken;
use velox_player::{OpenErrorCategory, OpenErrorInfo};

const WORKERS: usize = 4;

pub(crate) struct JobMsg {
    pub job: JobId,
    pub work: Work<Handle>,
}

pub(crate) struct WorkerPool {
    tx: Mutex<Option<std::sync::mpsc::Sender<JobMsg>>>,
    jobs: Arc<Mutex<HashMap<JobId, CancellationToken>>>,
    stop: Arc<AtomicBool>,
    done: Arc<(Mutex<usize>, Condvar)>,
    handles: Mutex<Vec<JoinHandle<()>>>,
    total: usize,
}

impl WorkerPool {
    pub(crate) fn spawn(inner: &Arc<super::Inner>) -> Self {
        let (tx, rx) = std::sync::mpsc::channel::<JobMsg>();
        let jobs = Arc::new(Mutex::new(HashMap::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let done = Arc::new((Mutex::new(0usize), Condvar::new()));
        let rx = Arc::new(Mutex::new(rx));
        let mut handles = Vec::new();
        for index in 0..WORKERS {
            let rx = Arc::clone(&rx);
            let jobs = Arc::clone(&jobs);
            let stop = Arc::clone(&stop);
            let done = Arc::clone(&done);
            let weak = Arc::downgrade(inner);
            let handle = thread::Builder::new()
                .name(format!("velox-work-{index}"))
                .spawn(move || worker_loop(weak, rx, jobs, stop, done))
                .ok();
            if let Some(handle) = handle {
                handles.push(handle);
            }
        }
        Self {
            tx: Mutex::new(Some(tx)),
            jobs,
            stop,
            done,
            handles: Mutex::new(handles),
            total: WORKERS,
        }
    }

    pub(crate) fn start(&self, job: JobId, work: Work<Handle>) {
        let token = CancellationToken::new();
        self.jobs
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(job, token);
        let sender = self
            .tx
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        if let Some(sender) = sender {
            if sender.send(JobMsg { job, work }).is_err() {
                self.jobs
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .remove(&job);
            }
        }
    }

    pub(crate) fn abandon(&self, job: JobId) -> bool {
        let token = self
            .jobs
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .remove(&job);
        match token {
            Some(token) => {
                token.cancel();
                true
            }
            None => false,
        }
    }

    pub(crate) fn cancel_all(&self) {
        for token in self
            .jobs
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .values()
        {
            token.cancel();
        }
    }

    pub(crate) fn abandon_all(&self) -> Vec<JobId> {
        let mut jobs = self
            .jobs
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let abandoned: Vec<JobId> = jobs.keys().copied().collect();
        for token in jobs.values() {
            token.cancel();
        }
        jobs.clear();
        abandoned
    }

    pub(crate) fn stop_and_join(&self, timeout: Duration) {
        self.cancel_all();
        self.stop.store(true, Ordering::SeqCst);
        self.tx
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take();
        let (lock, cv) = &*self.done;
        let deadline = Instant::now() + timeout;
        let mut done = lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        while *done < self.total {
            let now = Instant::now();
            if now >= deadline {
                break;
            }
            let (guard, _) = cv
                .wait_timeout(done, deadline - now)
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            done = guard;
        }
        let finished = *done;
        drop(done);
        if finished == self.total {
            let handles = std::mem::take(
                &mut *self
                    .handles
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner()),
            );
            for handle in handles {
                let _ = handle.join();
            }
        }
    }
}

fn worker_loop(
    weak: Weak<super::Inner>,
    rx: Arc<Mutex<std::sync::mpsc::Receiver<JobMsg>>>,
    jobs: Arc<Mutex<HashMap<JobId, CancellationToken>>>,
    stop: Arc<AtomicBool>,
    done: Arc<(Mutex<usize>, Condvar)>,
) {
    loop {
        let message = {
            let receiver = rx.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
            receiver.recv()
        };
        let Ok(message) = message else {
            break;
        };
        if stop.load(Ordering::SeqCst) {
            // A forced stop after the close timeout: drop the work.
            if let Some(inner) = weak.upgrade() {
                inner.cleanup_work(message.work);
            }
            jobs.lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .remove(&message.job);
            continue;
        }
        let Some(inner) = weak.upgrade() else {
            break;
        };
        let Some(token) = jobs
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get(&message.job)
            .cloned()
        else {
            inner.cleanup_work(message.work);
            continue;
        };
        let kind = kind_of(&message.work);
        let result = if token.is_cancelled() {
            inner.cleanup_work(message.work);
            JobResult::Cancelled
        } else {
            match catch_unwind(AssertUnwindSafe(|| {
                inner.execute_work(message.work, &token)
            })) {
                Ok(result) => result,
                Err(payload) => {
                    let message = payload
                        .downcast_ref::<String>()
                        .cloned()
                        .or_else(|| payload.downcast_ref::<&str>().map(|text| text.to_string()))
                        .unwrap_or_else(|| "unknown panic".into());
                    tracing::error!(%message, "background work panicked");
                    fallback(kind)
                }
            }
        };
        let current = jobs
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .remove(&message.job)
            .is_some();
        if !current {
            inner.discard_result(result);
            continue;
        }
        let prepared_registration = match &result {
            JobResult::Prepared(Prepared {
                route: Route::Proxy(id),
                ..
            }) => Some(*id),
            _ => None,
        };
        inner.feed_input(Input::JobDone {
            job: message.job,
            result,
        });
        if let Some(registration) = prepared_registration {
            let pending = inner
                .resources
                .pending_health
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .remove(&registration);
            if let Some((rx, cancel)) = pending {
                inner.spawn_health_task(registration, rx, cancel);
            }
        }
    }
    let (lock, cv) = &*done;
    let mut count = lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    *count += 1;
    cv.notify_all();
}

#[derive(Clone, Copy)]
enum WorkKind {
    Resolve,
    Prepare,
    CheckEnd,
    Measure,
    Probe,
    Scan,
    List,
    Download,
    PrepareSubtitle,
}

fn kind_of(work: &Work<Handle>) -> WorkKind {
    match work {
        Work::Resolve { .. } => WorkKind::Resolve,
        Work::Prepare { .. } => WorkKind::Prepare,
        Work::CheckEnd { .. } => WorkKind::CheckEnd,
        Work::MeasureFile { .. } => WorkKind::Measure,
        Work::ProbeProxy { .. } => WorkKind::Probe,
        Work::ScanLocalSubtitles { .. } => WorkKind::Scan,
        Work::ListCompanions { .. } => WorkKind::List,
        Work::DownloadCompanion { .. } => WorkKind::Download,
        Work::PrepareSubtitle { .. } => WorkKind::PrepareSubtitle,
    }
}

fn fallback(kind: WorkKind) -> JobResult {
    match kind {
        WorkKind::CheckEnd => JobResult::End(EndEvidence {
            healthy: false,
            delivered_to_end: false,
        }),
        WorkKind::Measure => JobResult::Measured(None),
        WorkKind::Probe => JobResult::Probed { rebound: false },
        _ => JobResult::Failed(OpenErrorInfo {
            category: OpenErrorCategory::Interrupted,
            message: "background work stopped".into(),
        }),
    }
}
