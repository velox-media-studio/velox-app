//! Delivers listener callbacks in order on one thread, with no lock held.

use std::collections::{BTreeMap, VecDeque};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread;
use std::time::{Duration, Instant};

use super::types::{FfiScanState, FfiSourceStatus};

/// Library revisions are coalesced to one callback per this interval.
const LIBRARY_INTERVAL: Duration = Duration::from_millis(300);
/// Scan progress of one source is reported at most this often.
pub(crate) const PROGRESS_INTERVAL: Duration = Duration::from_millis(250);

/// Changes reported by the core.
///
/// Calls arrive one at a time on a dedicated thread with no lock held, so a
/// callback may call back into the core. Do not wait synchronously for the
/// main thread inside a callback: hand the value over and return.
#[uniffi::export(callback_interface)]
pub trait FfiCoreListener: Send + Sync {
    /// The library database changed; reload what is on screen.
    fn on_library_changed(&self, revision: u64);
    /// A source's connection state changed.
    fn on_source_changed(&self, status: FfiSourceStatus);
    /// A scan moved on. The final state of every scan is always delivered.
    fn on_scan_changed(&self, state: FfiScanState);
}

#[derive(Default)]
struct ScanSlot {
    finals: VecDeque<FfiScanState>,
    progress: Option<FfiScanState>,
    last_progress: Option<Instant>,
}

#[derive(Default)]
struct Queue {
    library: Option<u64>,
    library_sent: Option<Instant>,
    sources: BTreeMap<u64, FfiSourceStatus>,
    scans: BTreeMap<u64, ScanSlot>,
    stop: bool,
}

enum Event {
    Library(u64),
    Source(FfiSourceStatus),
    Scan(FfiScanState),
}

#[derive(Default)]
struct Shared {
    queue: Mutex<Queue>,
    wake: Condvar,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, Queue> {
        self.queue
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

pub(crate) struct EventHub {
    shared: Arc<Shared>,
}

impl EventHub {
    pub(crate) fn spawn(listener: Box<dyn FfiCoreListener>) -> std::io::Result<Arc<Self>> {
        let shared = Arc::new(Shared::default());
        let worker = Arc::clone(&shared);
        thread::Builder::new()
            .name("velox-core-events".into())
            .spawn(move || deliver(&worker, listener.as_ref()))?;
        Ok(Arc::new(Self { shared }))
    }

    pub(crate) fn library_changed(&self, revision: u64) {
        let mut queue = self.shared.lock();
        queue.library = Some(queue.library.map_or(revision, |old| old.max(revision)));
        self.shared.wake.notify_one();
    }

    pub(crate) fn source_changed(&self, status: FfiSourceStatus) {
        self.shared.lock().sources.insert(status.source_id, status);
        self.shared.wake.notify_one();
    }

    pub(crate) fn scan_changed(&self, state: FfiScanState) {
        let mut queue = self.shared.lock();
        let slot = queue.scans.entry(state.source_id).or_default();
        if state.phase.is_final() {
            slot.progress = None;
            slot.finals.push_back(state);
        } else {
            slot.progress = Some(state);
        }
        self.shared.wake.notify_one();
    }

    /// Drops anything still queued for a removed source.
    pub(crate) fn forget(&self, source_id: u64) {
        let mut queue = self.shared.lock();
        queue.sources.remove(&source_id);
        queue.scans.remove(&source_id);
    }

    /// Stops delivery without waiting, so it is safe inside a callback. A
    /// callback already running finishes; no further one starts.
    pub(crate) fn stop(&self) {
        self.shared.lock().stop = true;
        self.shared.wake.notify_all();
    }
}

fn due(queue: &mut Queue, now: Instant) -> (Vec<Event>, Option<Instant>) {
    let mut events = Vec::new();
    let mut next: Option<Instant> = None;
    let mut later = |at: Instant| next = Some(next.map_or(at, |current| current.min(at)));
    events.extend(
        std::mem::take(&mut queue.sources)
            .into_values()
            .map(Event::Source),
    );
    for slot in queue.scans.values_mut() {
        events.extend(slot.finals.drain(..).map(Event::Scan));
        if slot.progress.is_none() {
            continue;
        }
        match slot.last_progress.map(|sent| sent + PROGRESS_INTERVAL) {
            Some(ready) if ready > now => later(ready),
            _ => {
                slot.last_progress = Some(now);
                events.extend(slot.progress.take().map(Event::Scan));
            }
        }
    }
    if queue.library.is_some() {
        match queue.library_sent.map(|sent| sent + LIBRARY_INTERVAL) {
            Some(ready) if ready > now => later(ready),
            _ => {
                queue.library_sent = Some(now);
                events.extend(queue.library.take().map(Event::Library));
            }
        }
    }
    (events, next)
}

fn deliver(shared: &Shared, listener: &dyn FfiCoreListener) {
    loop {
        let batch = {
            let mut queue = shared.lock();
            loop {
                if queue.stop {
                    return;
                }
                let now = Instant::now();
                let (events, next) = due(&mut queue, now);
                if !events.is_empty() {
                    break events;
                }
                queue = match next {
                    Some(at) => {
                        shared
                            .wake
                            .wait_timeout(queue, at.saturating_duration_since(now))
                            .unwrap_or_else(|poisoned| poisoned.into_inner())
                            .0
                    }
                    None => shared
                        .wake
                        .wait(queue)
                        .unwrap_or_else(|poisoned| poisoned.into_inner()),
                };
            }
        };
        for event in batch {
            if shared.lock().stop {
                return;
            }
            let result = catch_unwind(AssertUnwindSafe(|| match event {
                Event::Library(revision) => listener.on_library_changed(revision),
                Event::Source(status) => listener.on_source_changed(status),
                Event::Scan(state) => listener.on_scan_changed(state),
            }));
            if result.is_err() {
                tracing::error!("native core listener panicked");
            }
        }
    }
}
