//! Single progress writer thread. Samples are coalesced per file, except that a
//! completed record is always written; the newest sequence is always answered.

use crate::progress::{enqueue_sample, ProgressSample, ProgressStore};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};

struct Queue {
    pending: BTreeMap<u64, Vec<(u64, ProgressSample)>>,
    stop: bool,
}

pub(crate) struct StoreWriter {
    queue: Arc<(Mutex<Queue>, Condvar)>,
    stopped: Arc<AtomicBool>,
    handle: Mutex<Option<JoinHandle<()>>>,
}

impl StoreWriter {
    pub(crate) fn spawn(
        store: Arc<dyn ProgressStore>,
        send: impl Fn(crate::core::types::Input<Arc<dyn crate::session::MediaResolver>>)
            + Send
            + Sync
            + 'static,
    ) -> Self {
        let queue = Arc::new((
            Mutex::new(Queue {
                pending: BTreeMap::new(),
                stop: false,
            }),
            Condvar::new(),
        ));
        let stopped = Arc::new(AtomicBool::new(false));
        let writer_store = store;
        let writer_queue = Arc::clone(&queue);
        let writer_stopped = Arc::clone(&stopped);
        let send = Arc::new(send);
        let handle = thread::Builder::new()
            .name("velox-progress".into())
            .spawn(move || {
                loop {
                    let batch = {
                        let (lock, cv) = &*writer_queue;
                        let mut guard =
                            lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
                        while guard.pending.is_empty() && !guard.stop {
                            guard = cv
                                .wait(guard)
                                .unwrap_or_else(|poisoned| poisoned.into_inner());
                        }
                        if guard.stop {
                            // Normal close drains before stop; a forced stop
                            // discards whatever has not started writing.
                            guard.pending.clear();
                            writer_stopped.store(true, Ordering::SeqCst);
                            return;
                        }
                        std::mem::take(&mut guard.pending)
                    };
                    let samples = batch
                        .into_iter()
                        .flat_map(|(file, queue)| queue.into_iter().map(move |next| (file, next)));
                    for (file_id, (seq, sample)) in samples {
                        if writer_stopped.load(Ordering::SeqCst) {
                            return;
                        }
                        let ok = match writer_store.save(&sample) {
                            Ok(()) => true,
                            Err(error) => {
                                tracing::warn!(file_id, %error, "progress save failed");
                                false
                            }
                        };
                        if writer_stopped.load(Ordering::SeqCst) {
                            return;
                        }
                        send(crate::core::types::Input::ProgressSaved { file_id, seq, ok });
                    }
                }
            })
            .ok();
        Self {
            queue,
            stopped,
            handle: Mutex::new(handle),
        }
    }

    pub(crate) fn submit(&self, seq: u64, sample: ProgressSample) {
        let file_id = sample.file_id;
        let (lock, cv) = &*self.queue;
        let mut guard = lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if guard.stop {
            return;
        }
        let queue = guard.pending.entry(file_id).or_default();
        let replaced = enqueue_sample(queue, (seq, sample), |(_, sample)| sample.completed);
        // A replaced sample is never written, so what made it urgent moves on.
        if replaced.iter().any(|(_, sample)| sample.urgent) {
            if let Some((_, sample)) = queue.last_mut() {
                sample.urgent = true;
            }
        }
        cv.notify_one();
    }

    /// Stops after all pending saves if `drain` is true; otherwise blocks new
    /// saves immediately. Returns whether the writer thread stopped.
    pub(crate) fn shutdown(&self, drain: bool, timeout: std::time::Duration) -> bool {
        let (lock, cv) = &*self.queue;
        let deadline = std::time::Instant::now() + timeout;
        {
            let mut guard = lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
            if drain {
                while !guard.pending.is_empty() {
                    let now = std::time::Instant::now();
                    if now >= deadline {
                        break;
                    }
                    let (next, _) = cv
                        .wait_timeout(guard, deadline - now)
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    guard = next;
                }
            }
            guard.stop = true;
            self.stopped.store(true, Ordering::SeqCst);
            cv.notify_all();
        }
        let handle = self
            .handle
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take();
        let Some(handle) = handle else {
            return true;
        };
        if drain {
            // Every save was answered, so the thread is not inside the store.
            let _ = handle.join();
            true
        } else {
            // Detach: a store call already in progress may still return, but
            // the thread will not start another write.
            drop(handle);
            false
        }
    }
}

impl Drop for StoreWriter {
    fn drop(&mut self) {
        self.shutdown(true, std::time::Duration::from_secs(2));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use std::time::Duration;

    /// Holds every write until the test lets it through.
    struct Gated {
        entered: mpsc::Sender<ProgressSample>,
        gate: Mutex<mpsc::Receiver<()>>,
    }

    impl ProgressStore for Gated {
        fn resume_position(&self, _: u64) -> Option<u64> {
            None
        }
        fn save(&self, sample: &ProgressSample) -> Result<(), String> {
            let _ = self.entered.send(sample.clone());
            let _ = self.gate.lock().unwrap().recv();
            Ok(())
        }
    }

    #[test]
    fn a_completed_record_is_written_before_the_next_position() {
        let (entered, written) = mpsc::channel();
        let (let_through, gate) = mpsc::channel();
        let store = Arc::new(Gated {
            entered,
            gate: Mutex::new(gate),
        });
        let writer = StoreWriter::spawn(store, |_| {});
        let sample = |file_id, position_ms, completed| ProgressSample {
            file_id,
            position_ms,
            duration_ms: Some(1_000),
            completed,
            urgent: false,
        };
        let next = || written.recv_timeout(Duration::from_secs(10)).unwrap();
        writer.submit(1, sample(9, 1, false));
        assert_eq!(next().file_id, 9);
        // The writer is busy while these arrive.
        writer.submit(2, sample(1, 500, false));
        writer.submit(3, sample(1, 1_000, true));
        writer.submit(4, sample(1, 10, false));
        writer.submit(5, sample(1, 20, false));
        for _ in 0..8 {
            let _ = let_through.send(());
        }
        let first = next();
        assert!(first.completed, "{first:?}");
        assert_eq!(next().position_ms, 20);
        assert!(writer.shutdown(true, Duration::from_secs(10)));
    }
}
