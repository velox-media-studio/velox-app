//! Core playback state machine, configuration, and native mpv bridge contract.

pub mod config;
pub mod controller;
pub mod state;

pub use config::{
    default_platform, platform_defaults, AudioOutputMode, HwDecodeMode, PlayerConfig,
    PlayerPlatform, SubtitleConfig,
};
pub use controller::{
    EndFileReason, LoadRequest, MpvBridge, PlaybackController, PlaybackSnapshot, PlayerError,
    PlayerEvent, PlayerListener, PropertyFormat, PropertyValue, SeekMode, OBSERVED_PROPERTIES,
};
pub use state::{
    derive_state, error_from_mpv, mpv_error_text, player_error_kind, Chapter, ConnectionLostKind,
    ConnectionState, HdrType, MediaTrack, PlaybackPhase, PlaybackStatus, PlayerErrorInfo,
    PlayerErrorKind, PlayerState, RawPlayerState, RawVideoParams, SubtitleRole, TrackType,
    VideoInfo,
};

#[cfg(test)]
mod tests;
