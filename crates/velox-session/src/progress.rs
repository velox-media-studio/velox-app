//! Resume progress storage contract.

use std::collections::HashMap;
use std::sync::Mutex;

/// One progress sample for a media item.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProgressSample {
    pub file_id: u64,
    pub position_ms: u64,
    pub duration_ms: Option<u64>,
    /// True when playback reached the ended state.
    pub completed: bool,
    /// Saved because playback paused, stopped or finished, not as one of the
    /// periodic saves while playing.
    pub urgent: bool,
}

/// Persistence contract for resume positions.
///
/// Implementations must be thread-safe. `save` is called from the session's
/// background progress thread and may block on disk I/O; `resume_position` is
/// called from the thread opening a file.
pub trait ProgressStore: Send + Sync {
    /// Returns the saved resume position in milliseconds for `file_id`, or
    /// `None` when nothing is saved or the item was completed.
    fn resume_position(&self, file_id: u64) -> Option<u64>;
    /// Returns the resume position together with its recorded duration when
    /// the store knows it. Used by queue auto-advance to apply the 60 second
    /// to 90 percent rule. The default implementation only reports the
    /// position.
    fn resume_details(&self, file_id: u64) -> Option<(u64, Option<u64>)> {
        self.resume_position(file_id)
            .map(|position| (position, None))
    }
    /// Persists one sample. Errors are logged by the caller and never stop
    /// playback.
    fn save(&self, sample: &ProgressSample) -> Result<(), String>;
}

/// Queues a sample behind the unwritten ones of the same file and returns what
/// it replaces. A newer position replaces an older one, but never a completed
/// record, which has to reach the store first.
pub(crate) fn enqueue_sample<T>(
    queue: &mut Vec<T>,
    item: T,
    completed: impl Fn(&T) -> bool,
) -> Vec<T> {
    let keep = if completed(&item) {
        0
    } else if queue.last().is_some_and(|last| !completed(last)) {
        queue.len() - 1
    } else {
        queue.len()
    };
    let replaced = queue.split_off(keep);
    queue.push(item);
    replaced
}

/// In-memory progress store used until the database-backed store is wired in.
#[derive(Debug, Default)]
pub struct InMemoryProgressStore {
    entries: Mutex<HashMap<u64, ProgressSample>>,
}

impl InMemoryProgressStore {
    /// Creates an empty store.
    pub fn new() -> Self {
        Self::default()
    }

    /// Returns a snapshot of all saved samples.
    pub fn samples(&self) -> HashMap<u64, ProgressSample> {
        self.entries
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }
}

impl ProgressStore for InMemoryProgressStore {
    fn resume_position(&self, file_id: u64) -> Option<u64> {
        self.entries
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get(&file_id)
            .filter(|sample| !sample.completed)
            .map(|sample| sample.position_ms)
    }

    fn save(&self, sample: &ProgressSample) -> Result<(), String> {
        self.entries
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(sample.file_id, sample.clone());
        Ok(())
    }

    fn resume_details(&self, file_id: u64) -> Option<(u64, Option<u64>)> {
        self.entries
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get(&file_id)
            .filter(|sample| !sample.completed)
            .map(|sample| (sample.position_ms, sample.duration_ms))
    }
}
