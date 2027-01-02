//! Decides which fetch runs next: four at a time, newest first so what is on
//! screen now is fetched ahead of older scroll positions, and one at a time
//! from a source that is playing.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};

use tokio::sync::oneshot;
use velox_metadata::MAX_CONCURRENT_DOWNLOADS;

use super::lock;
use crate::playing::Playing;

struct Waiting {
    id: u64,
    source: Option<u64>,
    grant: oneshot::Sender<Slot>,
}

#[derive(Default)]
struct State {
    running: usize,
    /// Running reads per source.
    reading: HashMap<u64, usize>,
    queue: VecDeque<Waiting>,
    next_id: u64,
}

pub(super) struct Gate {
    state: Mutex<State>,
    playing: Arc<Playing>,
}

/// One running fetch. Freed when dropped.
pub(super) struct Slot {
    gate: Arc<Gate>,
    source: Option<u64>,
}

impl Drop for Slot {
    fn drop(&mut self) {
        {
            let mut state = lock(&self.gate.state);
            state.running -= 1;
            if let Some(source) = self.source {
                if let Some(count) = state.reading.get_mut(&source) {
                    *count -= 1;
                    if *count == 0 {
                        state.reading.remove(&source);
                    }
                }
            }
        }
        self.gate.dispatch();
    }
}

/// Takes a queued request out again when its caller stops waiting.
struct Queued<'a> {
    gate: &'a Gate,
    id: u64,
}

impl Drop for Queued<'_> {
    fn drop(&mut self) {
        lock(&self.gate.state)
            .queue
            .retain(|waiting| waiting.id != self.id);
    }
}

impl Gate {
    /// Waits for a turn. `source` is the source to be read, if any.
    pub(super) async fn acquire(self: &Arc<Self>, source: Option<u64>) -> Slot {
        let (grant, granted) = oneshot::channel();
        let id = {
            let mut state = lock(&self.state);
            state.next_id += 1;
            let id = state.next_id;
            state.queue.push_back(Waiting { id, source, grant });
            id
        };
        let _queued = Queued { gate: self, id };
        self.dispatch();
        granted.await.expect("the gate outlives its queue")
    }

    pub(super) fn new(playing: Arc<Playing>) -> Arc<Self> {
        let gate = Arc::new(Self {
            state: Mutex::default(),
            playing: Arc::clone(&playing),
        });
        let weak = Arc::downgrade(&gate);
        // A released mark may let the next queued read start.
        playing.on_change(move || {
            if let Some(gate) = weak.upgrade() {
                gate.dispatch();
            }
        });
        gate
    }

    fn dispatch(self: &Arc<Self>) {
        loop {
            let next = {
                let mut state = lock(&self.state);
                if state.running >= MAX_CONCURRENT_DOWNLOADS {
                    return;
                }
                let eligible = state.queue.iter().rposition(|waiting| {
                    waiting.source.is_none_or(|source| {
                        !self.playing.is_playing(source) || !state.reading.contains_key(&source)
                    })
                });
                let Some(waiting) = eligible.and_then(|index| state.queue.remove(index)) else {
                    return;
                };
                state.running += 1;
                if let Some(source) = waiting.source {
                    *state.reading.entry(source).or_default() += 1;
                }
                waiting
            };
            let slot = Slot {
                gate: Arc::clone(self),
                source: next.source,
            };
            // Outside the lock: a slot nobody takes frees itself on drop.
            let _ = next.grant.send(slot);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::sync::Notify;

    #[tokio::test]
    async fn dispatches_newest_waiting_request_first() {
        let playing = Arc::new(Playing::default());
        let gate = Gate::new(playing);

        let mut active = Vec::new();
        for _ in 0..MAX_CONCURRENT_DOWNLOADS {
            active.push(gate.acquire(None).await);
        }

        let order = Arc::new(Mutex::new(Vec::new()));
        let release = Arc::new(Notify::new());
        let mut handles = Vec::new();
        for label in 1..=3 {
            let gate_clone = Arc::clone(&gate);
            let order = Arc::clone(&order);
            let release = Arc::clone(&release);
            handles.push(tokio::spawn(async move {
                let _slot = gate_clone.acquire(None).await;
                order.lock().unwrap().push(label);
                release.notified().await;
            }));
            // Ensure each task reaches the queue in order 1, 2, 3.
            while lock(&gate.state).queue.len() < label {
                tokio::task::yield_now().await;
            }
        }

        // Release one slot at a time; each awakened task holds its slot until `release`.
        for expected in 1..=3 {
            drop(active.pop());
            while order.lock().unwrap().len() < expected {
                tokio::task::yield_now().await;
            }
        }

        release.notify_waiters();
        for handle in handles {
            handle.await.unwrap();
        }
        assert_eq!(*order.lock().unwrap(), vec![3, 2, 1]);
    }
}
