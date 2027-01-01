//! Player configuration, public playback state, and the native mpv bridge contract.

pub mod adjust;
pub mod bridge;
pub mod config;
pub mod mpv_c;
pub mod mpv_log;
pub mod state;

pub use adjust::{
    needs_light_rendering, placed_properties, AbLoop, AudioDetails, Deinterlace, FilterCommand,
    PictureSettings, PlaybackDetails, SoundSettings, SubtitleBackground, SubtitlePlacement,
    SubtitleStyle, VideoDetails, VideoFit, EQUALIZER_BANDS, LIGHT_RENDERING,
};
pub use bridge::{
    EndFileReason, MpvBridge, PlayerError, PlayerEvent, PlayerListener, PropertyFormat,
    PropertyValue, SeekMode,
};
pub use config::{
    default_platform, linux_wayland_hdr_options, linux_x11_options, platform_defaults,
    AudioOutputMode, HwDecodeMode, PlayerConfig, PlayerPlatform, SubtitleConfig,
};
pub use mpv_c::{MpvCBridge, MpvEventSink, RawScreenshot};
pub use state::{
    derive_video_info, ended_far_from_duration, error_from_mpv, mpv_error_text, parse_chapter_list,
    parse_display_size, parse_track_list, parse_video_params, player_error_kind,
    same_non_progress_state, selected_audio, selected_secondary_subtitle, selected_subtitle,
    AfterPlayback, BarsState, Chapter, ConnectionLostKind, ConnectionState, HdrType, MediaTrack,
    OpenErrorCategory, OpenErrorInfo, PlaybackStatus, PlayerErrorInfo, PlayerErrorKind,
    PlayerState, QueueMode, QueueState, RawVideoParams, SleepTimer, SubtitleRole, TrackType,
    VideoInfo,
};
