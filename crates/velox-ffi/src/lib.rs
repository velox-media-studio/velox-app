use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex};
use velox_metadata::parse_media_filename;
use velox_player::{
    AudioOutputMode, Chapter, ConnectionLostKind, ConnectionState, EndFileReason, HdrType,
    HwDecodeMode, MediaTrack, MpvBridge, PlaybackStatus, PlayerConfig, PlayerError,
    PlayerErrorInfo, PlayerErrorKind, PlayerEvent, PlayerListener, PlayerPlatform, PlayerState,
    PropertyFormat, PropertyValue, SeekMode, SubtitleConfig, SubtitleRole, TrackType, VideoInfo,
};
use velox_protocol::ErrorCategory;
use velox_session::{OpenRequest, PlayerSession, SessionError, StartAt, SubtitleLocation};

uniffi::setup_scaffolding!();

mod library;
// The directory is `core`; the module name avoids shadowing the `core` crate.
#[path = "core/mod.rs"]
mod native_core;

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
    Android,
    Windows,
    Linux,
}

impl From<FfiPlayerPlatform> for PlayerPlatform {
    fn from(value: FfiPlayerPlatform) -> Self {
        match value {
            FfiPlayerPlatform::Ios => PlayerPlatform::Ios,
            FfiPlayerPlatform::Macos => PlayerPlatform::Macos,
            FfiPlayerPlatform::Android => PlayerPlatform::Android,
            FfiPlayerPlatform::Windows => PlayerPlatform::Windows,
            FfiPlayerPlatform::Linux => PlayerPlatform::Linux,
        }
    }
}

impl From<PlayerPlatform> for FfiPlayerPlatform {
    fn from(value: PlayerPlatform) -> Self {
        match value {
            PlayerPlatform::Ios => FfiPlayerPlatform::Ios,
            PlayerPlatform::Macos => FfiPlayerPlatform::Macos,
            PlayerPlatform::Android => FfiPlayerPlatform::Android,
            PlayerPlatform::Windows => FfiPlayerPlatform::Windows,
            PlayerPlatform::Linux => FfiPlayerPlatform::Linux,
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
    pub hdr_compute_peak: bool,
    pub cache_secs: u32,
    pub demuxer_max_bytes_mb: u32,
    pub preferred_audio_languages: Vec<String>,
    pub subtitle: FfiSubtitleConfig,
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
}

impl From<VideoInfo> for FfiVideoInfo {
    fn from(value: VideoInfo) -> Self {
        Self {
            width: value.width,
            height: value.height,
            rotation: value.rotation,
            fps: value.fps,
            hdr: value.hdr.into(),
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
    /// The explicit open that produced this state; zero when nothing is open.
    pub open_id: u64,
    pub position_ms: u64,
    pub duration_ms: Option<u64>,
    pub buffered_ms: Option<u64>,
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
    pub audio_delay_ms: i64,
    pub subtitle_delay_ms: i64,
    pub secondary_subtitle_track_id: Option<i64>,
    pub hwdec_active: Option<String>,
    pub tracks: Vec<FfiMediaTrack>,
    pub active_audio_track_id: Option<i64>,
    pub active_subtitle_track_id: Option<i64>,
    pub error: Option<FfiPlayerErrorInfo>,
    pub connection: FfiConnectionState,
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
            audio_delay_ms: value.audio_delay_ms,
            subtitle_delay_ms: value.subtitle_delay_ms,
            secondary_subtitle_track_id: value.secondary_subtitle_track_id,
            hwdec_active: value.hwdec_active,
            tracks: value.tracks.into_iter().map(Into::into).collect(),
            active_audio_track_id: value.active_audio_track_id,
            active_subtitle_track_id: value.active_subtitle_track_id,
            error: value.error.map(Into::into),
            connection: value.connection.into(),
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

struct ListenerAdapter {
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

/// Complete playback session exposed to Swift and Kotlin.
#[derive(uniffi::Object)]
pub struct FfiPlayerSession {
    inner: Arc<PlayerSession>,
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
        Ok(Arc::new(Self { inner }))
    }

    /// Opens an absolute local path directly in mpv, bypassing the proxy.
    /// Returns the `open_id` carried by its states and positions, as do the
    /// other `open_*` methods.
    ///
    /// Thread-safe; may be called from any thread. Blocks only while calling
    /// the native `load_file`; companion subtitles are scanned and added in
    /// the background after the file loads.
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
    /// `fdclose://` to mpv. On non-Unix returns `Unsupported`.
    ///
    /// Thread-safe; may be called from any thread. Blocks while validating the
    /// descriptor and calling the native `load_file`.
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
    /// Thread-safe; may be called from any thread. Blocks on the URL probe
    /// request, proxy registration, and the native `load_file`.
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

    /// Resumes playback; when ended, restarts from the beginning.
    ///
    /// Thread-safe; may be called from any thread. Blocks on bridge calls.
    pub fn play(&self) -> Result<(), VeloxFfiError> {
        self.inner.play().map_err(session_error)
    }

    /// Pauses playback and saves progress.
    ///
    /// Thread-safe; may be called from any thread. Blocks on the bridge
    /// property write.
    pub fn pause(&self) -> Result<(), VeloxFfiError> {
        self.inner.pause().map_err(session_error)
    }

    /// Toggles play/pause. Thread-safe; blocks on bridge calls.
    pub fn toggle_play_pause(&self) -> Result<(), VeloxFfiError> {
        self.inner.toggle_play_pause().map_err(session_error)
    }

    /// Seeks to an absolute position. Thread-safe; blocks on the bridge
    /// command.
    pub fn seek_to(&self, position_ms: u64, mode: FfiSeekMode) -> Result<(), VeloxFfiError> {
        self.inner
            .seek_to(position_ms, mode.into())
            .map_err(session_error)
    }

    /// Seeks relative to the current position. Thread-safe; blocks on the
    /// bridge command.
    pub fn seek_relative(&self, delta_ms: i64, mode: FfiSeekMode) -> Result<(), VeloxFfiError> {
        self.inner
            .seek_relative(delta_ms, mode.into())
            .map_err(session_error)
    }

    /// Sets playback speed (0.25-4.0). Thread-safe; blocks on the bridge
    /// property write.
    pub fn set_speed(&self, speed: f64) -> Result<(), VeloxFfiError> {
        self.inner.set_speed(speed).map_err(session_error)
    }

    /// Sets volume (0-130). Thread-safe; blocks on the bridge property write.
    pub fn set_volume(&self, volume: f64) -> Result<(), VeloxFfiError> {
        self.inner.set_volume(volume).map_err(session_error)
    }

    /// Sets mute state. Thread-safe; blocks on the bridge property write.
    pub fn set_muted(&self, muted: bool) -> Result<(), VeloxFfiError> {
        self.inner.set_muted(muted).map_err(session_error)
    }

    /// Selects an audio track by mpv track ID. Thread-safe; blocks on the
    /// bridge property write.
    pub fn select_audio_track(&self, track_id: i64) -> Result<(), VeloxFfiError> {
        self.inner
            .select_audio_track(track_id)
            .map_err(session_error)
    }

    /// Selects the primary subtitle track, or disables subtitles with `None`.
    /// Thread-safe; blocks on the bridge property write.
    pub fn select_subtitle_track(&self, track_id: Option<i64>) -> Result<(), VeloxFfiError> {
        self.inner
            .select_subtitle_track(track_id)
            .map_err(session_error)
    }

    /// Selects the secondary subtitle track, or disables it with `None`.
    /// Thread-safe; blocks on the bridge property write.
    pub fn select_secondary_subtitle(&self, track_id: Option<i64>) -> Result<(), VeloxFfiError> {
        self.inner
            .select_secondary_subtitle(track_id)
            .map_err(session_error)
    }

    /// Sets audio delay in milliseconds. Thread-safe; blocks on the bridge
    /// property write.
    pub fn set_audio_delay(&self, delay_ms: i64) -> Result<(), VeloxFfiError> {
        self.inner.set_audio_delay(delay_ms).map_err(session_error)
    }

    /// Sets primary subtitle delay in milliseconds. Thread-safe; blocks on the
    /// bridge property write.
    pub fn set_subtitle_delay(&self, delay_ms: i64) -> Result<(), VeloxFfiError> {
        self.inner
            .set_subtitle_delay(delay_ms)
            .map_err(session_error)
    }

    /// Seeks to the start of chapter `index` (0-based). Thread-safe; blocks on
    /// the bridge command.
    pub fn seek_to_chapter(&self, index: u32) -> Result<(), VeloxFfiError> {
        self.inner.seek_to_chapter(index).map_err(session_error)
    }

    /// Applies an updated configuration using property writes. Thread-safe;
    /// blocks on the bridge.
    pub fn update_config(&self, config: FfiPlayerConfig) -> Result<(), VeloxFfiError> {
        self.inner
            .update_config(config.into())
            .map_err(session_error)
    }

    /// Retries the current source: asks the proxy to skip backoff and restart
    /// its retry budget, and reloads from the preserved position if mpv has
    /// already stopped.
    ///
    /// Thread-safe; may be called from any thread. Blocks on the proxy and the
    /// native `load_file` only when a reload is required.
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

    /// Re-probes the proxy after returning to foreground and reloads at the
    /// same position and paused state if the port changed. No-op for local
    /// playback. Thread-safe; blocks on the probe and possible reload.
    pub fn on_foreground(&self) -> Result<(), VeloxFfiError> {
        self.inner.on_foreground().map_err(session_error)
    }

    /// Notifies the session that the network changed so pending retries skip
    /// their backoff wait. Thread-safe; non-blocking.
    pub fn on_network_changed(&self) {
        self.inner.on_network_changed();
    }

    /// Stops playback, unregisters the proxy token, saves progress, and waits
    /// up to two seconds for the final write. Thread-safe; blocks on the
    /// bridge stop command.
    pub fn stop(&self) -> Result<(), VeloxFfiError> {
        self.inner.stop().map_err(session_error)
    }

    /// Closes the session and stops background workers. Idempotent. Thread-safe;
    /// blocks up to the flush timeout on the final progress write.
    ///
    /// Named `shutdown` because UniFFI 0.28 generates a Kotlin
    /// `AutoCloseable.close()` on every object, which would collide with an
    /// exported `close`. Kotlin callers may also use that generated `close()`
    /// (it releases the handle and runs the same shutdown via `Drop`).
    pub fn shutdown(&self) -> Result<(), VeloxFfiError> {
        self.inner.close().map_err(session_error)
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
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    struct PanicOnceListener {
        calls: AtomicUsize,
    }

    impl FfiPlayerListener for PanicOnceListener {
        fn on_state_changed(&self, _state: FfiPlayerState) {
            let call = self.calls.fetch_add(1, Ordering::SeqCst);
            if call == 0 {
                panic!("native listener failure");
            }
        }
        fn on_position_changed(&self, _position_ms: u64, _buffered_ms: Option<u64>, _open_id: u64) {
        }
    }

    struct PanicBridge;

    impl FfiMpvBridge for PanicBridge {
        fn set_option(&self, _name: String, _value: String) -> Result<(), VeloxFfiError> {
            Ok(())
        }
        fn set_property_string(&self, _name: String, _value: String) -> Result<(), VeloxFfiError> {
            Ok(())
        }
        fn set_property_bool(&self, _name: String, _value: bool) -> Result<(), VeloxFfiError> {
            Ok(())
        }
        fn set_property_double(&self, _name: String, _value: f64) -> Result<(), VeloxFfiError> {
            Ok(())
        }
        fn command(&self, _args: Vec<String>) -> Result<(), VeloxFfiError> {
            panic!("native bridge failure");
        }
        fn initialize(&self) -> Result<(), VeloxFfiError> {
            Ok(())
        }
        fn observe_property(
            &self,
            _name: String,
            _format: FfiPropertyFormat,
        ) -> Result<(), VeloxFfiError> {
            Ok(())
        }
        fn load_file(&self, _args: Vec<String>) -> Result<i64, VeloxFfiError> {
            Ok(1)
        }
        fn get_property_string(&self, _name: String) -> Result<Option<String>, VeloxFfiError> {
            Ok(None)
        }
    }

    #[test]
    fn listener_adapter_catches_panic_and_keeps_receiving() {
        let listener = Arc::new(PanicOnceListener {
            calls: AtomicUsize::new(0),
        });
        struct SharedListener(Arc<PanicOnceListener>);
        impl FfiPlayerListener for SharedListener {
            fn on_state_changed(&self, state: FfiPlayerState) {
                self.0.on_state_changed(state);
            }
            fn on_position_changed(
                &self,
                position_ms: u64,
                buffered_ms: Option<u64>,
                open_id: u64,
            ) {
                self.0
                    .on_position_changed(position_ms, buffered_ms, open_id);
            }
        }
        let adapter = ListenerAdapter::new(Box::new(SharedListener(listener.clone())));
        let state = PlayerState::default();
        adapter.on_state_changed(&state);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while listener.calls.load(Ordering::SeqCst) < 1 {
            assert!(
                std::time::Instant::now() < deadline,
                "first callback stalled"
            );
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        adapter.on_state_changed(&state);
        while listener.calls.load(Ordering::SeqCst) < 2 {
            assert!(
                std::time::Instant::now() < deadline,
                "listener stalled after panic"
            );
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert_eq!(listener.calls.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn bridge_adapter_converts_callback_panic_to_error() {
        let adapter = BridgeAdapter(Box::new(PanicBridge));
        let error = adapter.command(&["stop".into()]).unwrap_err();
        assert!(error.contains("panicked"), "error: {error}");
    }

    struct BasicBridge {
        next_entry: AtomicUsize,
    }

    impl BasicBridge {
        fn new() -> Self {
            Self {
                next_entry: AtomicUsize::new(1),
            }
        }
    }

    impl FfiMpvBridge for BasicBridge {
        fn set_option(&self, _name: String, _value: String) -> Result<(), VeloxFfiError> {
            Ok(())
        }
        fn set_property_string(&self, _name: String, _value: String) -> Result<(), VeloxFfiError> {
            Ok(())
        }
        fn set_property_bool(&self, _name: String, _value: bool) -> Result<(), VeloxFfiError> {
            Ok(())
        }
        fn set_property_double(&self, _name: String, _value: f64) -> Result<(), VeloxFfiError> {
            Ok(())
        }
        fn command(&self, _args: Vec<String>) -> Result<(), VeloxFfiError> {
            Ok(())
        }
        fn initialize(&self) -> Result<(), VeloxFfiError> {
            Ok(())
        }
        fn observe_property(
            &self,
            _name: String,
            _format: FfiPropertyFormat,
        ) -> Result<(), VeloxFfiError> {
            Ok(())
        }
        fn load_file(&self, _args: Vec<String>) -> Result<i64, VeloxFfiError> {
            Ok(self.next_entry.fetch_add(1, Ordering::SeqCst) as i64)
        }
        fn get_property_string(&self, _name: String) -> Result<Option<String>, VeloxFfiError> {
            Ok(None)
        }
    }

    type SessionSlot = Arc<std::sync::Mutex<Option<Arc<FfiPlayerSession>>>>;
    type ActionSender = std::sync::mpsc::Sender<(Result<(), String>, std::time::Duration)>;

    struct ActionListener {
        slot: SessionSlot,
        action: &'static str,
        fired: std::sync::atomic::AtomicBool,
        tx: std::sync::Mutex<Option<ActionSender>>,
    }

    impl FfiPlayerListener for ActionListener {
        fn on_state_changed(&self, _state: FfiPlayerState) {
            if self.fired.swap(true, Ordering::SeqCst) {
                return;
            }
            let session = self.slot.lock().unwrap().clone();
            let tx = self.tx.lock().unwrap().take();
            let (Some(session), Some(tx)) = (session, tx) else {
                return;
            };
            let started = std::time::Instant::now();
            let action = self.action;
            let result = catch_unwind(AssertUnwindSafe(|| match action {
                "stop" => session.stop(),
                "open_local" => session
                    .open_local(
                        std::env::temp_dir()
                            .join("velox-ffi-open-local.mkv")
                            .to_string_lossy()
                            .into_owned(),
                        None,
                        None,
                        FfiStartAt::Beginning,
                        false,
                    )
                    .map(|_| ()),
                "retry" => session.retry(),
                "shutdown" => session.shutdown(),
                _ => unreachable!(),
            }))
            .map_err(|_| "panicked".to_string())
            .and_then(|result| result.map_err(|error| error.to_string()));
            let _ = tx.send((result, started.elapsed()));
        }

        fn on_position_changed(&self, _position_ms: u64, _buffered_ms: Option<u64>, _open_id: u64) {
        }
    }

    fn run_callback_action(action: &'static str) {
        let slot: SessionSlot = Arc::new(std::sync::Mutex::new(None));
        let (tx, rx) = std::sync::mpsc::channel();
        let listener = Box::new(ActionListener {
            slot: slot.clone(),
            action,
            fired: std::sync::atomic::AtomicBool::new(false),
            tx: std::sync::Mutex::new(Some(tx)),
        });
        let session = FfiPlayerSession::new(
            default_player_config(FfiPlayerPlatform::Macos),
            Box::new(BasicBridge::new()),
            listener,
            std::env::temp_dir()
                .join(format!("velox-ffi-{}", std::process::id()))
                .to_string_lossy()
                .into_owned(),
        )
        .unwrap();
        *slot.lock().unwrap() = Some(session.clone());
        let worker_session = session.clone();
        let (open_tx, open_rx) = std::sync::mpsc::channel();
        let worker = std::thread::spawn(move || {
            let result = worker_session.open_local(
                std::env::temp_dir()
                    .join("velox-ffi-a.mkv")
                    .to_string_lossy()
                    .into_owned(),
                None,
                None,
                FfiStartAt::Beginning,
                false,
            );
            let _ = open_tx.send(result);
        });
        let result = rx.recv_timeout(std::time::Duration::from_secs(3));
        match result {
            Ok((Ok(()), elapsed)) => {
                assert!(
                    elapsed < std::time::Duration::from_secs(1),
                    "{action} took {elapsed:?}"
                );
            }
            Ok((Err(error), _)) => panic!("{action} callback failed: {error}"),
            Err(_) => {
                let _ = session.shutdown();
                let _ = worker;
                panic!("{action} callback did not fire or return");
            }
        }
        let _ = open_rx.recv_timeout(std::time::Duration::from_secs(1));
        let _ = worker.join();
        let _ = session.shutdown();
    }

    #[test]
    fn callback_can_call_stop_open_local_retry_and_shutdown_without_deadlock() {
        for action in ["stop", "open_local", "retry", "shutdown"] {
            run_callback_action(action);
        }
    }

    struct SlowListener {
        entered: std::sync::Mutex<Option<std::sync::mpsc::Sender<()>>>,
        release: std::sync::Mutex<bool>,
        cv: std::sync::Condvar,
        slow: std::sync::atomic::AtomicBool,
    }

    impl FfiPlayerListener for SlowListener {
        fn on_state_changed(&self, _state: FfiPlayerState) {
            if !self.slow.load(Ordering::SeqCst) {
                return;
            }
            if let Some(tx) = self.entered.lock().unwrap().take() {
                let _ = tx.send(());
            }
            let mut released = self.release.lock().unwrap();
            while !*released {
                released = self.cv.wait(released).unwrap();
            }
        }
        fn on_position_changed(&self, _position_ms: u64, _buffered_ms: Option<u64>, _open_id: u64) {
        }
    }

    #[test]
    fn blocked_native_callback_does_not_block_pause_or_property_change() {
        let entered = std::sync::Mutex::new(None);
        let (entered_tx, entered_rx) = std::sync::mpsc::channel();
        *entered.lock().unwrap() = Some(entered_tx);
        let listener = Arc::new(SlowListener {
            entered,
            release: std::sync::Mutex::new(false),
            cv: std::sync::Condvar::new(),
            slow: std::sync::atomic::AtomicBool::new(true),
        });
        struct SharedListener(Arc<SlowListener>);
        impl FfiPlayerListener for SharedListener {
            fn on_state_changed(&self, state: FfiPlayerState) {
                self.0.on_state_changed(state);
            }
            fn on_position_changed(
                &self,
                position_ms: u64,
                buffered_ms: Option<u64>,
                open_id: u64,
            ) {
                self.0
                    .on_position_changed(position_ms, buffered_ms, open_id);
            }
        }
        let session = FfiPlayerSession::new(
            default_player_config(FfiPlayerPlatform::Macos),
            Box::new(BasicBridge::new()),
            Box::new(SharedListener(listener.clone())),
            std::env::temp_dir()
                .join(format!("velox-ffi-slow-{}", std::process::id()))
                .to_string_lossy()
                .into_owned(),
        )
        .unwrap();
        let trigger_session = session.clone();
        let trigger = std::thread::spawn(move || {
            let _ = trigger_session
                .on_property_changed("volume".into(), FfiPropertyValue::Double(50.0));
        });
        entered_rx
            .recv_timeout(std::time::Duration::from_secs(1))
            .expect("callback did not start");

        let measure =
            |name: &'static str, call: &(dyn Fn() + Sync)| -> Option<std::time::Duration> {
                let (tx, rx) = std::sync::mpsc::channel();
                let start = std::time::Instant::now();
                std::thread::scope(|scope| {
                    scope.spawn(|| {
                        call();
                        let _ = tx.send(());
                    });
                    match rx.recv_timeout(std::time::Duration::from_millis(300)) {
                        Ok(()) => Some(start.elapsed()),
                        Err(_) => {
                            eprintln!("{name} blocked on native callback");
                            None
                        }
                    }
                })
            };
        let pause = {
            let s = session.clone();
            measure("pause", &move || {
                let _ = s.pause();
            })
        };
        let prop = {
            let s = session.clone();
            measure("on_property_changed", &move || {
                let _ = s.on_property_changed("time-pos".into(), FfiPropertyValue::Double(1.0));
            })
        };
        *listener.release.lock().unwrap() = true;
        listener.cv.notify_all();
        let _ = trigger.join();
        let _ = session.shutdown();
        assert!(
            pause.is_some(),
            "pause blocked while native callback was stuck"
        );
        assert!(
            prop.is_some(),
            "on_property_changed blocked while native callback was stuck"
        );
    }

    struct LastStateListener {
        last: std::sync::Mutex<Option<FfiPlayerState>>,
        cv: std::sync::Condvar,
        calls: std::sync::atomic::AtomicUsize,
    }

    impl FfiPlayerListener for LastStateListener {
        fn on_state_changed(&self, state: FfiPlayerState) {
            *self.last.lock().unwrap() = Some(state);
            self.calls.fetch_add(1, Ordering::SeqCst);
            self.cv.notify_all();
        }
        fn on_position_changed(&self, _position_ms: u64, _buffered_ms: Option<u64>, _open_id: u64) {
        }
    }

    #[test]
    fn ten_thousand_state_changes_deliver_final_state() {
        let listener = Arc::new(LastStateListener {
            last: std::sync::Mutex::new(None),
            cv: std::sync::Condvar::new(),
            calls: std::sync::atomic::AtomicUsize::new(0),
        });
        struct Shared(Arc<LastStateListener>);
        impl FfiPlayerListener for Shared {
            fn on_state_changed(&self, state: FfiPlayerState) {
                self.0.on_state_changed(state);
            }
            fn on_position_changed(
                &self,
                position_ms: u64,
                buffered_ms: Option<u64>,
                open_id: u64,
            ) {
                self.0
                    .on_position_changed(position_ms, buffered_ms, open_id);
            }
        }
        let session = FfiPlayerSession::new(
            default_player_config(FfiPlayerPlatform::Macos),
            Box::new(BasicBridge::new()),
            Box::new(Shared(listener.clone())),
            std::env::temp_dir()
                .join(format!("velox-ffi-many-{}", std::process::id()))
                .to_string_lossy()
                .into_owned(),
        )
        .unwrap();
        for index in 0..10_000 {
            session
                .on_property_changed(
                    "volume".into(),
                    FfiPropertyValue::Double((index % 100) as f64),
                )
                .unwrap();
        }
        let final_value = 99.0;
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        let mut last = listener.last.lock().unwrap();
        loop {
            if last
                .as_ref()
                .is_some_and(|state| state.volume == final_value)
            {
                break;
            }
            let now = std::time::Instant::now();
            if now >= deadline {
                panic!(
                    "final state not delivered: {:?}",
                    last.as_ref().map(|s| s.volume)
                );
            }
            let (guard, _) = listener
                .cv
                .wait_timeout(last, deadline.saturating_duration_since(now))
                .unwrap();
            last = guard;
        }
        drop(last);
        let _ = session.shutdown();
    }

    #[test]
    fn unexpected_callback_error_converts_to_ffi_error() {
        fn assert_from<T: From<uniffi::UnexpectedUniFFICallbackError>>() {}
        assert_from::<VeloxFfiError>();
    }
}
