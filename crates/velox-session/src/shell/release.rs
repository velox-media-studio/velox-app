//! A thread of its own for releases, so a slow one cannot delay `Prepare`.

use super::Handle;
use crate::core::types::RegistrationId;
use crate::core::Resource;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

pub(crate) struct ReleaseLane {
    state: Arc<(Mutex<ReleaseState>, Condvar)>,
    stop: Arc<AtomicBool>,
    handle: Mutex<Option<JoinHandle<()>>>,
    done: Arc<AtomicBool>,
}

struct ReleaseState {
    queue: VecDeque<ReleaseMsg>,
    pending: usize,
    stop: bool,
}

pub(crate) enum ReleaseMsg {
    Resource(Resource),
    RetrySource(RegistrationId),
    Discard(Vec<Handle>),
}

impl ReleaseLane {
    pub(crate) fn spawn(inner: &Arc<super::Inner>) -> Self {
        let state = Arc::new((
            Mutex::new(ReleaseState {
                queue: VecDeque::new(),
                pending: 0,
                stop: false,
            }),
            Condvar::new(),
        ));
        let stop = Arc::new(AtomicBool::new(false));
        let done = Arc::new(AtomicBool::new(false));
        let thread_state = Arc::clone(&state);
        let thread_stop = Arc::clone(&stop);
        let thread_done = Arc::clone(&done);
        let weak = Arc::downgrade(inner);
        let handle = thread::Builder::new()
            .name("velox-release".into())
            .spawn(move || loop {
                let next = {
                    let (lock, cv) = &*thread_state;
                    let mut guard = lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
                    loop {
                        if let Some(message) = guard.queue.pop_front() {
                            break Some(message);
                        }
                        if guard.stop || thread_stop.load(Ordering::SeqCst) {
                            guard.stop = true;
                            thread_done.store(true, Ordering::SeqCst);
                            cv.notify_all();
                            break None;
                        }
                        guard = cv
                            .wait(guard)
                            .unwrap_or_else(|poisoned| poisoned.into_inner());
                    }
                };
                let Some(message) = next else {
                    return;
                };
                // Without the session the maps that own resources are gone too.
                let inner = weak.upgrade();
                match message {
                    ReleaseMsg::Discard(handles) => drop(handles),
                    ReleaseMsg::Resource(resource) => {
                        if let Some(inner) = inner {
                            inner.release_resource(resource);
                        }
                    }
                    ReleaseMsg::RetrySource(id) => {
                        if let Some(inner) = inner {
                            inner.retry_source(id);
                        }
                    }
                }
                let (lock, cv) = &*thread_state;
                let mut guard = lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
                guard.pending = guard.pending.saturating_sub(1);
                cv.notify_all();
            })
            .ok();
        Self {
            state,
            stop,
            handle: Mutex::new(handle),
            done,
        }
    }

    pub(crate) fn push(&self, message: ReleaseMsg) {
        let (lock, cv) = &*self.state;
        let mut guard = lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        guard.queue.push_back(message);
        guard.pending += 1;
        cv.notify_one();
    }

    pub(crate) fn wait_drained(&self, timeout: Duration) -> bool {
        let (lock, cv) = &*self.state;
        let deadline = Instant::now() + timeout;
        let mut guard = lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        while guard.pending > 0 {
            let now = Instant::now();
            if now >= deadline {
                return false;
            }
            let (next, _) = cv
                .wait_timeout(guard, deadline - now)
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            guard = next;
        }
        true
    }

    pub(crate) fn stop_and_join(&self, drained: bool) {
        self.stop.store(true, Ordering::SeqCst);
        {
            let (lock, cv) = &*self.state;
            let mut guard = lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
            guard.stop = true;
            cv.notify_all();
        }
        if drained || self.done.load(Ordering::SeqCst) {
            let handle = self
                .handle
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .take();
            if let Some(handle) = handle {
                let _ = handle.join();
            }
        }
    }
}
