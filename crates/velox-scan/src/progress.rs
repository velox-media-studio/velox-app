use crate::types::ScanProgress;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

struct Slot {
    pending: Option<(u64, ScanProgress)>,
    delivered: u64,
    closed: bool,
}

/// Serializes progress delivery to one callback on a dedicated thread.
/// Slow or panicking callbacks cannot block or poison the scan.
pub(crate) struct ProgressSink {
    shared: Arc<(Mutex<Slot>, Condvar)>,
    next_seq: AtomicU64,
    last_seq: AtomicU64,
}

impl ProgressSink {
    pub(crate) fn new(callback: Box<dyn FnMut(ScanProgress) + Send + 'static>) -> Arc<Self> {
        let shared = Arc::new((
            Mutex::new(Slot {
                pending: None,
                delivered: 0,
                closed: false,
            }),
            Condvar::new(),
        ));
        let worker_shared = Arc::clone(&shared);
        std::thread::Builder::new()
            .name("velox-scan-progress".to_string())
            .spawn(move || {
                let mut callback = callback;
                let (lock, condvar) = &*worker_shared;
                loop {
                    let (seq, progress) = {
                        let mut guard = match lock.lock() {
                            Ok(guard) => guard,
                            Err(poisoned) => poisoned.into_inner(),
                        };
                        loop {
                            if let Some((seq, progress)) = guard.pending.take() {
                                break (seq, progress);
                            }
                            if guard.closed {
                                return;
                            }
                            guard = match condvar.wait(guard) {
                                Ok(guard) => guard,
                                Err(poisoned) => poisoned.into_inner(),
                            };
                        }
                    };
                    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        callback(progress);
                    }));
                    let _ = result;
                    let mut guard = match lock.lock() {
                        Ok(guard) => guard,
                        Err(poisoned) => poisoned.into_inner(),
                    };
                    if seq > guard.delivered {
                        guard.delivered = seq;
                    }
                    condvar.notify_all();
                }
            })
            .expect("spawn progress worker");
        Arc::new(Self {
            shared,
            next_seq: AtomicU64::new(1),
            last_seq: AtomicU64::new(0),
        })
    }

    pub(crate) fn publish(&self, progress: ScanProgress) -> u64 {
        let seq = self.next_seq.fetch_add(1, Ordering::Relaxed);
        self.last_seq.store(seq, Ordering::Relaxed);
        let (lock, condvar) = &*self.shared;
        let mut guard = match lock.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        guard.pending = Some((seq, progress));
        if seq > guard.delivered {
            guard.delivered = seq.saturating_sub(1);
        }
        condvar.notify_all();
        seq
    }

    pub(crate) fn is_delivered(&self) -> bool {
        let seq = self.last_seq.load(Ordering::Relaxed);
        if seq == 0 {
            return true;
        }
        let (lock, _) = &*self.shared;
        let guard = match lock.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        guard.delivered >= seq
    }

    pub(crate) async fn wait_last_async(&self, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        while !self.is_delivered() {
            if Instant::now() >= deadline {
                return false;
            }
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        true
    }

    pub(crate) fn wait_delivered(&self, seq: u64, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        let (lock, condvar) = &*self.shared;
        let mut guard = match lock.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        loop {
            if guard.delivered >= seq {
                return true;
            }
            let now = Instant::now();
            if now >= deadline {
                return false;
            }
            let remaining = deadline.saturating_duration_since(now);
            let (new_guard, _) = match condvar.wait_timeout(guard, remaining) {
                Ok(result) => result,
                Err(poisoned) => poisoned.into_inner(),
            };
            guard = new_guard;
        }
    }
}

impl Drop for ProgressSink {
    fn drop(&mut self) {
        let (lock, condvar) = &*self.shared;
        let mut guard = match lock.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        guard.closed = true;
        condvar.notify_all();
    }
}

/// Rate-limited progress publisher (at most five updates per second).
pub(crate) struct ProgressEmitter {
    sink: Arc<ProgressSink>,
    interval: Duration,
    last_emit: Instant,
    last_progress: Option<ScanProgress>,
}

impl ProgressEmitter {
    pub(crate) fn new(sink: Arc<ProgressSink>) -> Self {
        let interval = Duration::from_millis(200);
        Self {
            sink,
            interval,
            last_emit: Instant::now()
                .checked_sub(interval)
                .unwrap_or_else(Instant::now),
            last_progress: None,
        }
    }

    pub(crate) fn emit(&mut self, progress: ScanProgress, force: bool) {
        let now = Instant::now();
        self.last_progress = Some(progress.clone());
        if force || now.duration_since(self.last_emit) >= self.interval {
            let seq = self.sink.publish(progress);
            self.last_emit = now;
            if force {
                let _ = self.sink.wait_delivered(seq, Duration::from_millis(50));
            }
        }
    }

    pub(crate) fn finish(&mut self, progress: ScanProgress) {
        self.emit(progress, true);
    }

    pub(crate) fn time_until_next_slot(&self) -> Duration {
        let elapsed = self.last_emit.elapsed();
        self.interval.saturating_sub(elapsed)
    }
}
