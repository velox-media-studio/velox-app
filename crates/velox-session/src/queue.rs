//! Public queue item type and start selector.

use crate::core::order::Keyed;
use crate::session::MediaResolver;
use std::sync::Arc;

/// Whether an item starts when the user has not picked it. Picking it, or
/// `next` and `previous` in the order of the list, always works.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PlaysOnItsOwn {
    /// Follows the item before it in every mode: the next part, episode, or
    /// file of the folder.
    #[default]
    Always,
    /// Another film beside this one. Playing in order stops before it;
    /// repeating the list and shuffle take it.
    WhenRepeatingOrShuffling,
    /// A trailer, featurette or sample: only when picked.
    Never,
}

/// One item in the playback queue.
#[derive(Clone)]
pub struct QueueItem {
    /// Opaque, stable caller-provided key.
    pub key: String,
    pub title: String,
    pub subtitle: Option<String>,
    pub file_id: Option<u64>,
    pub resolver: Arc<dyn MediaResolver>,
}

impl std::fmt::Debug for QueueItem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("QueueItem")
            .field("key", &self.key)
            .field("title", &self.title)
            .field("subtitle", &self.subtitle)
            .field("file_id", &self.file_id)
            .finish()
    }
}

impl Keyed for QueueItem {
    fn key(&self) -> &str {
        &self.key
    }
}

/// The queue as it is listed right now.
pub struct QueueContents {
    /// Matches `QueueState::revision` of the state it belongs to.
    pub revision: u64,
    pub open_id: u64,
    pub items: Vec<QueueEntry>,
}

/// One listed item.
pub struct QueueEntry {
    pub key: String,
    pub title: String,
    pub resolver: Arc<dyn MediaResolver>,
}

/// Where an explicitly opened queue should start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QueueStart {
    Index(usize),
    Key(String),
}

impl From<usize> for QueueStart {
    fn from(value: usize) -> Self {
        Self::Index(value)
    }
}

impl From<String> for QueueStart {
    fn from(value: String) -> Self {
        Self::Key(value)
    }
}

impl From<&str> for QueueStart {
    fn from(value: &str) -> Self {
        Self::Key(value.to_string())
    }
}

impl From<&String> for QueueStart {
    fn from(value: &String) -> Self {
        Self::Key(value.clone())
    }
}
