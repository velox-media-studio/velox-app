use crate::types::LibraryProgress;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

struct Slot {
    pending: Option<(u64, LibraryProgress)>,
    delivered: u64,
    closed: bool,
}

/// Serializes progress delivery to one callback on a dedicated thread so the
/// pipeline is never slowed down by a slow or panicking callback.
pub(crate) struct ProgressSink {
    shared: Arc<(Mutex<Slot>, Condvar)>,
    next_seq: AtomicU64,
    last_seq: AtomicU64,
}

impl ProgressSink {
    pub(crate) fn new(callback: Box<dyn FnMut(LibraryProgress) + Send + 'static>) -> Arc<Self> {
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
            .name("velox-library-progress".into())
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
                    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        callback(progress);
                    }));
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

    pub(crate) fn publish(&self, progress: LibraryProgress) -> u64 {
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{LibraryProgress, LibraryStage};

    fn sample(done: u64) -> LibraryProgress {
        LibraryProgress {
            recognized_items: 1,
            files_done: done,
            files_total: 1,
            listing_done: true,
            stage: LibraryStage::Matching,
        }
    }

    #[tokio::test(flavor = "current_thread")]
    async fn waiting_for_slow_progress_does_not_block_runtime_thread() {
        let sink = ProgressSink::new(Box::new(|_| {
            std::thread::sleep(Duration::from_millis(250));
        }));
        sink.publish(sample(1));
        let started = Instant::now();
        let (tx, rx) = tokio::sync::oneshot::channel();
        let ticker = tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(20)).await;
            let _ = tx.send(Instant::now());
        });
        let delivered = sink.wait_last_async(Duration::from_secs(2)).await;
        let ticked_at = rx.await.expect("ticker ran");
        assert!(delivered);
        assert!(
            ticked_at.duration_since(started) < Duration::from_millis(200),
            "waiting blocked the runtime thread"
        );
        ticker.await.expect("ticker join");
    }
}
