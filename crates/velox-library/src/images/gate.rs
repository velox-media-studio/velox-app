//! Decides which fetch runs next: four at a time, in the order they asked, and
//! one at a time from a source that is playing.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};

use tokio::sync::oneshot;
use velox_metadata::MAX_CONCURRENT_DOWNLOADS;

use super::lock;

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
    /// How many players are playing from each source.
    playing: HashMap<u64, usize>,
    queue: VecDeque<Waiting>,
    next_id: u64,
}

#[derive(Default)]
pub(super) struct Gate {
    state: Mutex<State>,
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

/// Marks a source as being played until dropped, so that images are read from
/// it one at a time. The source stays marked while any of its marks is alive.
pub struct PlayingSource {
    gate: Arc<Gate>,
    source: u64,
}

impl Drop for PlayingSource {
    fn drop(&mut self) {
        {
            let mut state = lock(&self.gate.state);
            if let Some(count) = state.playing.get_mut(&self.source) {
                *count -= 1;
                if *count == 0 {
                    state.playing.remove(&self.source);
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

    pub(super) fn playing(self: &Arc<Self>, source: u64) -> PlayingSource {
        *lock(&self.state).playing.entry(source).or_default() += 1;
        PlayingSource {
            gate: Arc::clone(self),
            source,
        }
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
                        !state.playing.contains_key(&source) || !state.reading.contains_key(&source)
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
