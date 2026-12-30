//! The listener thread. Notifications stay in order and never run under the
//! core lock.

use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle, ThreadId};
use std::time::Duration;
use velox_player::{PlayerListener, PlayerState};

enum Event {
    State(Box<PlayerState>),
    Position(u64, Option<u64>, u64),
}

struct Queue {
    events: VecDeque<Event>,
    stop: bool,
    /// A listener call is running.
    delivering: bool,
}

pub(crate) struct Notifier {
    queue: Arc<(Mutex<Queue>, Condvar)>,
    thread_id: Arc<Mutex<Option<ThreadId>>>,
    handle: Mutex<Option<JoinHandle<()>>>,
}

impl Notifier {
    pub(crate) fn spawn(listener: Arc<dyn PlayerListener>) -> Self {
        let queue = Arc::new((
            Mutex::new(Queue {
                events: VecDeque::new(),
                stop: false,
                delivering: false,
            }),
            Condvar::new(),
        ));
        let thread_id = Arc::new(Mutex::new(None));
        let worker_queue = Arc::clone(&queue);
        let worker_id = Arc::clone(&thread_id);
        let handle = thread::Builder::new()
            .name("velox-notify".into())
            .spawn(move || {
                *worker_id
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner()) =
                    Some(thread::current().id());
                loop {
                    let event = {
                        let (lock, cv) = &*worker_queue;
                        let mut guard =
                            lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
                        guard.delivering = false;
                        // `stop` may be waiting for that call to return.
                        cv.notify_all();
                        loop {
                            if guard.stop {
                                guard.events.clear();
                                return;
                            }
                            if let Some(event) = guard.events.pop_front() {
                                guard.delivering = true;
                                break Some(event);
                            }
                            guard = cv
                                .wait(guard)
                                .unwrap_or_else(|poisoned| poisoned.into_inner());
                        }
                    };
                    let Some(event) = event else { return };
                    match event {
                        Event::State(state) => {
                            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                                listener.on_state_changed(&state)
                            }));
                        }
                        Event::Position(position, buffered, open_id) => {
                            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                                listener.on_position_changed(position, buffered, open_id)
                            }));
                        }
                    }
                }
            })
            .ok();
        Self {
            queue,
            thread_id,
            handle: Mutex::new(handle),
        }
    }

    pub(crate) fn push_state(&self, state: Box<PlayerState>) {
        let (lock, cv) = &*self.queue;
        let mut guard = lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if guard.stop {
            return;
        }
        guard.events.push_back(Event::State(state));
        cv.notify_one();
    }

    pub(crate) fn push_position(&self, position_ms: u64, buffered_ms: Option<u64>, open_id: u64) {
        let (lock, cv) = &*self.queue;
        let mut guard = lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if guard.stop {
            return;
        }
        guard
            .events
            .push_back(Event::Position(position_ms, buffered_ms, open_id));
        cv.notify_one();
    }

    /// Whether every notification so far has reached the listener.
    #[cfg(test)]
    pub(crate) fn is_idle(&self) -> bool {
        let (lock, _) = &*self.queue;
        let guard = lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        guard.events.is_empty() && !guard.delivering
    }

    pub(crate) fn is_current_thread(&self) -> bool {
        *self
            .thread_id
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            == Some(thread::current().id())
    }

    /// Stops delivering. A call that is running gets `patience` to return;
    /// after that the thread is left to end by itself, without another call.
    pub(crate) fn stop(&self, patience: Duration) {
        let (lock, cv) = &*self.queue;
        {
            let mut guard = lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
            guard.stop = true;
            guard.events.clear();
            cv.notify_all();
        }
        if self.is_current_thread() {
            // Called from inside a listener callback: the notifier loop exits
            // as soon as the callback returns.
            if let Some(handle) = self
                .handle
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .take()
            {
                drop(handle);
            }
            return;
        }
        let handle = self
            .handle
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take();
        let Some(handle) = handle else {
            return;
        };
        let guard = lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let (guard, _) = cv
            .wait_timeout_while(guard, patience, |queue| queue.delivering)
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let returned = !guard.delivering;
        drop(guard);
        if returned {
            let _ = handle.join();
        }
    }
}
