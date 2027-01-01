//! UniFFI DTOs and thin wrappers for playing targets and reading queue contents.

use std::sync::Arc;

use velox_core::{PlayTarget, QueueContentsInfo, QueueEntryInfo, QueueItemKind};
use velox_player::{
    AfterPlayback, OpenErrorCategory, OpenErrorInfo, QueueMode, QueueState, SleepTimer,
};
use velox_session::PlaysOnItsOwn;

use super::{FfiCore, FfiSourceError};
use crate::library::FfiArtRef;
use crate::{session_error, FfiPlayerSession, FfiStartAt, VeloxFfiError};

/// What to play. `file_id` is the version the user picked.
#[derive(Debug, Clone, uniffi::Enum)]
pub enum FfiPlayTarget {
    /// A movie: its parts, then the other videos in its folder, the other
    /// movies there among them.
    Movie { movie_id: u64, file_id: Option<u64> },
    /// An episode: every episode of the show that has a file, or every
    /// special when the episode is one.
    Episode {
        episode_id: u64,
        file_id: Option<u64>,
    },
    /// A file of a source: the videos of its folder.
    File {
        source_id: u64,
        path: String,
        file_id: Option<u64>,
    },
}

impl From<FfiPlayTarget> for PlayTarget {
    fn from(value: FfiPlayTarget) -> Self {
        match value {
            FfiPlayTarget::Movie { movie_id, file_id } => Self::Movie { movie_id, file_id },
            FfiPlayTarget::Episode {
                episode_id,
                file_id,
            } => Self::Episode {
                episode_id,
                file_id,
            },
            FfiPlayTarget::File {
                source_id,
                path,
                file_id,
            } => Self::File {
                source_id,
                path,
                file_id,
            },
        }
    }
}

/// How the list moves on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiQueueMode {
    Sequential,
    RepeatOne,
    RepeatAll,
    Shuffle,
}

impl From<QueueMode> for FfiQueueMode {
    fn from(value: QueueMode) -> Self {
        match value {
            QueueMode::Sequential => Self::Sequential,
            QueueMode::RepeatOne => Self::RepeatOne,
            QueueMode::RepeatAll => Self::RepeatAll,
            QueueMode::Shuffle => Self::Shuffle,
        }
    }
}

impl From<FfiQueueMode> for QueueMode {
    fn from(value: FfiQueueMode) -> Self {
        match value {
            FfiQueueMode::Sequential => Self::Sequential,
            FfiQueueMode::RepeatOne => Self::RepeatOne,
            FfiQueueMode::RepeatAll => Self::RepeatAll,
            FfiQueueMode::Shuffle => Self::Shuffle,
        }
    }
}

/// What happens when an item finishes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiAfterPlayback {
    Next,
    Pause,
    Close,
}

impl From<AfterPlayback> for FfiAfterPlayback {
    fn from(value: AfterPlayback) -> Self {
        match value {
            AfterPlayback::Next => Self::Next,
            AfterPlayback::Pause => Self::Pause,
            AfterPlayback::Close => Self::Close,
        }
    }
}

impl From<FfiAfterPlayback> for AfterPlayback {
    fn from(value: FfiAfterPlayback) -> Self {
        match value {
            FfiAfterPlayback::Next => Self::Next,
            FfiAfterPlayback::Pause => Self::Pause,
            FfiAfterPlayback::Close => Self::Close,
        }
    }
}

/// The sleep timer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiSleepTimer {
    Off,
    Minutes {
        minutes: u32,
    },
    /// Pause when the current item finishes.
    EndOfItem,
}

impl From<SleepTimer> for FfiSleepTimer {
    fn from(value: SleepTimer) -> Self {
        match value {
            SleepTimer::Off => Self::Off,
            SleepTimer::Minutes(minutes) => Self::Minutes { minutes },
            SleepTimer::EndOfItem => Self::EndOfItem,
        }
    }
}

impl From<FfiSleepTimer> for SleepTimer {
    fn from(value: FfiSleepTimer) -> Self {
        match value {
            FfiSleepTimer::Off => Self::Off,
            FfiSleepTimer::Minutes { minutes } => Self::Minutes(minutes),
            FfiSleepTimer::EndOfItem => Self::EndOfItem,
        }
    }
}

/// The list's place in the player state. The items themselves are read with
/// `queue_contents`.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiQueueState {
    pub current_key: Option<String>,
    /// Zero-based place of the current item.
    pub index: Option<u32>,
    pub total: u32,
    pub has_previous: bool,
    pub has_next: bool,
    pub next_key: Option<String>,
    /// Goes up whenever the items or their order change.
    pub revision: u64,
    pub mode: FfiQueueMode,
    pub after_playback: FfiAfterPlayback,
    pub sleep_timer: FfiSleepTimer,
    /// Time left when this state was made. A state is not sent only because
    /// time passed: ask `refresh_sleep_remaining`.
    pub sleep_remaining_ms: Option<u64>,
    /// Playback reached the end of the list.
    pub finished: bool,
    /// The item ended with `AfterPlayback::Close`.
    pub close_requested: bool,
}

impl From<QueueState> for FfiQueueState {
    fn from(value: QueueState) -> Self {
        Self {
            current_key: value.current_key,
            index: value.index.and_then(|index| u32::try_from(index).ok()),
            total: u32::try_from(value.total).unwrap_or(u32::MAX),
            has_previous: value.has_previous,
            has_next: value.has_next,
            next_key: value.next_key,
            revision: value.revision,
            mode: value.mode.into(),
            after_playback: value.after_playback.into(),
            sleep_timer: value.sleep_timer.into(),
            sleep_remaining_ms: value.sleep_remaining_ms,
            finished: value.finished,
            close_requested: value.close_requested,
        }
    }
}

/// Why finding or connecting to an item failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiOpenErrorCategory {
    Io,
    Unauthorized,
    PermissionDenied,
    NotFound,
    Unreachable,
    Timeout,
    Interrupted,
    SourceChanged,
    Unsupported,
    InvalidResponse,
    InvalidRange,
    Transient,
    CertificateUntrusted,
    TooLarge,
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiOpenError {
    pub category: FfiOpenErrorCategory,
    pub message: String,
}

impl From<OpenErrorInfo> for FfiOpenError {
    fn from(value: OpenErrorInfo) -> Self {
        use FfiOpenErrorCategory as Out;
        use OpenErrorCategory as In;
        let category = match value.category {
            In::Io => Out::Io,
            In::Unauthorized => Out::Unauthorized,
            In::PermissionDenied => Out::PermissionDenied,
            In::NotFound => Out::NotFound,
            In::Unreachable => Out::Unreachable,
            In::Timeout => Out::Timeout,
            In::Interrupted => Out::Interrupted,
            In::SourceChanged => Out::SourceChanged,
            In::Unsupported => Out::Unsupported,
            In::InvalidResponse => Out::InvalidResponse,
            In::InvalidRange => Out::InvalidRange,
            In::Transient => Out::Transient,
            In::CertificateUntrusted => Out::CertificateUntrusted,
            In::TooLarge => Out::TooLarge,
            In::Other => Out::Other,
        };
        Self {
            category,
            message: value.message,
        }
    }
}

/// What an item is, for the UI to name it in its own words.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum FfiQueueItemKind {
    Movie {
        title: String,
        /// Set for a film split into parts.
        part: Option<u32>,
    },
    Episode {
        show_title: String,
        season_number: u32,
        episode_number: u32,
        /// Set when one file holds several episodes.
        end_episode_number: Option<u32>,
        title: String,
    },
    File {
        name: String,
    },
}

impl From<QueueItemKind> for FfiQueueItemKind {
    fn from(value: QueueItemKind) -> Self {
        match value {
            QueueItemKind::Movie { title, part } => Self::Movie { title, part },
            QueueItemKind::Episode {
                show_title,
                season_number,
                episode_number,
                end_episode_number,
                title,
            } => Self::Episode {
                show_title,
                season_number,
                episode_number,
                end_episode_number,
                title,
            },
            QueueItemKind::File { name } => Self::File { name },
        }
    }
}

/// Whether the list moves on to an item without the user picking it. Picking,
/// `next` and `previous` reach every item, except that shuffle skips `Never`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiPlaysOnItsOwn {
    /// The list goes on to it in every mode, as to a movie's next part.
    Always,
    /// Playing in order stops before it; repeating the list and shuffle take
    /// it. Another movie that happens to share the folder.
    WhenRepeatingOrShuffling,
    /// Only when picked: a trailer, a featurette, a sample.
    Never,
}

impl From<PlaysOnItsOwn> for FfiPlaysOnItsOwn {
    fn from(value: PlaysOnItsOwn) -> Self {
        match value {
            PlaysOnItsOwn::Always => Self::Always,
            PlaysOnItsOwn::WhenRepeatingOrShuffling => Self::WhenRepeatingOrShuffling,
            PlaysOnItsOwn::Never => Self::Never,
        }
    }
}

/// One item of the list as it is now.
#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiQueueItem {
    pub key: String,
    /// The file that plays this item, or would if it were opened now.
    pub source_id: Option<u64>,
    pub path: Option<String>,
    pub file_id: Option<u64>,
    pub kind: FfiQueueItemKind,
    pub plays_on_its_own: FfiPlaysOnItsOwn,
    pub duration_ms: Option<u64>,
    pub watched: bool,
    /// Where it would resume.
    pub position_ms: Option<u64>,
    pub source_available: bool,
    /// An episode's still or a movie's backdrop.
    pub still: Option<FfiArtRef>,
}

impl From<QueueEntryInfo> for FfiQueueItem {
    fn from(value: QueueEntryInfo) -> Self {
        Self {
            key: value.key,
            source_id: value.source_id,
            path: value.path,
            file_id: value.file_id,
            kind: value.kind.into(),
            plays_on_its_own: value.plays_on_its_own.into(),
            duration_ms: value.duration_ms,
            watched: value.watched,
            position_ms: value.position_ms,
            source_available: value.source_available,
            still: value.still.map(FfiArtRef::from),
        }
    }
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiQueueContents {
    /// Matches `FfiQueueState.revision` while the list has not changed.
    pub revision: u64,
    /// The open the list belongs to.
    pub open_id: u64,
    pub items: Vec<FfiQueueItem>,
}

impl From<QueueContentsInfo> for FfiQueueContents {
    fn from(value: QueueContentsInfo) -> Self {
        Self {
            revision: value.revision,
            open_id: value.open_id,
            items: value.items.into_iter().map(Into::into).collect(),
        }
    }
}

#[uniffi::export]
impl FfiPlayerSession {
    /// Opens `target` with the list around it and returns the `open_id` that
    /// states and positions carry.
    pub async fn play_target(
        &self,
        core: Arc<FfiCore>,
        target: FfiPlayTarget,
        start_at: FfiStartAt,
        paused: bool,
    ) -> Result<u64, FfiSourceError> {
        Ok(velox_core::play_target(
            &core.inner,
            &self.inner,
            target.into(),
            start_at.into(),
            paused,
        )
        .await?)
    }

    /// The list with the latest watch progress.
    ///
    /// Blocking work runs on the core's threads. Empty when nothing is open.
    /// Fails with `Closed` after the core is closed, or `Storage`.
    pub async fn queue_contents(
        &self,
        core: Arc<FfiCore>,
    ) -> Result<FfiQueueContents, FfiSourceError> {
        Ok(velox_core::queue_contents(&core.inner, &self.inner)
            .await?
            .into())
    }

    /// Plays the next item. With none, nothing happens. Takes over from an
    /// open still in progress. Returns at once; what happens arrives on the
    /// listener, as do failures to load the item. Fails only after `shutdown`.
    pub fn next(&self) -> Result<(), VeloxFfiError> {
        self.inner.next().map_err(session_error)
    }

    /// Plays the item before the current one (in shuffle, the one played
    /// before it). Otherwise like `next`.
    pub fn previous(&self) -> Result<(), VeloxFfiError> {
        self.inner.previous().map_err(session_error)
    }

    /// Plays the item with `key`. An unknown key does nothing. Otherwise like
    /// `next`.
    pub fn jump_to(&self, key: String) -> Result<(), VeloxFfiError> {
        self.inner.jump(key).map_err(session_error)
    }

    /// Moves an item to `index`, counted in the list after taking it out.
    /// Playback goes on. An unknown key does nothing. Returns at once; fails
    /// only after `shutdown`.
    pub fn move_queue_item(&self, key: String, index: u32) -> Result<(), VeloxFfiError> {
        self.inner
            .move_item(key, index as usize)
            .map_err(session_error)
    }

    /// Takes an item out of the list. Removing the one playing lets it play to
    /// its end. Otherwise like `move_queue_item`.
    pub fn remove_queue_item(&self, key: String) -> Result<(), VeloxFfiError> {
        self.inner.remove_item(key).map_err(session_error)
    }

    /// Sets how the list moves on. Kept for later lists too. Usable any time
    /// before `shutdown`; returns at once.
    pub fn set_queue_mode(&self, mode: FfiQueueMode) -> Result<(), VeloxFfiError> {
        self.inner
            .set_queue_mode(mode.into())
            .map_err(session_error)
    }

    /// Sets what happens when an item finishes. Like `set_queue_mode`.
    pub fn set_after_playback(&self, after: FfiAfterPlayback) -> Result<(), VeloxFfiError> {
        self.inner
            .set_after_playback(after.into())
            .map_err(session_error)
    }

    /// Sets or clears the sleep timer. A timer of minutes starts counting now.
    /// Zero minutes pauses at once. Like `set_queue_mode`.
    pub fn set_sleep_timer(&self, timer: FfiSleepTimer) -> Result<(), VeloxFfiError> {
        self.inner
            .set_sleep_timer(timer.into())
            .map_err(session_error)
    }

    /// Time left on a timer of minutes, as of now; `None` without one. Also
    /// pauses if the time is up and the pause has not happened yet. Returns at
    /// once, so a countdown on screen can ask every second.
    pub fn refresh_sleep_remaining(&self) -> Option<u64> {
        self.inner.refresh_sleep_timer();
        self.inner
            .state()
            .queue
            .and_then(|queue| queue.sleep_remaining_ms)
    }
}
