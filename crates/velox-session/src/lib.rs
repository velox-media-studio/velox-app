//! Complete playback session service for Velox.

pub mod progress;
pub mod session;
pub mod subtitles;

pub use progress::{InMemoryProgressStore, ProgressSample, ProgressStore};
pub use session::{
    Clock, ManualClock, MediaHold, MediaLocation, OpenRequest, PendingOpen, PlayerSession,
    PlayingMark, SessionError, SessionOptions, StartAt, SubtitleLocation, SystemClock,
};
pub use subtitles::{
    classify_subtitle_suffix, is_subtitle_extension, preferred_language, scan_companion_subtitles,
    subtitle_language_matches, CompanionSubtitle, SubtitleTagInfo, MAX_COMPANION_SUBTITLES,
    MAX_SUBTITLE_CACHE_BYTES, MAX_TEXT_SUBTITLE_BYTES,
};

#[cfg(test)]
mod tests;
