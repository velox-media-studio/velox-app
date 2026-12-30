//! Which sources a video is streaming from. Everything that reads in the
//! background asks here, so that it does not compete with playback.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

type Listener = Arc<dyn Fn() + Send + Sync>;

#[derive(Default)]
pub struct Playing {
    /// How many players are playing from each source.
    sources: Mutex<HashMap<u64, usize>>,
    listeners: Mutex<Vec<Listener>>,
}

impl Playing {
    /// Marks a source as being played until the mark is dropped. The source
    /// stays marked while any of its marks is alive.
    pub fn mark(self: &Arc<Self>, source: u64) -> PlayingSource {
        *lock(&self.sources).entry(source).or_default() += 1;
        self.changed();
        PlayingSource {
            playing: Arc::clone(self),
            source,
        }
    }

    pub fn is_playing(&self, source: u64) -> bool {
        lock(&self.sources).contains_key(&source)
    }

    /// Calls `listener` after every mark and release, on the thread that made
    /// it. It must not block.
    pub fn on_change(&self, listener: impl Fn() + Send + Sync + 'static) {
        lock(&self.listeners).push(Arc::new(listener));
    }

    fn changed(&self) {
        // Called without the lock: a listener may drop another mark.
        let listeners = lock(&self.listeners).clone();
        for listener in listeners {
            listener();
        }
    }
}

/// One player's use of a source.
pub struct PlayingSource {
    playing: Arc<Playing>,
    source: u64,
}

impl Drop for PlayingSource {
    fn drop(&mut self) {
        {
            let mut sources = lock(&self.playing.sources);
            if let Some(count) = sources.get_mut(&self.source) {
                *count -= 1;
                if *count == 0 {
                    sources.remove(&self.source);
                }
            }
        }
        self.playing.changed();
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}
