use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex, Weak};
use velox_metadata::parse_media_filename;
use velox_player::{
    AudioOutputMode, BarsState, Chapter, ConnectionLostKind, ConnectionState, EndFileReason,
    HdrType, HwDecodeMode, MediaTrack, MpvBridge, PlaybackStatus, PlayerConfig, PlayerError,
    PlayerErrorInfo, PlayerErrorKind, PlayerEvent, PlayerListener, PlayerPlatform, PlayerState,
    PropertyFormat, PropertyValue, SeekMode, SubtitleConfig, SubtitleRole, TrackType, VideoInfo,
};
use velox_protocol::ErrorCategory;
use velox_session::{
    OpenRequest, PlayerSession, SessionError, SessionOptions, StartAt, SubtitleLocation,
};

uniffi::setup_scaffolding!();

#[cfg(any(target_os = "android", feature = "kotlin-jni"))]
#[allow(clippy::all)]
mod kotlin_jni_scaffolding {
    include!(concat!(
        env!("OUT_DIR"),
        "/uniffi_bindgen_kotlin_jni.uniffi.rs"
    ));
}

pub mod adjust;
#[cfg(target_os = "android")]
mod android_jni;
pub mod library;
pub mod preview;
pub use preview::{FfiPreviewListener, FfiPreviewPicture, FfiPreviewPolicy, FfiPreviewUnavailable};
pub mod native_core;
pub mod quality;
pub mod rules;
pub mod storage;
pub mod subtitle_offers;
pub use native_core::{FfiOpenError, FfiQueueState};

/// Broad category of a protocol failure.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiErrorCategory {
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
}

impl From<ErrorCategory> for FfiErrorCategory {
    fn from(value: ErrorCategory) -> Self {
        match value {
            ErrorCategory::Io => FfiErrorCategory::Io,
            ErrorCategory::Unauthorized => FfiErrorCategory::Unauthorized,
            ErrorCategory::PermissionDenied => FfiErrorCategory::PermissionDenied,
            ErrorCategory::NotFound => FfiErrorCategory::NotFound,
            ErrorCategory::Unreachable => FfiErrorCategory::Unreachable,
            ErrorCategory::Timeout => FfiErrorCategory::Timeout,
            ErrorCategory::Interrupted => FfiErrorCategory::Interrupted,
            ErrorCategory::SourceChanged => FfiErrorCategory::SourceChanged,
            ErrorCategory::Unsupported => FfiErrorCategory::Unsupported,
            ErrorCategory::InvalidResponse => FfiErrorCategory::InvalidResponse,
            ErrorCategory::InvalidRange => FfiErrorCategory::InvalidRange,
            ErrorCategory::Transient => FfiErrorCategory::Transient,
            ErrorCategory::CertificateUntrusted => FfiErrorCategory::CertificateUntrusted,
            ErrorCategory::TooLarge => FfiErrorCategory::TooLarge,
        }
    }
}

/// Structured error returned to Swift and Kotlin.
#[derive(Debug, thiserror::Error, uniffi::Error)]
pub enum VeloxFfiError {
    #[error("invalid argument for {field}: {reason}")]
    InvalidArgument { field: String, reason: String },
    #[error("invalid state: {reason}")]
    InvalidState { reason: String },
    #[error("unsupported: {feature}")]
    Unsupported { feature: String },
    #[error("playback error ({kind:?}, code {code}): {detail}")]
    Playback {
        kind: FfiPlayerErrorKind,
        code: i64,
        detail: String,
    },
    #[error("protocol error ({category:?}): {detail}")]
    Protocol {
        category: FfiErrorCategory,
        detail: String,
    },
    #[error("I/O error: {detail}")]
    Io { detail: String },
    #[error("subtitle too large (limit {limit_bytes} bytes)")]
    SubtitleTooLarge { limit_bytes: u64 },
    #[error("session closed")]
    Closed,
    #[error("operation cancelled")]
    Cancelled,
    #[error("callback error: {detail}")]
    Callback { detail: String },
}

impl From<uniffi::UnexpectedUniFFICallbackError> for VeloxFfiError {
    fn from(error: uniffi::UnexpectedUniFFICallbackError) -> Self {
        VeloxFfiError::Callback {
            detail: error.to_string(),
        }
    }
}

fn panic_message(payload: Box<dyn std::any::Any + Send>) -> String {
    if let Some(message) = payload.downcast_ref::<&str>() {
        (*message).to_string()
    } else if let Some(message) = payload.downcast_ref::<String>() {
        message.clone()
    } else {
        "unknown panic".into()
    }
}

fn player_error(error: PlayerError) -> VeloxFfiError {
    match error {
        PlayerError::Bridge(detail) => VeloxFfiError::Playback {
            kind: FfiPlayerErrorKind::Other,
            code: 0,
            detail,
        },
        PlayerError::InvalidState(reason) => VeloxFfiError::InvalidState { reason },
        PlayerError::InvalidArgument(reason) => VeloxFfiError::InvalidArgument {
            field: "request".into(),
            reason,
        },
    }
}

fn session_error(error: SessionError) -> VeloxFfiError {
    match error {
        SessionError::InvalidArgument { field, reason } => VeloxFfiError::InvalidArgument {
            field: field.into(),
            reason,
        },
        SessionError::InvalidState(reason) => VeloxFfiError::InvalidState { reason },
        SessionError::Unsupported { feature } => VeloxFfiError::Unsupported { feature },
        SessionError::Player(error) => player_error(error),
        SessionError::Protocol(error) => VeloxFfiError::Protocol {
            category: error.category().into(),
            detail: error.to_string(),
        },
        SessionError::Proxy(error) => VeloxFfiError::Io {
            detail: error.to_string(),
        },
        SessionError::Io(detail) => VeloxFfiError::Io { detail },
        SessionError::SubtitleTooLarge { limit } => {
            VeloxFfiError::SubtitleTooLarge { limit_bytes: limit }
        }
        SessionError::Closed => VeloxFfiError::Closed,
        SessionError::Cancelled => VeloxFfiError::Cancelled,
    }
}

/// Parsed metadata extracted from a media filename.
#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiParsedFilename {
    pub clean_title: String,
    pub is_episode: bool,
    pub year: Option<u16>,
    pub season: Option<u32>,
    pub episode: Option<u32>,
    pub resolution: Option<String>,
    pub hdr_label: String,
    pub audio_label: Option<String>,
}

/// Parses a filename for title, episode, year, resolution, HDR and audio tags.
///
/// Pure function; safe to call from any thread and never blocks.
#[uniffi::export]
pub fn parse_filename(file_name: String) -> FfiParsedFilename {
    let parsed = parse_media_filename(&file_name);
    FfiParsedFilename {
        clean_title: parsed.clean_title,
        is_episode: matches!(parsed.kind, velox_model::MediaKind::Episode),
        year: parsed.year,
        season: parsed.season,
        episode: parsed.episode,
        resolution: parsed.resolution,
        hdr_label: format!("{:?}", parsed.hdr_format),
        audio_label: parsed.audio_tag.map(|t| format!("{t:?}")),
    }
}

/// Platform used for initial mpv option defaults.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiPlayerPlatform {
    Ios,
    Macos,
    Tvos,
    Android,
    Windows,
    Linux,
    HarmonyOs,
}

impl From<FfiPlayerPlatform> for PlayerPlatform {
    fn from(value: FfiPlayerPlatform) -> Self {
        match value {
            FfiPlayerPlatform::Ios => PlayerPlatform::Ios,
            FfiPlayerPlatform::Macos => PlayerPlatform::Macos,
            FfiPlayerPlatform::Tvos => PlayerPlatform::Tvos,
            FfiPlayerPlatform::Android => PlayerPlatform::Android,
            FfiPlayerPlatform::Windows => PlayerPlatform::Windows,
            FfiPlayerPlatform::Linux => PlayerPlatform::Linux,
            FfiPlayerPlatform::HarmonyOs => PlayerPlatform::HarmonyOs,
        }
    }
}

impl From<PlayerPlatform> for FfiPlayerPlatform {
    fn from(value: PlayerPlatform) -> Self {
        match value {
            PlayerPlatform::Ios => FfiPlayerPlatform::Ios,
            PlayerPlatform::Macos => FfiPlayerPlatform::Macos,
            PlayerPlatform::Tvos => FfiPlayerPlatform::Tvos,
            PlayerPlatform::Android => FfiPlayerPlatform::Android,
            PlayerPlatform::Windows => FfiPlayerPlatform::Windows,
            PlayerPlatform::Linux => FfiPlayerPlatform::Linux,
            PlayerPlatform::HarmonyOs => FfiPlayerPlatform::HarmonyOs,
        }
    }
}

/// Hardware decoding mode override.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiHwDecodeMode {
    AutoSafe,
    AutoCopySafe,
    SoftwareOnly,
    VideoToolbox,
    MediaCodecCopy,
    D3d11va,
}

impl From<FfiHwDecodeMode> for HwDecodeMode {
    fn from(value: FfiHwDecodeMode) -> Self {
        match value {
            FfiHwDecodeMode::AutoSafe => HwDecodeMode::AutoSafe,
            FfiHwDecodeMode::AutoCopySafe => HwDecodeMode::AutoCopySafe,
            FfiHwDecodeMode::SoftwareOnly => HwDecodeMode::SoftwareOnly,
            FfiHwDecodeMode::VideoToolbox => HwDecodeMode::VideoToolbox,
            FfiHwDecodeMode::MediaCodecCopy => HwDecodeMode::MediaCodecCopy,
            FfiHwDecodeMode::D3d11va => HwDecodeMode::D3d11va,
        }
    }
}

impl From<HwDecodeMode> for FfiHwDecodeMode {
    fn from(value: HwDecodeMode) -> Self {
        match value {
            HwDecodeMode::AutoSafe => FfiHwDecodeMode::AutoSafe,
            HwDecodeMode::AutoCopySafe => FfiHwDecodeMode::AutoCopySafe,
            HwDecodeMode::SoftwareOnly => FfiHwDecodeMode::SoftwareOnly,
            HwDecodeMode::VideoToolbox => FfiHwDecodeMode::VideoToolbox,
            HwDecodeMode::MediaCodecCopy => FfiHwDecodeMode::MediaCodecCopy,
            HwDecodeMode::D3d11va => FfiHwDecodeMode::D3d11va,
        }
    }
}

/// Speaker output mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiAudioOutputMode {
    Auto,
    Stereo,
    Passthrough,
}

impl From<FfiAudioOutputMode> for AudioOutputMode {
    fn from(value: FfiAudioOutputMode) -> Self {
        match value {
            FfiAudioOutputMode::Auto => AudioOutputMode::Auto,
            FfiAudioOutputMode::Stereo => AudioOutputMode::Stereo,
            FfiAudioOutputMode::Passthrough => AudioOutputMode::Passthrough,
        }
    }
}

impl From<AudioOutputMode> for FfiAudioOutputMode {
    fn from(value: AudioOutputMode) -> Self {
        match value {
            AudioOutputMode::Auto => FfiAudioOutputMode::Auto,
            AudioOutputMode::Stereo => FfiAudioOutputMode::Stereo,
            AudioOutputMode::Passthrough => FfiAudioOutputMode::Passthrough,
        }
    }
}

/// Counts of what a player has read from network sources. Numbers only.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SourceReadStats {
    pub bytes_read: u64,
    pub requests: u64,
    /// Reads given up on because the source was silent.
    pub timeouts: u64,
    /// Bytes read and dropped unused.
    pub wasted_bytes: u64,
    /// Longest read since the previous call, in milliseconds.
    pub slowest_ms: u64,
    pub reconnects: u64,
    pub reconnect_ms: u64,
    /// Bytes per second while reads were outstanding; zero while unknown.
    #[uniffi(default = 0)]
    pub speed: u64,
    /// Connections a file is being read over; zero for a source that only ever
    /// uses one.
    #[uniffi(default = 0)]
    pub lanes: u32,
    /// Bytes per second of each, the first connection first.
    #[uniffi(default = [])]
    pub lane_speeds: Vec<u64>,
    /// Total speed before and after the last extra connection was tried.
    #[uniffi(default = 0)]
    pub trial_before: u64,
    #[uniffi(default = 0)]
    pub trial_after: u64,
    /// Round trip to the server, measured while connecting.
    #[uniffi(default = 0)]
    pub rtt_ms: u64,
    /// How long playback last waited for data, in milliseconds.
    #[uniffi(default = 0)]
    pub waited_ms: u64,
}

/// Subtitle rendering configuration.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct FfiSubtitleConfig {
    pub font_family: String,
    pub font_size: u32,
    pub ass_override: bool,
    pub preferred_languages: Vec<String>,
}

impl From<FfiSubtitleConfig> for SubtitleConfig {
    fn from(value: FfiSubtitleConfig) -> Self {
        Self {
            font_family: value.font_family,
            font_size: value.font_size,
            ass_override: value.ass_override,
            preferred_languages: value.preferred_languages,
        }
    }
}

impl From<SubtitleConfig> for FfiSubtitleConfig {
    fn from(value: SubtitleConfig) -> Self {
        Self {
            font_family: value.font_family,
            font_size: value.font_size,
            ass_override: value.ass_override,
            preferred_languages: value.preferred_languages,
        }
    }
}

/// Complete player configuration passed to the session constructor or
/// `update_config`.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct FfiPlayerConfig {
    pub platform: FfiPlayerPlatform,
    pub hwdec: Option<FfiHwDecodeMode>,
    pub audio_mode: FfiAudioOutputMode,
    pub enable_hdr_passthrough: bool,
    /// Allows measuring each frame's peak. Apple platforms still leave it off
    /// while `enable_hdr_passthrough` is on.
    pub hdr_compute_peak: bool,
    pub cache_secs: u32,
    pub demuxer_max_bytes_mb: u32,
    pub preferred_audio_languages: Vec<String>,
    pub subtitle: FfiSubtitleConfig,
    /// Keep the tracks the user chooses for a show, movie or folder and the
    /// delays set for a file, and use them. Off keeps what is already stored.
    #[uniffi(default = true)]
    pub remember_tracks: bool,
    /// Draw with Metal where `libmpv` has it. iOS and macOS only, and only a
    /// session created with it reads it.
    #[uniffi(default = false)]
    pub prefer_metal: bool,
}

impl From<FfiPlayerConfig> for PlayerConfig {
    fn from(value: FfiPlayerConfig) -> Self {
        Self {
            platform: value.platform.into(),
            hwdec: value.hwdec.map(Into::into),
            audio_mode: value.audio_mode.into(),
            enable_hdr_passthrough: value.enable_hdr_passthrough,
            hdr_compute_peak: value.hdr_compute_peak,
            cache_secs: value.cache_secs,
            demuxer_max_bytes_mb: value.demuxer_max_bytes_mb,
            preferred_audio_languages: value.preferred_audio_languages,
            subtitle: value.subtitle.into(),
            remember_tracks: value.remember_tracks,
            prefer_metal: value.prefer_metal,
        }
    }
}

impl From<PlayerConfig> for FfiPlayerConfig {
    fn from(value: PlayerConfig) -> Self {
        Self {
            platform: value.platform.into(),
            hwdec: value.hwdec.map(Into::into),
            audio_mode: value.audio_mode.into(),
            enable_hdr_passthrough: value.enable_hdr_passthrough,
            hdr_compute_peak: value.hdr_compute_peak,
            cache_secs: value.cache_secs,
            demuxer_max_bytes_mb: value.demuxer_max_bytes_mb,
            preferred_audio_languages: value.preferred_audio_languages,
            subtitle: value.subtitle.into(),
            remember_tracks: value.remember_tracks,
            prefer_metal: value.prefer_metal,
        }
    }
}

/// Returns the platform's initial player configuration.
///
/// Pure function; safe to call from any thread and never blocks.
#[uniffi::export]
pub fn default_player_config(platform: FfiPlayerPlatform) -> FfiPlayerConfig {
    PlayerConfig::for_platform(platform.into()).into()
}

/// Property format requested from mpv.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiPropertyFormat {
    Flag,
    Int64,
    Double,
    String,
}

impl From<FfiPropertyFormat> for PropertyFormat {
    fn from(value: FfiPropertyFormat) -> Self {
        match value {
            FfiPropertyFormat::Flag => PropertyFormat::Flag,
            FfiPropertyFormat::Int64 => PropertyFormat::Int64,
            FfiPropertyFormat::Double => PropertyFormat::Double,
            FfiPropertyFormat::String => PropertyFormat::String,
        }
    }
}

impl From<PropertyFormat> for FfiPropertyFormat {
    fn from(value: PropertyFormat) -> Self {
        match value {
            PropertyFormat::Flag => FfiPropertyFormat::Flag,
            PropertyFormat::Int64 => FfiPropertyFormat::Int64,
            PropertyFormat::Double => FfiPropertyFormat::Double,
            PropertyFormat::String => FfiPropertyFormat::String,
        }
    }
}

/// Value of a changed mpv property.
#[derive(Debug, Clone, PartialEq, uniffi::Enum)]
pub enum FfiPropertyValue {
    Unavailable,
    Flag(bool),
    Int64(i64),
    Double(f64),
    Text(String),
}

impl From<FfiPropertyValue> for PropertyValue {
    fn from(value: FfiPropertyValue) -> Self {
        match value {
            FfiPropertyValue::Unavailable => PropertyValue::Unavailable,
            FfiPropertyValue::Flag(v) => PropertyValue::Flag(v),
            FfiPropertyValue::Int64(v) => PropertyValue::Int64(v),
            FfiPropertyValue::Double(v) => PropertyValue::Double(v),
            FfiPropertyValue::Text(v) => PropertyValue::Text(v),
        }
    }
}

/// Reason carried by an mpv `end-file` event.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiEndFileReason {
    Eof,
    Stop,
    Quit,
    Error,
    Redirect,
    Unknown,
}

impl From<FfiEndFileReason> for EndFileReason {
    fn from(value: FfiEndFileReason) -> Self {
        match value {
            FfiEndFileReason::Eof => EndFileReason::Eof,
            FfiEndFileReason::Stop => EndFileReason::Stop,
            FfiEndFileReason::Quit => EndFileReason::Quit,
            FfiEndFileReason::Error => EndFileReason::Error,
            FfiEndFileReason::Redirect => EndFileReason::Redirect,
            FfiEndFileReason::Unknown => EndFileReason::Unknown,
        }
    }
}

/// Raw mpv event forwarded from the native side.
#[derive(Debug, Clone, PartialEq, uniffi::Enum)]
pub enum FfiPlayerEvent {
    StartFile {
        entry_id: i64,
    },
    FileLoaded,
    Seek,
    PlaybackRestart,
    EndFile {
        entry_id: i64,
        reason: FfiEndFileReason,
        error_code: i64,
    },
    Shutdown,
}

impl From<FfiPlayerEvent> for PlayerEvent {
    fn from(value: FfiPlayerEvent) -> Self {
        match value {
            FfiPlayerEvent::StartFile { entry_id } => PlayerEvent::StartFile { entry_id },
            FfiPlayerEvent::FileLoaded => PlayerEvent::FileLoaded,
            FfiPlayerEvent::Seek => PlayerEvent::Seek,
            FfiPlayerEvent::PlaybackRestart => PlayerEvent::PlaybackRestart,
            FfiPlayerEvent::EndFile {
                entry_id,
                reason,
                error_code,
            } => PlayerEvent::EndFile {
                entry_id,
                reason: reason.into(),
                error_code,
            },
            FfiPlayerEvent::Shutdown => PlayerEvent::Shutdown,
        }
    }
}

/// Native mpv bridge implemented in Swift or Kotlin.
///
/// Methods may be called from any thread and must not require the caller to
/// hold UI locks. They may block while invoking libmpv; the Rust session never
/// holds its own locks while calling them.
#[uniffi::export(callback_interface)]
pub trait FfiMpvBridge: Send + Sync {
    /// Sets an mpv option before `initialize`.
    fn set_option(&self, name: String, value: String) -> Result<(), VeloxFfiError>;
    /// Sets a string property after `initialize`.
    fn set_property_string(&self, name: String, value: String) -> Result<(), VeloxFfiError>;
    /// Sets a boolean property after `initialize`.
    fn set_property_bool(&self, name: String, value: bool) -> Result<(), VeloxFfiError>;
    /// Sets a double property after `initialize`.
    fn set_property_double(&self, name: String, value: f64) -> Result<(), VeloxFfiError>;
    /// Executes an mpv command.
    fn command(&self, args: Vec<String>) -> Result<(), VeloxFfiError>;
    /// Calls `mpv_initialize` on the already-created handle.
    fn initialize(&self) -> Result<(), VeloxFfiError>;
    /// Registers a property observation after `initialize`.
    fn observe_property(
        &self,
        name: String,
        format: FfiPropertyFormat,
    ) -> Result<(), VeloxFfiError>;
    /// Executes `loadfile` with `mpv_command_ret` and returns
    /// `result["playlist_entry_id"]`.
    fn load_file(&self, args: Vec<String>) -> Result<i64, VeloxFfiError>;
    /// Reads a property as a string for the information panel.
    fn get_property_string(&self, name: String) -> Result<Option<String>, VeloxFfiError>;
}

fn bridge_call<T>(call: impl FnOnce() -> Result<T, VeloxFfiError>) -> Result<T, String> {
    match catch_unwind(AssertUnwindSafe(call)) {
        Ok(Ok(value)) => Ok(value),
        Ok(Err(error)) => Err(error.to_string()),
        Err(payload) => {
            let message = panic_message(payload);
            tracing::error!(%message, "native mpv bridge callback panicked");
            Err(format!("native mpv bridge callback panicked: {message}"))
        }
    }
}

struct BridgeAdapter(Box<dyn FfiMpvBridge>);

impl MpvBridge for BridgeAdapter {
    fn set_option(&self, name: &str, value: &str) -> Result<(), String> {
        bridge_call(|| self.0.set_option(name.into(), value.into()))
    }
    fn set_property_string(&self, name: &str, value: &str) -> Result<(), String> {
        bridge_call(|| self.0.set_property_string(name.into(), value.into()))
    }
    fn set_property_bool(&self, name: &str, value: bool) -> Result<(), String> {
        bridge_call(|| self.0.set_property_bool(name.into(), value))
    }
    fn set_property_double(&self, name: &str, value: f64) -> Result<(), String> {
        bridge_call(|| self.0.set_property_double(name.into(), value))
    }
    fn command(&self, args: &[String]) -> Result<(), String> {
        bridge_call(|| self.0.command(args.to_vec()))
    }
    fn initialize(&self) -> Result<(), String> {
        bridge_call(|| self.0.initialize())
    }
    fn observe_property(&self, name: &str, format: PropertyFormat) -> Result<(), String> {
        bridge_call(|| self.0.observe_property(name.into(), format.into()))
    }
    fn load_file(&self, args: &[String]) -> Result<i64, String> {
        bridge_call(|| self.0.load_file(args.to_vec()))
    }
    fn get_property_string(&self, name: &str) -> Result<Option<String>, String> {
        bridge_call(|| self.0.get_property_string(name.into()))
    }
}

/// Playback status for rendering.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiPlaybackStatus {
    Idle,
    Loading,
    Buffering,
    Playing,
    Paused,
    Ended,
    Error,
}

impl From<PlaybackStatus> for FfiPlaybackStatus {
    fn from(value: PlaybackStatus) -> Self {
        match value {
            PlaybackStatus::Idle => FfiPlaybackStatus::Idle,
            PlaybackStatus::Opening => FfiPlaybackStatus::Loading,
            PlaybackStatus::Loading => FfiPlaybackStatus::Loading,
            PlaybackStatus::Buffering => FfiPlaybackStatus::Buffering,
            PlaybackStatus::Playing => FfiPlaybackStatus::Playing,
            PlaybackStatus::Paused => FfiPlaybackStatus::Paused,
            PlaybackStatus::Ended => FfiPlaybackStatus::Ended,
            PlaybackStatus::Error => FfiPlaybackStatus::Error,
        }
    }
}

/// Media track type.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiTrackType {
    Video,
    Audio,
    Subtitle,
}

impl From<TrackType> for FfiTrackType {
    fn from(value: TrackType) -> Self {
        match value {
            TrackType::Video => FfiTrackType::Video,
            TrackType::Audio => FfiTrackType::Audio,
            TrackType::Subtitle => FfiTrackType::Subtitle,
        }
    }
}

/// Whether a subtitle track is primary or secondary.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiSubtitleRole {
    Primary,
    Secondary,
}

impl From<SubtitleRole> for FfiSubtitleRole {
    fn from(value: SubtitleRole) -> Self {
        match value {
            SubtitleRole::Primary => FfiSubtitleRole::Primary,
            SubtitleRole::Secondary => FfiSubtitleRole::Secondary,
        }
    }
}

/// Detected HDR format.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiHdrType {
    Sdr,
    Hdr10,
    Hdr10Plus,
    Hlg,
    DolbyVision,
}

impl From<HdrType> for FfiHdrType {
    fn from(value: HdrType) -> Self {
        match value {
            HdrType::Sdr => FfiHdrType::Sdr,
            HdrType::Hdr10 => FfiHdrType::Hdr10,
            HdrType::Hdr10Plus => FfiHdrType::Hdr10Plus,
            HdrType::Hlg => FfiHdrType::Hlg,
            HdrType::DolbyVision => FfiHdrType::DolbyVision,
        }
    }
}

/// Structured playback error category.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiPlayerErrorKind {
    SourceUnavailable,
    UnsupportedFormat,
    AudioOutput,
    VideoOutput,
    Interrupted,
    Other,
}

impl From<PlayerErrorKind> for FfiPlayerErrorKind {
    fn from(value: PlayerErrorKind) -> Self {
        match value {
            PlayerErrorKind::SourceUnavailable => FfiPlayerErrorKind::SourceUnavailable,
            PlayerErrorKind::UnsupportedFormat => FfiPlayerErrorKind::UnsupportedFormat,
            PlayerErrorKind::AudioOutput => FfiPlayerErrorKind::AudioOutput,
            PlayerErrorKind::VideoOutput => FfiPlayerErrorKind::VideoOutput,
            PlayerErrorKind::Interrupted => FfiPlayerErrorKind::Interrupted,
            PlayerErrorKind::Other => FfiPlayerErrorKind::Other,
        }
    }
}

/// Structured category for a lost remote source.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiConnectionLostKind {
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

impl From<ConnectionLostKind> for FfiConnectionLostKind {
    fn from(value: ConnectionLostKind) -> Self {
        match value {
            ConnectionLostKind::Io => FfiConnectionLostKind::Io,
            ConnectionLostKind::Unauthorized => FfiConnectionLostKind::Unauthorized,
            ConnectionLostKind::PermissionDenied => FfiConnectionLostKind::PermissionDenied,
            ConnectionLostKind::NotFound => FfiConnectionLostKind::NotFound,
            ConnectionLostKind::Unreachable => FfiConnectionLostKind::Unreachable,
            ConnectionLostKind::Timeout => FfiConnectionLostKind::Timeout,
            ConnectionLostKind::Interrupted => FfiConnectionLostKind::Interrupted,
            ConnectionLostKind::SourceChanged => FfiConnectionLostKind::SourceChanged,
            ConnectionLostKind::Unsupported => FfiConnectionLostKind::Unsupported,
            ConnectionLostKind::InvalidResponse => FfiConnectionLostKind::InvalidResponse,
            ConnectionLostKind::InvalidRange => FfiConnectionLostKind::InvalidRange,
            ConnectionLostKind::Transient => FfiConnectionLostKind::Transient,
            ConnectionLostKind::CertificateUntrusted => FfiConnectionLostKind::CertificateUntrusted,
            ConnectionLostKind::TooLarge => FfiConnectionLostKind::TooLarge,
            ConnectionLostKind::Other => FfiConnectionLostKind::Other,
        }
    }
}

/// Connection state shown by the UI while playing remote media.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum FfiConnectionState {
    Ok,
    Reconnecting {
        attempts: u32,
        buffered_left_ms: Option<u64>,
    },
    Lost {
        category: FfiConnectionLostKind,
        message: String,
    },
}

impl From<ConnectionState> for FfiConnectionState {
    fn from(value: ConnectionState) -> Self {
        match value {
            ConnectionState::Ok => FfiConnectionState::Ok,
            ConnectionState::Reconnecting {
                attempts,
                buffered_left_ms,
            } => FfiConnectionState::Reconnecting {
                attempts,
                buffered_left_ms,
            },
            ConnectionState::Lost { category, message } => FfiConnectionState::Lost {
                category: category.into(),
                message,
            },
        }
    }
}

/// Chapter entry.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiChapter {
    pub title: Option<String>,
    pub start_ms: u64,
}

impl From<Chapter> for FfiChapter {
    fn from(value: Chapter) -> Self {
        Self {
            title: value.title,
            start_ms: value.start_ms,
        }
    }
}

/// Video information for the current file.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct FfiVideoInfo {
    pub width: u32,
    pub height: u32,
    pub rotation: i32,
    pub fps: Option<f64>,
    pub hdr: FfiHdrType,
    /// The shape the picture is shown in: with the pixel shape and any cut,
    /// before rotation. Zero until the player says.
    pub display_width: u32,
    pub display_height: u32,
}

/// What is known about black bars in the current file's picture.
#[derive(Debug, Clone, Copy, PartialEq, uniffi::Enum)]
pub enum FfiBarsState {
    /// Nothing was looked for.
    Unknown,
    Finding,
    NotFound,
    /// The part of each side that is black, 0 to 1, of the picture as the
    /// file says to stand it, without the user's own rotation.
    Found {
        top: f64,
        bottom: f64,
        left: f64,
        right: f64,
    },
}

impl From<BarsState> for FfiBarsState {
    fn from(value: BarsState) -> Self {
        match value {
            BarsState::Unknown => Self::Unknown,
            BarsState::Finding => Self::Finding,
            BarsState::NotFound => Self::NotFound,
            BarsState::Found {
                top,
                bottom,
                left,
                right,
            } => Self::Found {
                top,
                bottom,
                left,
                right,
            },
        }
    }
}

impl From<VideoInfo> for FfiVideoInfo {
    fn from(value: VideoInfo) -> Self {
        Self {
            width: value.width,
            height: value.height,
            rotation: value.rotation,
            fps: value.fps,
            hdr: value.hdr.into(),
            display_width: value.display_width,
            display_height: value.display_height,
        }
    }
}

/// One audio, video, or subtitle track.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct FfiMediaTrack {
    pub id: i64,
    pub track_type: FfiTrackType,
    pub title: Option<String>,
    pub lang: Option<String>,
    pub codec: Option<String>,
    pub codec_profile: Option<String>,
    pub is_default: bool,
    pub is_forced: bool,
    pub is_selected: bool,
    pub is_external: bool,
    pub external_filename: Option<String>,
    pub channels: Option<u32>,
    pub channel_layout: Option<String>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub fps: Option<f64>,
    pub is_album_art: bool,
    pub hearing_impaired: bool,
    pub subtitle_role: Option<FfiSubtitleRole>,
    pub dolby_vision_profile: Option<u32>,
}

impl From<MediaTrack> for FfiMediaTrack {
    fn from(value: MediaTrack) -> Self {
        Self {
            id: value.id,
            track_type: value.track_type.into(),
            title: value.title,
            lang: value.lang,
            codec: value.codec,
            codec_profile: value.codec_profile,
            is_default: value.is_default,
            is_forced: value.is_forced,
            is_selected: value.is_selected,
            is_external: value.is_external,
            external_filename: value.external_filename,
            channels: value.channels,
            channel_layout: value.channel_layout,
            width: value.width,
            height: value.height,
            fps: value.fps,
            is_album_art: value.is_album_art,
            hearing_impaired: value.hearing_impaired,
            subtitle_role: value.subtitle_role.map(Into::into),
            dolby_vision_profile: value.dolby_vision_profile,
        }
    }
}

/// Structured playback error.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiPlayerErrorInfo {
    pub kind: FfiPlayerErrorKind,
    pub code: i64,
    pub message: String,
}

impl From<PlayerErrorInfo> for FfiPlayerErrorInfo {
    fn from(value: PlayerErrorInfo) -> Self {
        Self {
            kind: value.kind.into(),
            code: value.code,
            message: value.message,
        }
    }
}

/// Complete player state drawn by the native UI.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct FfiPlayerState {
    pub status: FfiPlaybackStatus,
    pub current_url: Option<String>,
    /// Which explicit open this state belongs to; the `open_*` functions
    /// return it. Retries, reloads, and queue moves keep it. Zero when nothing
    /// is open.
    pub open_id: u64,
    pub position_ms: u64,
    pub duration_ms: Option<u64>,
    pub buffered_ms: Option<u64>,
    /// While waiting for data, how much of the wait is still to go, from 1
    /// down to 0.
    #[uniffi(default = None)]
    pub refill: Option<f64>,
    pub paused: bool,
    pub seeking: bool,
    pub seekable: bool,
    pub title: Option<String>,
    pub speed: f64,
    pub volume: f64,
    pub is_muted: bool,
    pub chapters: Vec<FfiChapter>,
    pub current_chapter: Option<u32>,
    pub video: FfiVideoInfo,
    pub bars: FfiBarsState,
    pub audio_delay_ms: i64,
    pub subtitle_delay_ms: i64,
    pub secondary_subtitle_track_id: Option<i64>,
    pub hwdec_active: Option<String>,
    pub tracks: Vec<FfiMediaTrack>,
    pub active_audio_track_id: Option<i64>,
    pub active_subtitle_track_id: Option<i64>,
    pub error: Option<FfiPlayerErrorInfo>,
    pub connection: FfiConnectionState,
    /// `None` when nothing is queued.
    pub queue: Option<FfiQueueState>,
    /// Set when finding or connecting to the current item failed.
    pub open_error: Option<FfiOpenError>,
    /// False while video decoding is switched off.
    pub video_enabled: bool,
    pub picture: adjust::FfiPictureSettings,
    pub sound: adjust::FfiSoundSettings,
    pub subtitle_style: adjust::FfiSubtitleStyle,
    pub subtitle_placement: adjust::FfiSubtitlePlacement,
    /// The A-B loop. It runs once both ends are set.
    pub loop_start_ms: Option<u64>,
    pub loop_end_ms: Option<u64>,
    /// What the picture is drawn through (`metal` or `moltenvk`).
    #[uniffi(default = None)]
    pub gpu_context: Option<String>,
}

impl Default for FfiPlayerState {
    fn default() -> Self {
        PlayerState::default().into()
    }
}

impl From<PlayerState> for FfiPlayerState {
    fn from(value: PlayerState) -> Self {
        Self {
            status: value.status.into(),
            current_url: value.current_url,
            open_id: value.open_id,
            position_ms: value.position_ms,
            duration_ms: value.duration_ms,
            buffered_ms: value.buffered_ms,
            refill: value.refill,
            paused: value.paused,
            seeking: value.seeking,
            seekable: value.seekable,
            title: value.title,
            speed: value.speed,
            volume: value.volume,
            is_muted: value.is_muted,
            chapters: value.chapters.into_iter().map(Into::into).collect(),
            current_chapter: value.current_chapter,
            video: value.video.into(),
            bars: value.bars.into(),
            audio_delay_ms: value.audio_delay_ms,
            subtitle_delay_ms: value.subtitle_delay_ms,
            secondary_subtitle_track_id: value.secondary_subtitle_track_id,
            hwdec_active: value.hwdec_active,
            gpu_context: value.gpu_context,
            tracks: value.tracks.into_iter().map(Into::into).collect(),
            active_audio_track_id: value.active_audio_track_id,
            active_subtitle_track_id: value.active_subtitle_track_id,
            error: value.error.map(Into::into),
            connection: value.connection.into(),
            queue: value.queue.map(Into::into),
            open_error: value.open_error.map(Into::into),
            video_enabled: value.video_enabled,
            picture: value.picture.into(),
            sound: value.sound.into(),
            subtitle_style: value.subtitle_style.into(),
            subtitle_placement: value.subtitle_placement.into(),
            loop_start_ms: value.ab_loop.start_ms,
            loop_end_ms: value.ab_loop.end_ms,
        }
    }
}

/// Listener implemented natively in Swift or Kotlin.
///
/// All callbacks are delivered on the fixed `velox-events` thread, never on
/// the playback or UI thread. No Rust lock is held while a callback runs, so
/// callbacks may directly call any session method, including `stop`, `retry`,
/// `open_*`, and `shutdown`. States and positions are coalesced to the latest
/// value; each batch delivers the state before the position. A panic in a
/// callback is logged and does not wedge future notifications.
///
/// Do not wait synchronously for the main thread inside a callback: the main
/// thread may be waiting for the session, and closing stops waiting for a
/// running callback after a second.
#[uniffi::export(callback_interface)]
pub trait FfiPlayerListener: Send + Sync {
    /// Called when anything other than position/buffer changed.
    fn on_state_changed(&self, state: FfiPlayerState);
    /// Called at most every 250 ms and immediately on seek completion/pause.
    /// `open_id` identifies the explicit open that produced this position.
    fn on_position_changed(&self, position_ms: u64, buffered_ms: Option<u64>, open_id: u64);
}

struct SharedListener(Box<dyn FfiPlayerListener>);

#[derive(Default)]
struct EventQueueState {
    state: Option<FfiPlayerState>,
    position: Option<(u64, Option<u64>, u64)>,
    closing: bool,
}

/// The state without what changes only because time passes: a sleep timer
/// counting down is read with `refresh_sleep_remaining`.
fn without_countdown(mut state: FfiPlayerState) -> FfiPlayerState {
    if let Some(queue) = state.queue.as_mut() {
        queue.sleep_remaining_ms = queue.sleep_remaining_ms.map(|_| 0);
    }
    state.position_ms = 0;
    state.buffered_ms = None;
    state
}

struct ListenerAdapter {
    /// The last state passed on, as `without_countdown` leaves it.
    last: Mutex<Option<FfiPlayerState>>,
    _shared: Arc<SharedListener>,
    queue: Arc<(Mutex<EventQueueState>, Condvar)>,
}

impl ListenerAdapter {
    fn new(listener: Box<dyn FfiPlayerListener>) -> Self {
        let shared = Arc::new(SharedListener(listener));
        let queue = Arc::new((Mutex::new(EventQueueState::default()), Condvar::new()));
        let worker_shared = Arc::clone(&shared);
        let worker_queue = Arc::clone(&queue);
        let _ = std::thread::Builder::new()
            .name("velox-events".into())
            .spawn(move || event_loop(worker_shared, worker_queue));
        Self {
            last: Mutex::new(None),
            _shared: shared,
            queue,
        }
    }

    fn enqueue_state(&self, state: FfiPlayerState) {
        let (lock, cv) = &*self.queue;
        let mut queue = lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if queue.closing {
            return;
        }
        queue.state = Some(state);
        cv.notify_one();
    }

    fn enqueue_position(&self, position_ms: u64, buffered_ms: Option<u64>, open_id: u64) {
        let (lock, cv) = &*self.queue;
        let mut queue = lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if queue.closing {
            return;
        }
        queue.position = Some((position_ms, buffered_ms, open_id));
        cv.notify_one();
    }
}

impl Drop for ListenerAdapter {
    fn drop(&mut self) {
        let (lock, cv) = &*self.queue;
        let mut queue = lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        queue.closing = true;
        cv.notify_all();
    }
}

fn event_loop(shared: Arc<SharedListener>, queue: Arc<(Mutex<EventQueueState>, Condvar)>) {
    let (lock, cv) = &*queue;
    loop {
        let (state, position) = {
            let mut queue = lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
            loop {
                if queue.state.is_some() || queue.position.is_some() {
                    break (queue.state.take(), queue.position.take());
                }
                if queue.closing {
                    return;
                }
                queue = cv
                    .wait(queue)
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
            }
        };
        if let Some(state) = state {
            if let Err(payload) = catch_unwind(AssertUnwindSafe(|| {
                shared.0.on_state_changed(state);
            })) {
                let message = panic_message(payload);
                tracing::error!(%message, "native state listener panicked");
            }
        }
        if let Some((position_ms, buffered_ms, open_id)) = position {
            if let Err(payload) = catch_unwind(AssertUnwindSafe(|| {
                shared
                    .0
                    .on_position_changed(position_ms, buffered_ms, open_id);
            })) {
                let message = panic_message(payload);
                tracing::error!(%message, "native position listener panicked");
            }
        }
    }
}

impl PlayerListener for ListenerAdapter {
    fn on_state_changed(&self, state: &PlayerState) {
        let state: FfiPlayerState = state.clone().into();
        let counting = state
            .queue
            .as_ref()
            .is_some_and(|queue| queue.sleep_remaining_ms.is_some());
        if counting {
            let kept = without_countdown(state.clone());
            let mut last = self
                .last
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if last.as_ref() == Some(&kept) {
                return;
            }
            *last = Some(kept);
        } else {
            *self
                .last
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
        }
        self.enqueue_state(state);
    }

    fn on_position_changed(&self, position_ms: u64, buffered_ms: Option<u64>, open_id: u64) {
        self.enqueue_position(position_ms, buffered_ms, open_id);
    }
}

/// Where playback should start.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiStartAt {
    Resume,
    Beginning,
    Position { position_ms: u64 },
}

impl From<FfiStartAt> for StartAt {
    fn from(value: FfiStartAt) -> Self {
        match value {
            FfiStartAt::Resume => StartAt::Resume,
            FfiStartAt::Beginning => StartAt::Beginning,
            FfiStartAt::Position { position_ms } => StartAt::Position(position_ms),
        }
    }
}

/// Seek precision.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiSeekMode {
    /// Nearest keyframe, for dragging.
    Fast,
    /// Frame accurate, for release.
    Exact,
}

impl From<FfiSeekMode> for SeekMode {
    fn from(value: FfiSeekMode) -> Self {
        match value {
            FfiSeekMode::Fast => SeekMode::Fast,
            FfiSeekMode::Exact => SeekMode::Exact,
        }
    }
}

fn open_request(
    file_id: Option<u64>,
    title: Option<String>,
    start_at: FfiStartAt,
    paused: bool,
) -> OpenRequest {
    OpenRequest {
        file_id,
        title,
        start_at: start_at.into(),
        paused,
    }
}

/// Raw RGBA window frame captured directly from `libmpv`.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiRawScreenshot {
    pub width: u32,
    pub height: u32,
    pub stride: u32,
    pub data: Vec<u8>,
}

struct SessionEventSink(Weak<PlayerSession>);

impl velox_player::MpvEventSink for SessionEventSink {
    fn on_event(&self, event: PlayerEvent) {
        if let Some(session) = self.0.upgrade() {
            let _ = session.on_event(event);
        }
    }

    fn on_property_changed(&self, name: &str, value: PropertyValue) {
        if let Some(session) = self.0.upgrade() {
            let _ = session.on_property_changed(name, value);
        }
    }
}

/// Complete playback session exposed to Swift, Kotlin, and C#.
#[derive(uniffi::Object)]
pub struct FfiPlayerSession {
    inner: Arc<PlayerSession>,
    /// Set for a session that saves into the library.
    library: Option<Arc<velox_storage::VeloxDatabase>>,
    /// Present when this session owns a direct Rust `libmpv` C-ABI bridge.
    native_mpv: Option<Arc<velox_player::MpvCBridge>>,
    /// Keeps the weak-forwarding event sink alive for the lifetime of the session.
    _event_sink: Option<Arc<SessionEventSink>>,
}

impl Drop for FfiPlayerSession {
    fn drop(&mut self) {
        let _ = self.inner.close();
        if let Some(mpv) = &self.native_mpv {
            mpv.terminate();
        }
    }
}

#[uniffi::export]
impl FfiPlayerSession {
    /// Creates a session around a native mpv bridge.
    ///
    /// Each app should create exactly one session; it owns the shared local
    /// proxy. Thread-safe; may be called from any thread. Blocks while options
    /// are set, `mpv_initialize` runs, and property observations are
    /// registered. No proxy is started until a remote source or descriptor is
    /// used.
    #[uniffi::constructor]
    pub fn new(
        config: FfiPlayerConfig,
        bridge: Box<dyn FfiMpvBridge>,
        listener: Box<dyn FfiPlayerListener>,
        cache_dir: String,
    ) -> Result<Arc<Self>, VeloxFfiError> {
        let inner = PlayerSession::new(
            Arc::new(BridgeAdapter(bridge)),
            config.into(),
            Arc::new(ListenerAdapter::new(listener)),
            PathBuf::from(cache_dir),
        )
        .map_err(session_error)?;
        #[cfg(unix)]
        inner.set_bar_search(crate::preview::grabber_factory());
        Ok(Arc::new(Self {
            inner,
            library: None,
            native_mpv: None,
            _event_sink: None,
        }))
    }

    /// Creates a session backed directly by Rust's `libmpv` C-ABI bridge.
    ///
    /// Resolves `libmpv` symbols dynamically at runtime (`RTLD_DEFAULT` on
    /// Apple platforms, `libmpv.so` on Android/Linux/HarmonyOS, `libmpv-2.dll`
    /// on Windows), creates the mpv handle, sets optional `initial_wid`,
    /// initializes `PlayerSession`, and starts the Rust-owned `mpv_wait_event`
    /// thread. When `library` is `Some`, resume positions and playback progress
    /// are persisted into that library database.
    #[uniffi::constructor]
    #[allow(clippy::too_many_arguments)]
    pub fn new_native(
        config: FfiPlayerConfig,
        listener: Box<dyn FfiPlayerListener>,
        cache_dir: String,
        initial_wid: Option<i64>,
        debug_logs: bool,
        library: Option<Arc<library::FfiLibrary>>,
    ) -> Result<Arc<Self>, VeloxFfiError> {
        let mpv =
            velox_player::MpvCBridge::open_default(initial_wid, debug_logs).map_err(|detail| {
                VeloxFfiError::Playback {
                    kind: FfiPlayerErrorKind::Other,
                    code: 0,
                    detail,
                }
            })?;
        let player_config: PlayerConfig = config.into();
        if player_config.enable_hdr_passthrough {
            // mpv 0.40+ option: keep display target colorspace aligned with HDR
            // output; ignored safely on older libmpv builds.
            let _ = mpv.try_set_option("target-colorspace-hint-mode", "target");
        }
        let mut options = SessionOptions::new(player_config, PathBuf::from(cache_dir));
        let db = library.map(|lib| Arc::clone(&lib.db));
        if let Some(ref db) = db {
            options.progress_store = Arc::new(library::progress::DatabaseProgressStore::new(
                Arc::clone(db),
            ));
        }
        let bridge: Arc<dyn MpvBridge> = Arc::clone(&mpv) as Arc<dyn MpvBridge>;
        let inner = match PlayerSession::with_options(
            bridge,
            Arc::new(ListenerAdapter::new(listener)),
            options,
        ) {
            Ok(session) => session,
            Err(error) => {
                mpv.terminate();
                return Err(session_error(error));
            }
        };
        #[cfg(unix)]
        inner.set_bar_search(crate::preview::grabber_factory());
        let event_sink = Arc::new(SessionEventSink(Arc::downgrade(&inner)));
        mpv.start_event_loop(Arc::downgrade(&event_sink));
        Ok(Arc::new(Self {
            inner,
            library: db,
            native_mpv: Some(mpv),
            _event_sink: Some(event_sink),
        }))
    }

    /// Opens an absolute local path directly in mpv, bypassing the proxy.
    /// Returns the `open_id` carried by its states and positions, as do the
    /// other `open_*` methods.
    ///
    /// Thread-safe and non-blocking. Returns the new `open_id`; the file is
    /// opened and companion subtitles are added in the background.
    #[allow(clippy::too_many_arguments)]
    pub fn open_local(
        &self,
        path: String,
        file_id: Option<u64>,
        title: Option<String>,
        start_at: FfiStartAt,
        paused: bool,
    ) -> Result<u64, VeloxFfiError> {
        self.inner
            .open_local(path, open_request(file_id, title, start_at, paused))
            .map_err(session_error)
    }

    /// Opens an owned file descriptor. Each load duplicates it and passes
    /// `fd://` to mpv. On non-Unix returns `Unsupported`.
    ///
    /// Thread-safe. Validates the descriptor and returns the new `open_id`;
    /// the file is loaded in the background.
    #[allow(clippy::too_many_arguments)]
    pub fn open_fd(
        &self,
        fd: i32,
        file_id: Option<u64>,
        title: Option<String>,
        start_at: FfiStartAt,
        paused: bool,
    ) -> Result<u64, VeloxFfiError> {
        self.inner
            .open_fd(fd, open_request(file_id, title, start_at, paused))
            .map_err(session_error)
    }

    /// Opens an HTTP(S) URL through `HttpMediaSource` and the shared proxy.
    ///
    /// Thread-safe and non-blocking. Returns the new `open_id`; probing and
    /// loading happen in the background.
    #[allow(clippy::too_many_arguments)]
    pub fn open_url(
        &self,
        url: String,
        file_id: Option<u64>,
        title: Option<String>,
        start_at: FfiStartAt,
        paused: bool,
    ) -> Result<u64, VeloxFfiError> {
        self.inner
            .open_url(&url, open_request(file_id, title, start_at, paused))
            .map_err(session_error)
    }

    /// Adds a local external subtitle file. Text encodings other than UTF-8
    /// are converted into the session cache directory before `sub-add`. When
    /// `lang` or `title` is omitted, both are inferred from the filename.
    ///
    /// Thread-safe; may be called from any thread. Blocks on file I/O, cache
    /// pruning, and the native `command` call.
    pub fn add_subtitle_file(
        &self,
        path: String,
        title: Option<String>,
        lang: Option<String>,
        select: bool,
    ) -> Result<(), VeloxFfiError> {
        self.inner
            .add_subtitle(
                SubtitleLocation::LocalPath(PathBuf::from(path)),
                title,
                lang,
                select,
            )
            .map_err(session_error)
    }

    /// Adds an external subtitle read from an owned descriptor. `filename` is
    /// the display filename including extension; it determines the format,
    /// encoding hint, and inferred language/title when omitted. The bytes are
    /// converted to UTF-8 when needed and written under the cache directory.
    ///
    /// Thread-safe; may be called from any thread. Blocks on descriptor reads,
    /// cache writes, and the native `command` call.
    pub fn add_subtitle_fd(
        &self,
        fd: i32,
        filename: Option<String>,
        title: Option<String>,
        lang: Option<String>,
        select: bool,
    ) -> Result<(), VeloxFfiError> {
        self.inner
            .add_subtitle(SubtitleLocation::Fd { fd, filename }, title, lang, select)
            .map_err(session_error)
    }

    /// Adds an audio file beside the video and selects it. It stays with the
    /// item through reloads and retries. Fails, leaving the sound as it was,
    /// when the file cannot be opened or holds no audio. When `title` is
    /// omitted it is the file name without its extension.
    ///
    /// Thread-safe; may be called from any thread. Blocks until the player
    /// has answered.
    pub fn add_audio_file(
        &self,
        path: String,
        title: Option<String>,
        lang: Option<String>,
    ) -> Result<(), VeloxFfiError> {
        self.inner
            .add_audio(
                SubtitleLocation::LocalPath(PathBuf::from(path)),
                title,
                lang,
            )
            .map_err(session_error)
    }

    /// Like `add_audio_file`, from a descriptor the session takes ownership
    /// of. `filename` is the display filename.
    pub fn add_audio_fd(
        &self,
        fd: i32,
        filename: Option<String>,
        title: Option<String>,
        lang: Option<String>,
    ) -> Result<(), VeloxFfiError> {
        self.inner
            .add_audio(SubtitleLocation::Fd { fd, filename }, title, lang)
            .map_err(session_error)
    }

    /// Enables or disables video output while audio keeps playing. The
    /// setting persists across file changes.
    pub fn set_video_enabled(&self, enabled: bool) -> Result<(), VeloxFfiError> {
        self.inner.set_video_enabled(enabled).map_err(session_error)
    }

    /// Reopens the audio output for the active playback. Succeeds without a
    /// command when nothing is playing.
    pub fn reload_audio_output(&self) -> Result<(), VeloxFfiError> {
        self.inner.reload_audio_output().map_err(session_error)
    }

    /// Resumes playback; when ended, restarts from the beginning. After a
    /// failure it retries.
    ///
    /// Thread-safe; does not wait for the player.
    pub fn play(&self) -> Result<(), VeloxFfiError> {
        self.inner.play().map_err(session_error)
    }

    /// Pauses playback and saves progress.
    ///
    /// Thread-safe; does not wait for the player.
    pub fn pause(&self) -> Result<(), VeloxFfiError> {
        self.inner.pause().map_err(session_error)
    }

    /// Toggles play/pause.
    ///
    /// Thread-safe; does not wait for the player.
    pub fn toggle_play_pause(&self) -> Result<(), VeloxFfiError> {
        self.inner.toggle_play_pause().map_err(session_error)
    }

    /// Seeks to an absolute position.
    ///
    /// Thread-safe; does not wait for the player.
    pub fn seek_to(&self, position_ms: u64, mode: FfiSeekMode) -> Result<(), VeloxFfiError> {
        self.inner
            .seek_to(position_ms, mode.into())
            .map_err(session_error)
    }

    /// Seeks relative to the current position.
    ///
    /// Thread-safe; does not wait for the player.
    pub fn seek_relative(&self, delta_ms: i64, mode: FfiSeekMode) -> Result<(), VeloxFfiError> {
        self.inner
            .seek_relative(delta_ms, mode.into())
            .map_err(session_error)
    }

    /// Sets playback speed (0.25-4.0).
    ///
    /// Thread-safe; does not wait for the player.
    pub fn set_speed(&self, speed: f64) -> Result<(), VeloxFfiError> {
        self.inner.set_speed(speed).map_err(session_error)
    }

    /// Sets volume (0-130).
    ///
    /// Thread-safe; does not wait for the player.
    pub fn set_volume(&self, volume: f64) -> Result<(), VeloxFfiError> {
        self.inner.set_volume(volume).map_err(session_error)
    }

    /// Sets mute state.
    ///
    /// Thread-safe; does not wait for the player.
    pub fn set_muted(&self, muted: bool) -> Result<(), VeloxFfiError> {
        self.inner.set_muted(muted).map_err(session_error)
    }

    /// Selects an audio track by mpv track ID.
    ///
    /// Thread-safe; does not wait for the player.
    pub fn select_audio_track(&self, track_id: i64) -> Result<(), VeloxFfiError> {
        self.inner
            .select_audio_track(track_id)
            .map_err(session_error)
    }

    /// Selects the primary subtitle track, or disables subtitles with `None`.
    ///
    /// Thread-safe; does not wait for the player.
    pub fn select_subtitle_track(&self, track_id: Option<i64>) -> Result<(), VeloxFfiError> {
        self.inner
            .select_subtitle_track(track_id)
            .map_err(session_error)
    }

    /// Selects the secondary subtitle track, or disables it with `None`.
    ///
    /// Thread-safe; does not wait for the player.
    pub fn select_secondary_subtitle(&self, track_id: Option<i64>) -> Result<(), VeloxFfiError> {
        self.inner
            .select_secondary_subtitle(track_id)
            .map_err(session_error)
    }

    /// Forgets the tracks chosen for the show, movie or folder of the item
    /// playing. What plays now stays as it is, and delays stay with their
    /// files.
    ///
    /// Thread-safe; does not wait for the player.
    pub fn forget_track_choices(&self) -> Result<(), VeloxFfiError> {
        self.inner.forget_track_choices().map_err(session_error)
    }

    /// Sets audio delay in milliseconds.
    ///
    /// Thread-safe; does not wait for the player.
    pub fn set_audio_delay(&self, delay_ms: i64) -> Result<(), VeloxFfiError> {
        self.inner.set_audio_delay(delay_ms).map_err(session_error)
    }

    /// Sets primary subtitle delay in milliseconds.
    ///
    /// Thread-safe; does not wait for the player.
    pub fn set_subtitle_delay(&self, delay_ms: i64) -> Result<(), VeloxFfiError> {
        self.inner
            .set_subtitle_delay(delay_ms)
            .map_err(session_error)
    }

    /// Hides the primary and secondary subtitles for a while, keeping the
    /// selected tracks. A change of file, a stop and a reconnect show them
    /// again.
    ///
    /// Thread-safe; does not wait for the player.
    pub fn set_subtitles_hidden(&self, hidden: bool) -> Result<(), VeloxFfiError> {
        self.inner
            .set_subtitles_hidden(hidden)
            .map_err(session_error)
    }

    /// Seeks to the start of chapter `index` (0-based).
    ///
    /// Thread-safe; does not wait for the player.
    pub fn seek_to_chapter(&self, index: u32) -> Result<(), VeloxFfiError> {
        self.inner.seek_to_chapter(index).map_err(session_error)
    }

    /// Applies an updated configuration using property writes.
    ///
    /// Thread-safe; does not wait for the player.
    pub fn update_config(&self, config: FfiPlayerConfig) -> Result<(), VeloxFfiError> {
        self.inner
            .update_config(config.into())
            .map_err(session_error)
    }

    /// Retries the current source: the proxy skips its backoff and restarts its
    /// retry budget, and playback reloads from the preserved position if the player
    /// has already stopped. At the end it plays from the start.
    ///
    /// Thread-safe; does not block.
    pub fn retry(&self) -> Result<(), VeloxFfiError> {
        self.inner.retry().map_err(session_error)
    }

    /// Saves the current progress and waits at most two seconds for the
    /// background writer. Thread-safe; does not block on mpv.
    pub fn flush(&self) -> Result<(), VeloxFfiError> {
        self.inner.flush().map_err(session_error)
    }

    /// Saves progress without waiting for the background writer when the app
    /// enters the background. Thread-safe; does not block on mpv.
    pub fn on_background(&self) -> Result<(), VeloxFfiError> {
        self.inner.on_background().map_err(session_error)
    }

    /// Checks the proxy after returning to the foreground and reloads at the same
    /// position and paused state if the port changed. No-op for local playback.
    ///
    /// Thread-safe; does not block.
    pub fn on_foreground(&self) -> Result<(), VeloxFfiError> {
        self.inner.on_foreground().map_err(session_error)
    }

    /// Counts of what has been read from network sources, for diagnostics.
    /// Thread-safe; does not block.
    pub fn source_read_stats(&self) -> SourceReadStats {
        let stats = self.inner.read_stats();
        SourceReadStats {
            bytes_read: stats.bytes_read,
            requests: stats.requests,
            timeouts: stats.timeouts,
            wasted_bytes: stats.wasted_bytes,
            slowest_ms: stats.slowest_ms,
            reconnects: stats.reconnects,
            reconnect_ms: stats.reconnect_ms,
            speed: stats.speed,
            lanes: stats.link.lanes,
            lane_speeds: stats.link.lane_speeds[..stats.link.lanes as usize].to_vec(),
            trial_before: stats.link.trial_before,
            trial_after: stats.link.trial_after,
            rtt_ms: stats.link.rtt_ms,
            waited_ms: self.inner.last_wait_ms(),
        }
    }

    /// Notifies the session that the network changed so pending retries skip
    /// their backoff wait. Thread-safe; non-blocking.
    pub fn on_network_changed(&self) {
        self.inner.on_network_changed();
    }

    /// Stops playback, clears the queue, and saves progress. Returns once the
    /// progress has been written.
    ///
    /// Thread-safe.
    pub fn stop(&self) -> Result<(), VeloxFfiError> {
        self.inner.stop().map_err(session_error)?;
        // So the progress is there to read as soon as this returns. Bounded by
        // the flush timeout.
        let _ = self.inner.flush();
        Ok(())
    }

    /// Closes the session and stops background workers. Idempotent. Thread-safe;
    /// blocks up to the flush timeout on the final progress write.
    ///
    /// Named `shutdown` because UniFFI 0.28 generates a Kotlin
    /// `AutoCloseable.close()` on every object, which would collide with an
    /// exported `close`. Kotlin callers may also use that generated `close()`
    /// (it releases the handle and runs the same shutdown via `Drop`).
    pub fn shutdown(&self) -> Result<(), VeloxFfiError> {
        let result = self.inner.close().map_err(session_error);
        if let Some(mpv) = &self.native_mpv {
            mpv.terminate();
        }
        result
    }

    /// Attaches a native window/surface handle (`wid`) at runtime on a session
    /// created with `new_native`.
    pub fn attach_window(
        &self,
        wid: i64,
        vo: Option<String>,
        force_window: bool,
    ) -> Result<(), VeloxFfiError> {
        if let Some(mpv) = &self.native_mpv {
            return mpv
                .attach_window(wid, vo.as_deref(), force_window)
                .map_err(|detail| VeloxFfiError::Playback {
                    kind: FfiPlayerErrorKind::Other,
                    code: 0,
                    detail,
                });
        }
        Err(VeloxFfiError::Unsupported {
            feature: "attach_window requires new_native session".into(),
        })
    }

    /// Detaches the native surface cleanly (`vo = null`, `wid = 0`) on a
    /// session created with `new_native`.
    pub fn detach_window(&self) -> Result<(), VeloxFfiError> {
        if let Some(mpv) = &self.native_mpv {
            return mpv
                .detach_window()
                .map_err(|detail| VeloxFfiError::Playback {
                    kind: FfiPlayerErrorKind::Other,
                    code: 0,
                    detail,
                });
        }
        Err(VeloxFfiError::Unsupported {
            feature: "detach_window requires new_native session".into(),
        })
    }

    /// Returns mpv's `display-swapchain` (`IDXGISwapChain*` pointer on Windows
    /// `--d3d11-output-mode=composition`, mpv 0.41+) for binding to WinUI 3
    /// `SwapChainPanel`.
    pub fn display_swapchain(&self) -> Result<i64, VeloxFfiError> {
        if let Some(mpv) = &self.native_mpv {
            return mpv
                .display_swapchain()
                .map_err(|detail| VeloxFfiError::Playback {
                    kind: FfiPlayerErrorKind::Other,
                    code: 0,
                    detail,
                });
        }
        Err(VeloxFfiError::Unsupported {
            feature: "display_swapchain requires new_native session".into(),
        })
    }

    /// Updates `d3d11-composition-size` in physical pixels for Windows
    /// DirectComposition (`SwapChainPanel`) HDR output.
    pub fn set_d3d11_composition_size(
        &self,
        width_px: u32,
        height_px: u32,
    ) -> Result<(), VeloxFfiError> {
        if let Some(mpv) = &self.native_mpv {
            return mpv
                .set_d3d11_composition_size(width_px, height_px)
                .map_err(|detail| VeloxFfiError::Playback {
                    kind: FfiPlayerErrorKind::Other,
                    code: 0,
                    detail,
                });
        }
        Err(VeloxFfiError::Unsupported {
            feature: "set_d3d11_composition_size requires new_native session".into(),
        })
    }

    /// Captures the last presented window frame via `screenshot-raw window rgba`
    /// on a session created with `new_native`.
    pub fn screenshot_raw_window(&self) -> Result<FfiRawScreenshot, VeloxFfiError> {
        if let Some(mpv) = &self.native_mpv {
            let shot = mpv
                .screenshot_raw_window()
                .map_err(|detail| VeloxFfiError::Playback {
                    kind: FfiPlayerErrorKind::Other,
                    code: 0,
                    detail,
                })?;
            return Ok(FfiRawScreenshot {
                width: shot.width,
                height: shot.height,
                stride: shot.stride,
                data: shot.data,
            });
        }
        Err(VeloxFfiError::Unsupported {
            feature: "screenshot_raw_window requires new_native session".into(),
        })
    }

    /// Forwards an mpv property change from the native event thread.
    /// Thread-safe; listener callbacks are queued to the `velox-events` thread
    /// and never run on the calling thread.
    pub fn on_property_changed(
        &self,
        name: String,
        value: FfiPropertyValue,
    ) -> Result<(), VeloxFfiError> {
        self.inner
            .on_property_changed(&name, value.into())
            .map_err(session_error)
    }

    /// Forwards an mpv event from the native event thread. Thread-safe;
    /// listener callbacks are queued to the `velox-events` thread and never run
    /// on the calling thread.
    pub fn on_event(&self, event: FfiPlayerEvent) -> Result<(), VeloxFfiError> {
        self.inner.on_event(event.into()).map_err(session_error)
    }

    /// Returns the current state snapshot. Thread-safe; non-blocking except for
    /// a brief internal lock.
    pub fn state(&self) -> FfiPlayerState {
        self.inner.state().into()
    }

    /// Reads a property as a string for the information panel. Thread-safe;
    /// may be called from any thread. Blocks on the native bridge.
    pub fn get_property_string(&self, name: String) -> Result<Option<String>, VeloxFfiError> {
        self.inner.get_property_string(&name).map_err(session_error)
    }
}

#[cfg(test)]
mod tests;
