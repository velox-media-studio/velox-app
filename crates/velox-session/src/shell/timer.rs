//! The single timer thread. `SetTimer` replaces the only deadline.

use crate::core::types::Input;
use crate::session::{Clock, MediaResolver};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

struct TimerState {
    next: Option<u64>,
    stop: bool,
}

pub(crate) struct Timer {
    state: Arc<(Mutex<TimerState>, Condvar)>,
    stop: Arc<AtomicBool>,
    wake_count: Arc<AtomicUsize>,
    handle: Mutex<Option<JoinHandle<()>>>,
}

impl Timer {
    pub(crate) fn spawn(
        clock: Arc<dyn Clock>,
        send: impl Fn(Input<Arc<dyn MediaResolver>>) + Send + Sync + 'static,
    ) -> Self {
        let state = Arc::new((
            Mutex::new(TimerState {
                next: None,
                stop: false,
            }),
            Condvar::new(),
        ));
        let stop = Arc::new(AtomicBool::new(false));
        let wake_count = Arc::new(AtomicUsize::new(0));
        let thread_state = Arc::clone(&state);
        let thread_stop = Arc::clone(&stop);
        let thread_wake = Arc::clone(&wake_count);
        let send = Arc::new(send);
        let handle = thread::Builder::new()
            .name("velox-timer".into())
            .spawn(move || loop {
                let next = {
                    let (lock, cv) = &*thread_state;
                    let guard = lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
                    if thread_stop.load(Ordering::SeqCst) || guard.stop {
                        return;
                    }
                    let next = guard.next;
                    if next.is_none() {
                        let guard = cv
                            .wait(guard)
                            .unwrap_or_else(|poisoned| poisoned.into_inner());
                        if thread_stop.load(Ordering::SeqCst) || guard.stop {
                            return;
                        }
                        guard.next
                    } else {
                        let now = clock.now().as_millis() as u64;
                        if let Some(at) = next.filter(|at| now >= *at) {
                            // Clear locally; the core answers with a new
                            // SetTimer if it needs another wake-up.
                            let mut guard = guard;
                            guard.next = None;
                            Some(at)
                        } else {
                            // Poll at a modest cadence so a controllable test
                            // clock that jumps without waking us is noticed.
                            let (mut guard, _) = cv
                                .wait_timeout(guard, Duration::from_millis(50))
                                .unwrap_or_else(|poisoned| poisoned.into_inner());
                            if thread_stop.load(Ordering::SeqCst) || guard.stop {
                                return;
                            }
                            thread_wake.fetch_add(1, Ordering::Relaxed);
                            if let Some(at) = guard.next {
                                let now = clock.now().as_millis() as u64;
                                if now >= at {
                                    guard.next = None;
                                    Some(at)
                                } else {
                                    None
                                }
                            } else {
                                None
                            }
                        }
                    }
                };
                if next.is_some() {
                    send(Input::Timer);
                }
            })
            .ok();
        Self {
            state,
            stop,
            wake_count,
            handle: Mutex::new(handle),
        }
    }

    pub(crate) fn set(&self, next: Option<u64>) {
        let (lock, cv) = &*self.state;
        let mut guard = lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        guard.next = next;
        cv.notify_all();
        drop(guard);
        if next.is_some() {
            self.wake_count.fetch_add(1, Ordering::Relaxed);
        }
    }

    #[cfg(test)]
    pub(crate) fn wake_count(&self) -> usize {
        self.wake_count.load(Ordering::Relaxed)
    }

    pub(crate) fn stop(&self) {
        self.stop.store(true, Ordering::SeqCst);
        let (lock, cv) = &*self.state;
        {
            let mut guard = lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
            guard.stop = true;
            cv.notify_all();
        }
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
