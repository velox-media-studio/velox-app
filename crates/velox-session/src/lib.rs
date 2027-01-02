//! Complete playback session service for Velox.

pub mod core;
pub mod progress;
pub mod queue;
pub mod session;
pub mod shader_cache;
pub(crate) mod shell;
pub mod subtitles;

pub use core::types::{Recalled, TrackWrite};
pub use progress::{InMemoryProgressStore, ProgressSample, ProgressStore};
pub use queue::{PlaysOnItsOwn, QueueContents, QueueEntry, QueueItem, QueueStart};
pub use session::{
    Clock, MakePlaybackWatch, ManualClock, MediaHold, MediaLocation, MediaResolver, OpenRequest,
    PendingOpen, PlaybackWatch, PlayerSession, PlayingMark, ResolvedMedia, SessionError,
    SessionOptions, StartAt, SubtitleLocation, SubtitleOffer, SystemClock, TrackMemory,
};
pub use shell::preview::{PreviewPolicy, PreviewSetup};
pub use subtitles::{
    classify_subtitle_suffix, is_subtitle_extension, match_companion_subtitles,
    match_companion_subtitles_limited, preferred_language, scan_companion_subtitles,
    subtitle_language_matches, CompanionEntry, CompanionMatch, CompanionProvider,
    CompanionSubtitle, ReadPace, SkipReason, SkippedCompanionSubtitle, SubtitleTagInfo,
    MAX_AUTO_BITMAP_SUBTITLE_BYTES, MAX_BITMAP_SUBTITLE_BYTES, MAX_COMPANION_SUBTITLES,
    MAX_NETWORK_TEXT_SUBTITLE_BYTES, MAX_SUBTITLE_CACHE_BYTES, MAX_SUBTITLE_PAIR_BYTES,
    MAX_TEXT_SUBTITLE_BYTES,
};
pub use velox_player::{
    AbLoop, AudioDetails, BarsState, Deinterlace, PictureSettings, PlaybackDetails, SoundSettings,
    SubtitleBackground, SubtitlePlacement, SubtitleStyle, VideoDetails, VideoFit, EQUALIZER_BANDS,
};
pub use velox_player::{
    AfterPlayback, OpenErrorCategory, OpenErrorInfo, QueueMode, QueueState, SleepTimer,
};
pub use velox_preview::bars;
#[cfg(unix)]
pub use velox_preview::CFrameGrabberFactory;
pub use velox_preview::{
    FrameGrabber, GrabError, GrabOptions, GrabRequest, GrabbedFrame, GrabberFactory, GrabberInfo,
    PreviewCache, PreviewEvent, PreviewIdentity, PreviewInput, PreviewListener, UnavailableReason,
};
pub use velox_protocol::source::BoxFuture;

#[cfg(test)]
pub(crate) mod tests;
