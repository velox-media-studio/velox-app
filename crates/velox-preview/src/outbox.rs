//! The thread that tells the listener. Nothing about an earlier file is
//! delivered once it has been retired.

use crate::lock;
use std::collections::VecDeque;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, ThreadId};
use std::time::Duration;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnavailableReason {
    AudioOnly,
    NotSeekable,
    UnknownDuration,
    /// The server is converting the file while it plays.
    Transcoding,
    /// Switched off by the preview policy.
    Disabled,
    /// The decoder cannot do this file.
    Unsupported,
    ReadFailed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PreviewEvent {
    Picture {
        open_id: u64,
        /// The finger position it was picked for.
        for_ms: u64,
        /// The time of the frame shown.
        time_ms: u64,
        jpeg: Arc<Vec<u8>>,
        width: u32,
        height: u32,
    },
    Unavailable {
        open_id: u64,
        reason: UnavailableReason,
    },
}

pub trait PreviewListener: Send + Sync {
    fn on_preview(&self, event: PreviewEvent);
}

#[derive(Default)]
struct Queue {
    events: VecDeque<PreviewEvent>,
    /// Which file the events have to be about.
    epoch: u64,
    /// The epoch of the call under way.
    delivering: Option<u64>,
    stop: bool,
}

#[derive(Default)]
struct Shared {
    queue: Mutex<Queue>,
    changed: Condvar,
}

/// Delivers events in order on its own thread. The thread ends when the outbox
/// is dropped.
pub struct Outbox {
    shared: Arc<Shared>,
    thread: Option<ThreadId>,
}

/// Puts events about one file in the outbox.
#[derive(Clone)]
pub struct Sender {
    shared: Arc<Shared>,
    epoch: u64,
}

/// Waits out a listener call about a retired file.
#[must_use]
pub struct Quiet {
    shared: Arc<Shared>,
    thread: Option<ThreadId>,
    epoch: u64,
}

impl Outbox {
    pub fn new(listener: Arc<dyn PreviewListener>) -> Self {
        let shared = Arc::new(Shared::default());
        let worker = Arc::clone(&shared);
        let thread = thread::Builder::new()
            .name("velox-preview-notify".into())
            .spawn(move || deliver(&worker, listener.as_ref()))
            .ok()
            .map(|handle| handle.thread().id());
        Self { shared, thread }
    }

    /// A sender for the file that is current from now.
    pub fn sender(&self) -> Sender {
        Sender {
            shared: Arc::clone(&self.shared),
            epoch: lock(&self.shared.queue).epoch,
        }
    }

    /// Drops what is queued and refuses what earlier senders still send. Wait
    /// on the result, with no lock held, to also see a running call return.
    pub fn retire(&self) -> Quiet {
        let mut queue = lock(&self.shared.queue);
        let epoch = queue.epoch;
        queue.epoch += 1;
        queue.events.clear();
        Quiet {
            shared: Arc::clone(&self.shared),
            thread: self.thread,
            epoch,
        }
    }
}

impl Drop for Outbox {
    fn drop(&mut self) {
        let mut queue = lock(&self.shared.queue);
        queue.stop = true;
        queue.events.clear();
        self.shared.changed.notify_all();
    }
}

impl Sender {
    /// A sender whose events go nowhere, for an engine nobody listens to.
    pub fn nowhere() -> Self {
        let shared = Arc::new(Shared::default());
        lock(&shared.queue).stop = true;
        Self { shared, epoch: 0 }
    }

    /// Queues an event. A picture still waiting is replaced by a newer one.
    pub fn send(&self, event: PreviewEvent) {
        let mut queue = lock(&self.shared.queue);
        if queue.stop || queue.epoch != self.epoch {
            return;
        }
        if matches!(event, PreviewEvent::Picture { .. }) {
            queue
                .events
                .retain(|queued| !matches!(queued, PreviewEvent::Picture { .. }));
        }
        queue.events.push_back(event);
        self.shared.changed.notify_all();
    }
}

impl Quiet {
    /// Returns once no call about the retired file is running, or after
    /// `patience`. Returns at once on the listener's own thread.
    pub fn wait(self, patience: Duration) {
        if self.thread == Some(thread::current().id()) {
            return;
        }
        let queue = lock(&self.shared.queue);
        let _ = self
            .shared
            .changed
            .wait_timeout_while(queue, patience, |queue| {
                queue.delivering.is_some_and(|epoch| epoch <= self.epoch)
            });
    }
}

fn deliver(shared: &Shared, listener: &dyn PreviewListener) {
    let mut queue = lock(&shared.queue);
    loop {
        if queue.stop {
            return;
        }
        let Some(event) = queue.events.pop_front() else {
            queue = shared
                .changed
                .wait(queue)
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            continue;
        };
        queue.delivering = Some(queue.epoch);
        drop(queue);
        let _ = catch_unwind(AssertUnwindSafe(|| listener.on_preview(event)));
        queue = lock(&shared.queue);
        queue.delivering = None;
        shared.changed.notify_all();
    }
}
