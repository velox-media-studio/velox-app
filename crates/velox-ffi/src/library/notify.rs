//! Revision notification coalescing on one fixed thread.

use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crate::library::FfiLibraryListener;

const MIN_INTERVAL: Duration = Duration::from_millis(300);

struct Queue {
    pending: Option<u64>,
    dirty: bool,
    stop: bool,
    last_sent: Instant,
}

struct Shared {
    listener: Arc<dyn FfiLibraryListener>,
    queue: Mutex<Queue>,
    wake: Condvar,
}

/// Coalesces rapid revision changes into at most one callback per 300 ms and
/// always delivers the final revision.
pub(crate) struct LibraryNotifier {
    shared: Arc<Shared>,
    handle: Mutex<Option<JoinHandle<()>>>,
}

impl LibraryNotifier {
    pub(crate) fn spawn(listener: Box<dyn FfiLibraryListener>) -> Arc<Self> {
        let shared = Arc::new(Shared {
            listener: Arc::from(listener),
            queue: Mutex::new(Queue {
                pending: None,
                dirty: false,
                stop: false,
                // Allow the first notification immediately.
                last_sent: Instant::now() - MIN_INTERVAL,
            }),
            wake: Condvar::new(),
        });
        let worker = Arc::clone(&shared);
        let handle = thread::Builder::new()
            .name("velox-library-notify".into())
            .spawn(move || worker_loop(worker))
            .ok();
        Arc::new(Self {
            shared,
            handle: Mutex::new(handle),
        })
    }

    pub(crate) fn notify(&self, revision: u64) {
        let mut queue = self
            .shared
            .queue
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        queue.pending = Some(
            queue
                .pending
                .map_or(revision, |pending| pending.max(revision)),
        );
        queue.dirty = true;
        self.shared.wake.notify_one();
    }

    pub(crate) fn shutdown(&self) {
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
                // Dropping the join handle detaches the worker; this happens
                // when the last FfiLibrary reference is released inside the
                // listener callback itself.
                drop(handle);
            } else {
                let _ = handle.join();
            }
        }
    }
}

impl Drop for LibraryNotifier {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn worker_loop(shared: Arc<Shared>) {
    loop {
        let revision = {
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
                    let revision = queue.pending.take().unwrap_or(0);
                    queue.dirty = false;
                    break revision;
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
                let revision = queue.pending.take().unwrap_or(0);
                queue.dirty = false;
                queue.last_sent = now;
                break revision;
            }
        };
        let listener = Arc::clone(&shared.listener);
        if let Err(payload) = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            listener.on_library_changed(revision);
        })) {
            let message = crate::panic_message(payload);
            tracing::error!(%message, "native library listener panicked");
        }
    }
}
