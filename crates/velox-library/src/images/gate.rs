//! Decides which fetch runs next: four at a time, in the order they asked, and
//! one at a time from a source that is playing.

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
                let eligible = state.queue.iter().position(|waiting| {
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
