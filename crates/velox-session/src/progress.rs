//! Resume progress storage contract and the non-blocking background writer.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

/// One progress sample for a media item.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProgressSample {
    pub file_id: u64,
    pub position_ms: u64,
    pub duration_ms: Option<u64>,
    /// True when playback reached the ended state.
    pub completed: bool,
}

/// Persistence contract for resume positions.
///
/// Implementations must be thread-safe. `save` is called from the session's
/// background progress thread and may block on disk I/O; `resume_position` is
/// called from the thread opening a file.
pub trait ProgressStore: Send + Sync {
    /// Returns the saved resume position in milliseconds for `file_id`, or
    /// `None` when nothing is saved or the item was completed.
    fn resume_position(&self, file_id: u64) -> Option<u64>;
    /// Persists one sample. Errors are logged by the caller and never stop
    /// playback.
    fn save(&self, sample: &ProgressSample) -> Result<(), String>;
}

/// In-memory progress store used until the database-backed store is wired in.
#[derive(Debug, Default)]
pub struct InMemoryProgressStore {
    entries: Mutex<HashMap<u64, ProgressSample>>,
}

impl InMemoryProgressStore {
    /// Creates an empty store.
    pub fn new() -> Self {
        Self::default()
    }

    /// Returns a snapshot of all saved samples.
    pub fn samples(&self) -> HashMap<u64, ProgressSample> {
        self.entries
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }
}

impl ProgressStore for InMemoryProgressStore {
    fn resume_position(&self, file_id: u64) -> Option<u64> {
        self.entries
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get(&file_id)
            .filter(|sample| !sample.completed)
            .map(|sample| sample.position_ms)
    }

    fn save(&self, sample: &ProgressSample) -> Result<(), String> {
        self.entries
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(sample.file_id, sample.clone());
        Ok(())
    }
}

struct QueueState {
    pending: HashMap<u64, (u64, ProgressSample)>,
    /// Samples submitted but not yet written to the store, keyed by file.
    unwritten: HashMap<u64, (u64, ProgressSample)>,
    done_seq: u64,
    stop: bool,
    working: bool,
}

/// Dedicated background writer that coalesces samples per file.
pub(crate) struct ProgressWriter {
    store: Arc<dyn ProgressStore>,
    next_seq: AtomicU64,
    queue: Mutex<QueueState>,
    condvar: Condvar,
    handle: Mutex<Option<JoinHandle<()>>>,
    finished: AtomicBool,
    #[cfg(test)]
    submit_hook: Mutex<Option<Box<dyn FnOnce() + Send>>>,
}

impl ProgressWriter {
    pub(crate) fn new(store: Arc<dyn ProgressStore>) -> Arc<Self> {
        let writer = Arc::new(Self {
            store,
            next_seq: AtomicU64::new(1),
            queue: Mutex::new(QueueState {
                pending: HashMap::new(),
                unwritten: HashMap::new(),
                done_seq: 0,
                stop: false,
                working: false,
            }),
            condvar: Condvar::new(),
            handle: Mutex::new(None),
            finished: AtomicBool::new(false),
            #[cfg(test)]
            submit_hook: Mutex::new(None),
        });
        let worker = Arc::clone(&writer);
        let handle = thread::Builder::new()
            .name("velox-progress".into())
            .spawn(move || worker.worker_loop())
            .ok();
        *writer
            .handle
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = handle;
        writer
    }

    /// Queues a sample. Only the newest sample for each file is kept.
    pub(crate) fn submit(&self, sample: ProgressSample) -> u64 {
        let mut queue = self
            .queue
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let seq = self.next_seq.fetch_add(1, Ordering::SeqCst);
        #[cfg(test)]
        {
            let hook = self
                .submit_hook
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .take();
            if let Some(hook) = hook {
                hook();
            }
        }
        queue
            .unwritten
            .insert(sample.file_id, (seq, sample.clone()));
        queue.pending.insert(sample.file_id, (seq, sample));
        self.condvar.notify_all();
        seq
    }

    #[cfg(test)]
    pub(crate) fn set_submit_hook(&self, hook: Option<Box<dyn FnOnce() + Send>>) {
        *self
            .submit_hook
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = hook;
    }

    /// Returns the newest sample for `file_id` that is still queued or in
    /// flight to the store. Samples are removed once written.
    pub(crate) fn unwritten_sample(&self, file_id: u64) -> Option<ProgressSample> {
        let queue = self
            .queue
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        queue
            .unwritten
            .get(&file_id)
            .map(|(_, sample)| sample.clone())
    }

    /// Waits until every sample submitted before this call has been handed to
    /// the store, or until `timeout` elapses.
    pub(crate) fn wait_until(&self, seq: u64, timeout: Duration) -> bool {
        let deadline = std::time::Instant::now() + timeout;
        let mut queue = self
            .queue
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        loop {
            if queue.done_seq >= seq {
                return true;
            }
            let now = std::time::Instant::now();
            if now >= deadline {
                return queue.done_seq >= seq;
            }
            let remaining = deadline.saturating_duration_since(now);
            let (guard, wait) = self
                .condvar
                .wait_timeout(queue, remaining)
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            queue = guard;
            if wait.timed_out() && queue.done_seq < seq {
                return false;
            }
        }
    }

    /// Returns the last submitted sequence number.
    pub(crate) fn latest_seq(&self) -> u64 {
        self.next_seq.load(Ordering::SeqCst).saturating_sub(1)
    }

    /// Stops accepting work after draining pending samples, waiting at most
    /// `timeout` for the final write.
    pub(crate) fn shutdown(&self, timeout: Duration) {
        let seq = self.latest_seq();
        let drained = self.wait_until(seq, timeout);
        {
            let mut queue = self
                .queue
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            queue.stop = true;
            self.condvar.notify_all();
        }
        if let Some(handle) = self
            .handle
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take()
        {
            if drained {
                let _ = handle.join();
            } else {
                // The store is still blocking in save(); stop waiting so the
                // caller's two-second close budget is respected.
                drop(handle);
            }
        }
        self.finished.store(true, Ordering::SeqCst);
    }

    fn worker_loop(self: Arc<Self>) {
        loop {
            let batch: Vec<(u64, ProgressSample)> = {
                let mut queue = self
                    .queue
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                while queue.pending.is_empty() && !queue.stop {
                    queue.working = false;
                    self.condvar.notify_all();
                    queue = self
                        .condvar
                        .wait(queue)
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                }
                if queue.pending.is_empty() && queue.stop {
                    queue.working = false;
                    self.condvar.notify_all();
                    return;
                }
                queue.working = true;
                queue
                    .pending
                    .drain()
                    .map(|(_, (seq, sample))| (seq, sample))
                    .collect()
            };
            let mut batch_max = 0u64;
            for (seq, sample) in batch {
                batch_max = batch_max.max(seq);
                let file_id = sample.file_id;
                if let Err(error) = self.store.save(&sample) {
                    tracing::warn!(
                        file_id,
                        %error,
                        "progress save failed"
                    );
                }
                let mut queue = self
                    .queue
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                if queue
                    .unwritten
                    .get(&file_id)
                    .is_some_and(|(current_seq, _)| *current_seq == seq)
                {
                    queue.unwritten.remove(&file_id);
                }
            }
            {
                let mut queue = self
                    .queue
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                queue.done_seq = queue.done_seq.max(batch_max);
                queue.working = false;
                self.condvar.notify_all();
            }
        }
    }
}

impl Drop for ProgressWriter {
    fn drop(&mut self) {
        if !self.finished.load(Ordering::SeqCst) {
            self.shutdown(Duration::from_secs(2));
        }
    }
}
