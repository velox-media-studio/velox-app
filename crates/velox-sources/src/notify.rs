use std::collections::BTreeMap;
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crate::manager::SourceStatusInfo;

/// Receives coalesced source status changes on a dedicated thread.
pub trait SourceStatusListener: Send + Sync {
    fn on_source_status(&self, status: SourceStatusInfo);
}

const MIN_INTERVAL: Duration = Duration::from_millis(100);

struct Queue {
    pending: BTreeMap<u64, SourceStatusInfo>,
    dirty: bool,
    stop: bool,
    last_sent: Instant,
}

struct Shared {
    listener: Arc<dyn SourceStatusListener>,
    queue: Mutex<Queue>,
    wake: Condvar,
}

/// Serializes status callbacks on one thread, coalescing rapid changes per
/// source and always delivering the final state without holding internal
/// locks during the callback.
pub struct StatusNotifier {
    shared: Arc<Shared>,
    handle: Mutex<Option<JoinHandle<()>>>,
}

impl StatusNotifier {
    pub fn spawn(listener: Arc<dyn SourceStatusListener>) -> Arc<Self> {
        let shared = Arc::new(Shared {
            listener,
            queue: Mutex::new(Queue {
                pending: BTreeMap::new(),
                dirty: false,
                stop: false,
                last_sent: Instant::now() - MIN_INTERVAL,
            }),
            wake: Condvar::new(),
        });
        let worker = Arc::clone(&shared);
        let handle = thread::Builder::new()
            .name("velox-source-status".into())
            .spawn(move || worker_loop(worker))
            .ok();
        Arc::new(Self {
            shared,
            handle: Mutex::new(handle),
        })
    }

    pub fn notify(&self, status: SourceStatusInfo) {
        let mut queue = self
            .shared
            .queue
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        queue.pending.insert(status.source_id, status);
        queue.dirty = true;
        self.shared.wake.notify_one();
    }

    pub fn shutdown(&self) {
        {
            let mut queue = self
                .shared
                .queue
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            queue.stop = true;
            self.shared.wake.notify_all();
        }
        let current = thread::current().id();
        let handle = self
            .handle
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take();
        if let Some(handle) = handle {
            if handle.thread().id() == current {
                drop(handle);
            } else {
                let _ = handle.join();
            }
        }
    }
}

impl Drop for StatusNotifier {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn worker_loop(shared: Arc<Shared>) {
    loop {
        let batch = {
            let mut queue = shared
                .queue
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            loop {
                if queue.stop && !queue.dirty {
                    return;
                }
                if !queue.dirty {
                    queue = shared
                        .wake
                        .wait(queue)
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    continue;
                }
                if queue.stop {
                    let batch = std::mem::take(&mut queue.pending);
                    queue.dirty = false;
                    break batch;
                }
                let now = Instant::now();
                let ready_at = queue.last_sent + MIN_INTERVAL;
                if now < ready_at {
                    let wait = ready_at.duration_since(now);
                    let (guard, _) = shared
                        .wake
                        .wait_timeout(queue, wait)
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    queue = guard;
                    continue;
                }
                let batch = std::mem::take(&mut queue.pending);
                queue.dirty = false;
                queue.last_sent = now;
                break batch;
            }
        };
        for status in batch.into_values() {
            let listener = Arc::clone(&shared.listener);
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                listener.on_source_status(status);
            }));
        }
    }
}
