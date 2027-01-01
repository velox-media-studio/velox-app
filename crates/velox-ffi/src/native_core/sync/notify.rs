//! Calls the sync listener, one call at a time on a thread of its own.
//!
//! Nothing is watched and no thread runs until a listener is set, so an app
//! that never syncs pays nothing for it.

use std::collections::BTreeSet;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use velox_storage::{SyncChange, VeloxDatabase};

use super::FfiSyncListener;

/// How often positions saved while playing are announced at most.
const ROUTINE_INTERVAL: Duration = Duration::from_secs(60);

#[derive(Default)]
struct Queue {
    listener: Option<Arc<dyn FfiSyncListener>>,
    running: bool,
    stop: bool,
    /// Announce waiting changes at once.
    pending: bool,
    /// A position saved while playing waits for its turn.
    later: Option<Instant>,
    announced_at: Option<Instant>,
    settings: BTreeSet<String>,
    /// Compare the credentials with those last seen.
    credentials: bool,
    /// Only take note of the credentials, for a listener just set.
    baseline: bool,
    interval: Duration,
}

impl Queue {
    fn changed(&mut self, change: SyncChange, now: Instant) {
        match change {
            SyncChange::Queued { urgent: true } => {
                self.pending = true;
                self.later = None;
                // A source added or edited here is among the urgent ones.
                self.credentials = true;
            }
            SyncChange::Queued { urgent: false } => {
                if !self.pending && self.later.is_none() {
                    let interval = self.interval;
                    self.later = Some(self.announced_at.map_or(now, |at| (at + interval).max(now)));
                }
            }
            SyncChange::Flush => {
                if self.later.take().is_some() {
                    self.pending = true;
                }
            }
        }
    }

    fn due(&self, now: Instant) -> bool {
        self.baseline
            || self.pending
            || self.credentials
            || !self.settings.is_empty()
            || self.later.is_some_and(|at| at <= now)
    }
}

#[derive(Default)]
struct Shared {
    queue: Mutex<Queue>,
    wake: Condvar,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, Queue> {
        self.queue.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn update(&self, work: impl FnOnce(&mut Queue)) {
        let mut queue = self.lock();
        if queue.listener.is_some() {
            work(&mut queue);
            self.wake.notify_one();
        }
    }
}

pub(crate) struct SyncHub {
    db: Arc<VeloxDatabase>,
    shared: Arc<Shared>,
}

impl SyncHub {
    pub(crate) fn new(db: Arc<VeloxDatabase>) -> Self {
        let shared = Arc::new(Shared::default());
        shared.lock().interval = ROUTINE_INTERVAL;
        Self { db, shared }
    }

    pub(super) fn set_listener(&self, listener: Option<Box<dyn FfiSyncListener>>) {
        let listener: Option<Arc<dyn FfiSyncListener>> = listener.map(Arc::from);
        let listening = listener.is_some();
        let replaced = {
            let mut queue = self.shared.lock();
            if queue.stop {
                return;
            }
            if listening && !queue.running {
                let (db, shared) = (Arc::clone(&self.db), Arc::clone(&self.shared));
                match thread::Builder::new()
                    .name("velox-core-sync".into())
                    .spawn(move || deliver(&db, &shared))
                {
                    Ok(_) => queue.running = true,
                    Err(error) => {
                        tracing::error!(%error, "could not start the sync notifier");
                        return;
                    }
                }
            }
            // Whatever waited before there was anyone to tell is announced.
            queue.baseline = listening;
            queue.pending = listening;
            queue.later = None;
            queue.settings.clear();
            queue.credentials = false;
            let replaced = std::mem::replace(&mut queue.listener, listener);
            self.shared.wake.notify_one();
            replaced
        };
        // Dropped without the lock, which its drop may want.
        drop(replaced);
        if listening {
            let shared = Arc::downgrade(&self.shared);
            self.db.set_sync_hook(Some(Arc::new(move |change| {
                if let Some(shared) = shared.upgrade() {
                    shared.update(|queue| queue.changed(change, Instant::now()));
                }
            })));
        } else {
            self.db.set_sync_hook(None);
        }
    }

    pub(super) fn is_listening(&self) -> bool {
        self.shared.lock().listener.is_some()
    }

    pub(super) fn announce(&self) {
        self.shared.update(|queue| {
            queue.pending = true;
            queue.later = None;
        });
    }

    pub(super) fn settings_changed(&self, names: Vec<String>) {
        self.shared.update(|queue| queue.settings.extend(names));
    }

    pub(super) fn credentials_may_have_changed(&self) {
        self.shared.update(|queue| queue.credentials = true);
    }

    /// Stops delivery without waiting, so it is safe inside a callback.
    pub(crate) fn stop(&self) {
        self.db.set_sync_hook(None);
        let listener = {
            let mut queue = self.shared.lock();
            queue.stop = true;
            self.shared.wake.notify_all();
            queue.listener.take()
        };
        drop(listener);
    }

    #[cfg(test)]
    pub(crate) fn set_routine_interval(&self, interval: Duration) {
        self.shared.lock().interval = interval;
    }
}

struct Due {
    listener: Arc<dyn FfiSyncListener>,
    pending: bool,
    settings: Vec<String>,
    credentials: bool,
    baseline: bool,
}

fn next(shared: &Shared) -> Option<Due> {
    let mut queue = shared.lock();
    loop {
        if queue.stop {
            return None;
        }
        let now = Instant::now();
        if let Some(listener) = queue.listener.clone().filter(|_| queue.due(now)) {
            let pending = queue.pending || queue.later.is_some_and(|at| at <= now);
            if pending {
                queue.pending = false;
                queue.later = None;
                queue.announced_at = Some(now);
            }
            return Some(Due {
                listener,
                pending,
                settings: std::mem::take(&mut queue.settings).into_iter().collect(),
                credentials: std::mem::take(&mut queue.credentials),
                baseline: std::mem::take(&mut queue.baseline),
            });
        }
        queue = match queue.later {
            Some(at) => {
                shared
                    .wake
                    .wait_timeout(queue, at.saturating_duration_since(now))
                    .unwrap_or_else(PoisonError::into_inner)
                    .0
            }
            None => shared
                .wake
                .wait(queue)
                .unwrap_or_else(PoisonError::into_inner),
        };
    }
}

/// What the credentials come to; a password that changes gets a new reference.
fn fingerprint(db: &VeloxDatabase) -> Option<Vec<(String, Option<String>)>> {
    let credentials = db.sync_credentials().ok()?;
    Some(
        credentials
            .into_iter()
            .map(|one| (one.uuid, one.credential_ref))
            .collect(),
    )
}

fn deliver(db: &VeloxDatabase, shared: &Shared) {
    let mut seen = None;
    while let Some(due) = next(shared) {
        let mut changed = false;
        if due.baseline {
            seen = fingerprint(db);
        } else if due.credentials {
            let now = fingerprint(db);
            changed = now.is_some() && now != seen;
            if changed {
                seen = now;
            }
        }
        let listener = due.listener;
        let result = catch_unwind(AssertUnwindSafe(|| {
            if !due.settings.is_empty() {
                listener.on_settings_changed(due.settings);
            }
            if changed {
                listener.on_credentials_changed();
            }
            if due.pending {
                listener.on_pending_changes();
            }
        }));
        if result.is_err() {
            tracing::error!("sync listener panicked");
        }
    }
}
