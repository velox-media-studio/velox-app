//! Public playback state and the pure parsing of raw mpv values.

use crate::adjust::{AbLoop, PictureSettings, SoundSettings, SubtitlePlacement, SubtitleStyle};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Structured category for a lost source connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ConnectionLostKind {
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

/// Health of the network source backing the current playback, if any.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ConnectionState {
    /// No remote source, or the remote source is healthy.
    #[default]
    Ok,
    /// Transient failures are being retried while buffered media plays on.
    Reconnecting {
        attempts: u32,
        /// How much already-buffered media remains to be played, when known.
        buffered_left_ms: Option<u64>,
    },
    /// The source failed terminally or exhausted its retry budget.
    Lost {
        category: ConnectionLostKind,
        message: String,
    },
}

/// Error category retained from media resolution failures.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum OpenErrorCategory {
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

/// Structured error from resolving or opening media.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenErrorInfo {
    pub category: OpenErrorCategory,
    pub message: String,
}

/// Queue playback mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum QueueMode {
    #[default]
    Sequential,
    RepeatOne,
    RepeatAll,
    Shuffle,
}

/// Action taken when the current item finishes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum AfterPlayback {
    #[default]
    Next,
    Pause,
    Close,
}

/// Sleep timer selection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum SleepTimer {
    #[default]
    Off,
    Minutes(u32),
    EndOfItem,
}

/// Queue information included in the public player state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QueueState {
    pub current_key: Option<String>,
    /// Zero-based index of the current item, when it is still in the queue.
    pub index: Option<usize>,
    pub total: usize,
    pub has_previous: bool,
    pub has_next: bool,
    pub next_title: Option<String>,
    pub next_key: Option<String>,
    /// Goes up whenever the listed items or their order change.
    pub revision: u64,
    pub mode: QueueMode,
    pub after_playback: AfterPlayback,
    pub sleep_timer: SleepTimer,
    pub sleep_remaining_ms: Option<u64>,
    /// True when sequential playback reached the end of the queue.
    pub finished: bool,
    /// True when the "close" end action asked the UI to close playback.
    pub close_requested: bool,
}

/// Public playback status shown by the UI.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PlaybackStatus {
    Idle,
    /// A resolver is still locating the media before it can be loaded.
    Opening,
    Loading,
    Buffering,
    Playing,
    Paused,
    Ended,
    Error,
}

/// Media track kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TrackType {
    Video,
    Audio,
    Subtitle,
}

/// Role of a selected subtitle track.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SubtitleRole {
    /// Primary subtitle (`sid`).
    Primary,
    /// Secondary subtitle (`secondary-sid`).
    Secondary,
}

/// Detected high dynamic range format.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum HdrType {
    Sdr,
    Hdr10,
    Hdr10Plus,
    Hlg,
    DolbyVision,
}

/// One chapter entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Chapter {
    pub title: Option<String>,
    pub start_ms: u64,
}

/// Video stream information for the currently loaded file.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VideoInfo {
    pub width: u32,
    pub height: u32,
    /// Clockwise display rotation in degrees.
    pub rotation: i32,
    pub fps: Option<f64>,
    pub hdr: HdrType,
    /// The size the picture is shown at: pixel shape and any cut bars taken
    /// into account, not turned. Zero until a frame is out.
    pub display_width: u32,
    pub display_height: u32,
}

/// The black bars that are part of the video's picture.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub enum BarsState {
    /// Not being looked for.
    #[default]
    Unknown,
    Finding,
    NotFound,
    /// Each side as a part, 0 to 1, of the upright picture.
    Found {
        top: f64,
        bottom: f64,
        left: f64,
        right: f64,
    },
}

impl Default for VideoInfo {
    fn default() -> Self {
        Self {
            width: 0,
            height: 0,
            rotation: 0,
            fps: None,
            hdr: HdrType::Sdr,
            display_width: 0,
            display_height: 0,
        }
    }
}

/// A track exposed by mpv's `track-list` property.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MediaTrack {
    pub id: i64,
    pub track_type: TrackType,
    pub title: Option<String>,
    pub lang: Option<String>,
    pub codec: Option<String>,
    pub codec_profile: Option<String>,
    pub is_default: bool,
    pub is_forced: bool,
    pub is_selected: bool,
    /// True for external subtitle/audio files.
    pub is_external: bool,
    /// Path of the externally loaded file reported by mpv, if any.
    pub external_filename: Option<String>,
    /// Audio channel count as indicated by the container.
    pub channels: Option<u32>,
    /// Audio channel layout as indicated by the container.
    pub channel_layout: Option<String>,
    /// Container width hint for video tracks.
    pub width: Option<u32>,
    /// Container height hint for video tracks.
    pub height: Option<u32>,
    /// Container frame rate hint for video tracks.
    pub fps: Option<f64>,
    /// True for embedded album art / cover images.
    pub is_album_art: bool,
    /// True if the track is marked for hearing-impaired viewers.
    pub hearing_impaired: bool,
    /// Primary or secondary subtitle role when selected.
    pub subtitle_role: Option<SubtitleRole>,
    /// Dolby Vision profile from `track-list/N/dolby-vision-profile`.
    pub dolby_vision_profile: Option<u32>,
}

/// Error category exposed to the UI.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PlayerErrorKind {
    SourceUnavailable,
    UnsupportedFormat,
    AudioOutput,
    VideoOutput,
    Interrupted,
    Other,
}

/// Structured playback error retaining the original mpv error code and text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlayerErrorInfo {
    pub kind: PlayerErrorKind,
    pub code: i64,
    pub message: String,
}

/// Public player state rendered by the native UI.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlayerState {
    pub bars: BarsState,
    /// Which explicit open this state belongs to. Retries, reloads, and
    /// moving through a queue keep it. Zero before the first open.
    pub open_id: u64,
    pub status: PlaybackStatus,
    pub current_url: Option<String>,
    pub position_ms: u64,
    pub duration_ms: Option<u64>,
    pub buffered_ms: Option<u64>,
    /// While waiting for data, how much of the wait is still to go, from 1
    /// down to 0.
    pub refill: Option<f64>,
    pub paused: bool,
    pub seeking: bool,
    pub seekable: bool,
    pub title: Option<String>,
    pub speed: f64,
    pub volume: f64,
    pub is_muted: bool,
    pub chapters: Vec<Chapter>,
    pub current_chapter: Option<u32>,
    pub video: VideoInfo,
    /// Audio delay in milliseconds.
    pub audio_delay_ms: i64,
    /// Primary subtitle delay in milliseconds.
    pub subtitle_delay_ms: i64,
    /// Selected secondary subtitle track ID.
    pub secondary_subtitle_track_id: Option<i64>,
    pub hwdec_active: Option<String>,
    pub tracks: Vec<MediaTrack>,
    pub active_audio_track_id: Option<i64>,
    pub active_subtitle_track_id: Option<i64>,
    pub error: Option<PlayerErrorInfo>,
    pub connection: ConnectionState,
    /// Queue information when a queue (including a single item) is active.
    pub queue: Option<QueueState>,
    /// Category-preserving error from resolving media before playback.
    pub open_error: Option<OpenErrorInfo>,
    /// Whether video decoding/output is currently enabled. Audio keeps playing
    /// when this is false.
    pub video_enabled: bool,
    pub picture: PictureSettings,
    pub sound: SoundSettings,
    pub subtitle_style: SubtitleStyle,
    pub subtitle_placement: SubtitlePlacement,
    pub ab_loop: AbLoop,
    /// What the picture is drawn through (`metal` or `moltenvk`), once there
    /// is a video output.
    pub gpu_context: Option<String>,
}

impl Default for PlayerState {
    fn default() -> Self {
        Self {
            bars: BarsState::Unknown,
            open_id: 0,
            status: PlaybackStatus::Idle,
            current_url: None,
            position_ms: 0,
            duration_ms: None,
            buffered_ms: None,
            refill: None,
            paused: false,
            seeking: false,
            seekable: false,
            title: None,
            speed: 1.0,
            volume: 100.0,
            is_muted: false,
            chapters: Vec::new(),
            current_chapter: None,
            video: VideoInfo::default(),
            audio_delay_ms: 0,
            subtitle_delay_ms: 0,
            secondary_subtitle_track_id: None,
            hwdec_active: None,
            tracks: Vec::new(),
            active_audio_track_id: None,
            active_subtitle_track_id: None,
            error: None,
            connection: ConnectionState::Ok,
            queue: None,
            open_error: None,
            video_enabled: true,
            picture: PictureSettings::default(),
            sound: SoundSettings::default(),
            subtitle_style: SubtitleStyle::default(),
            subtitle_placement: SubtitlePlacement::default(),
            ab_loop: AbLoop::default(),
            gpu_context: None,
        }
    }
}

/// Raw values from mpv `video-params`.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct RawVideoParams {
    pub width: u32,
    pub height: u32,
    pub rotation: i32,
    pub gamma: Option<String>,
    pub primaries: Option<String>,
    pub hdr10_plus: bool,
}

/// Compares state while ignoring position and buffer progress notifications.
pub fn same_non_progress_state(a: &PlayerState, b: &PlayerState) -> bool {
    let mut a = a.clone();
    let mut b = b.clone();
    a.position_ms = 0;
    b.position_ms = 0;
    a.buffered_ms = None;
    b.buffered_ms = None;
    a == b
}

/// Whether `position_ms` is too far from a known duration to be the real end.
pub fn ended_far_from_duration(position_ms: u64, duration_ms: Option<u64>) -> bool {
    let Some(duration) = duration_ms else {
        return false;
    };
    let position = position_ms.min(duration);
    let remaining = duration.saturating_sub(position);
    let threshold = 15_000u64.max(duration.saturating_mul(2) / 100);
    remaining > threshold
}

/// ID of the selected audio track.
pub fn selected_audio(tracks: &[MediaTrack]) -> Option<i64> {
    tracks
        .iter()
        .find(|t| t.track_type == TrackType::Audio && t.is_selected)
        .map(|t| t.id)
}

/// ID of the selected primary subtitle track.
pub fn selected_subtitle(tracks: &[MediaTrack]) -> Option<i64> {
    tracks
        .iter()
        .find(|t| {
            t.track_type == TrackType::Subtitle
                && t.is_selected
                && t.subtitle_role != Some(SubtitleRole::Secondary)
        })
        .map(|t| t.id)
}

/// ID of the selected secondary subtitle track.
pub fn selected_secondary_subtitle(tracks: &[MediaTrack]) -> Option<i64> {
    tracks
        .iter()
        .find(|t| {
            t.track_type == TrackType::Subtitle
                && t.is_selected
                && t.subtitle_role == Some(SubtitleRole::Secondary)
        })
        .map(|t| t.id)
}

/// Combines video parameters, track hints, and the container frame rate.
pub fn derive_video_info(
    tracks: &[MediaTrack],
    video_params: &RawVideoParams,
    container_fps: Option<f64>,
) -> VideoInfo {
    let dv_profile = tracks
        .iter()
        .find(|t| {
            t.track_type == TrackType::Video && t.is_selected && t.dolby_vision_profile.is_some()
        })
        .or_else(|| {
            tracks
                .iter()
                .find(|t| t.track_type == TrackType::Video && t.dolby_vision_profile.is_some())
        })
        .and_then(|t| t.dolby_vision_profile);

    let gamma = video_params.gamma.as_deref().map(str::to_ascii_lowercase);
    let primaries = video_params
        .primaries
        .as_deref()
        .map(str::to_ascii_lowercase);

    let hdr = match (gamma.as_deref(), primaries.as_deref(), dv_profile) {
        (_, _, Some(5 | 8)) => HdrType::DolbyVision,
        (Some("hlg"), _, _) => HdrType::Hlg,
        (Some("dolbyvision"), _, _) => HdrType::DolbyVision,
        (Some("pq"), _, Some(7)) => HdrType::Hdr10,
        (Some("pq"), Some("bt.2020"), _) if video_params.hdr10_plus => HdrType::Hdr10Plus,
        (Some("pq"), _, _) => HdrType::Hdr10,
        _ => HdrType::Sdr,
    };

    let track_fps = tracks
        .iter()
        .find(|t| t.track_type == TrackType::Video && t.is_selected)
        .or_else(|| tracks.iter().find(|t| t.track_type == TrackType::Video))
        .and_then(|t| t.fps);

    VideoInfo {
        display_width: 0,
        display_height: 0,
        width: video_params.width,
        height: video_params.height,
        rotation: video_params.rotation,
        fps: container_fps.or(track_fps),
        hdr,
    }
}

/// Maps an mpv error code into a UI-facing error category.
pub fn player_error_kind(code: i64) -> PlayerErrorKind {
    match code {
        -13 => PlayerErrorKind::SourceUnavailable,
        -18..=-16 => PlayerErrorKind::UnsupportedFormat,
        -14 => PlayerErrorKind::AudioOutput,
        -15 => PlayerErrorKind::VideoOutput,
        _ => PlayerErrorKind::Other,
    }
}

/// Human-readable text for an mpv error code, matching mpv's descriptions.
pub fn mpv_error_text(code: i64) -> String {
    match code {
        0 => "success".to_string(),
        -1 => "event queue full".to_string(),
        -2 => "memory allocation failed".to_string(),
        -3 => "core not initialized".to_string(),
        -4 => "invalid parameter".to_string(),
        -5 => "option not found".to_string(),
        -6 => "unsupported format for accessing option".to_string(),
        -7 => "error setting option".to_string(),
        -8 => "property not found".to_string(),
        -9 => "unsupported format for accessing property".to_string(),
        -10 => "property unavailable".to_string(),
        -11 => "error accessing property".to_string(),
        -12 => "error running command".to_string(),
        -13 => "loading failed".to_string(),
        -14 => "audio output initialization failed".to_string(),
        -15 => "video output initialization failed".to_string(),
        -16 => "no audio or video data played".to_string(),
        -17 => "unrecognized file format".to_string(),
        -18 => "not supported".to_string(),
        -19 => "operation not implemented".to_string(),
        -20 => "something happened".to_string(),
        other => format!("mpv error {other}"),
    }
}

/// Builds a structured error from an mpv error code.
pub fn error_from_mpv(code: i64) -> PlayerErrorInfo {
    PlayerErrorInfo {
        kind: player_error_kind(code),
        code,
        message: mpv_error_text(code),
    }
}

/// Parses mpv's JSON `track-list` value.
pub fn parse_track_list(text: &str) -> Option<Vec<MediaTrack>> {
    let value: Value = serde_json::from_str(text).ok()?;
    let items = value.as_array()?;
    let mut tracks = Vec::with_capacity(items.len());
    for (index, item) in items.iter().enumerate() {
        let Some(obj) = item.as_object() else {
            continue;
        };
        let track_type = match obj.get("type").and_then(Value::as_str) {
            Some("video") => TrackType::Video,
            Some("audio") => TrackType::Audio,
            Some("sub") => TrackType::Subtitle,
            _ => continue,
        };
        let id = json_i64(obj, "id").unwrap_or(index as i64);
        let is_selected = json_bool(obj, "selected").unwrap_or(false);
        let main_selection = json_i64(obj, "main-selection");
        let subtitle_role = if track_type == TrackType::Subtitle && is_selected {
            match main_selection {
                Some(1) => Some(SubtitleRole::Secondary),
                Some(_) => Some(SubtitleRole::Primary),
                None => None,
            }
        } else {
            None
        };
        tracks.push(MediaTrack {
            id,
            track_type,
            title: json_string(obj, "title"),
            lang: json_string(obj, "lang"),
            codec: json_string(obj, "codec"),
            codec_profile: json_string(obj, "codec-profile"),
            is_default: json_bool(obj, "default").unwrap_or(false),
            is_forced: json_bool(obj, "forced").unwrap_or(false),
            is_selected,
            is_external: json_bool(obj, "external").unwrap_or(false),
            external_filename: json_string(obj, "external-filename"),
            channels: json_u32(obj, "demux-channel-count"),
            channel_layout: json_string(obj, "demux-channels"),
            width: json_u32(obj, "demux-w"),
            height: json_u32(obj, "demux-h"),
            fps: obj.get("demux-fps").and_then(Value::as_f64),
            is_album_art: json_bool(obj, "albumart").unwrap_or(false),
            hearing_impaired: json_bool(obj, "hearing-impaired").unwrap_or(false),
            subtitle_role,
            dolby_vision_profile: json_u32(obj, "dolby-vision-profile"),
        });
    }
    Some(tracks)
}

/// Parses mpv's JSON `chapter-list` value.
pub fn parse_chapter_list(text: &str) -> Option<Vec<Chapter>> {
    let value: Value = serde_json::from_str(text).ok()?;
    let items = value.as_array()?;
    let mut chapters = Vec::with_capacity(items.len());
    for item in items {
        let Some(obj) = item.as_object() else {
            continue;
        };
        let time = obj.get("time").and_then(Value::as_f64).unwrap_or(0.0);
        let start_ms = if time.is_finite() && time > 0.0 {
            (time * 1000.0).round() as u64
        } else {
            0
        };
        chapters.push(Chapter {
            title: json_string(obj, "title"),
            start_ms,
        });
    }
    Some(chapters)
}

/// The `dw` and `dh` of `video-out-params`.
pub fn parse_display_size(json: &str) -> Option<Option<(u32, u32)>> {
    let value: serde_json::Value = serde_json::from_str(json).ok()?;
    let side = |name: &str| {
        value
            .get(name)?
            .as_u64()
            .and_then(|side| u32::try_from(side).ok())
    };
    Some(side("dw").zip(side("dh")))
}

/// Parses mpv's JSON `video-params` value.
pub fn parse_video_params(text: &str) -> Option<RawVideoParams> {
    let value: Value = serde_json::from_str(text).ok()?;
    let obj = value.as_object()?;
    Some(RawVideoParams {
        width: json_u32(obj, "w").unwrap_or(0),
        height: json_u32(obj, "h").unwrap_or(0),
        rotation: json_i64(obj, "rotate").unwrap_or(0) as i32,
        gamma: json_string(obj, "gamma"),
        primaries: json_string(obj, "primaries"),
        hdr10_plus: obj.contains_key("scene-max-r"),
    })
}

fn json_string(map: &serde_json::Map<String, Value>, key: &str) -> Option<String> {
    map.get(key).and_then(Value::as_str).map(str::to_string)
}

fn json_bool(map: &serde_json::Map<String, Value>, key: &str) -> Option<bool> {
    match map.get(key)? {
        Value::Bool(v) => Some(*v),
        Value::Number(n) => n.as_i64().map(|v| v != 0),
        _ => None,
    }
}

fn json_i64(map: &serde_json::Map<String, Value>, key: &str) -> Option<i64> {
    match map.get(key)? {
        Value::Number(n) => n.as_i64().or_else(|| {
            n.as_f64()
                .filter(|f| f.is_finite())
                .map(|f| f.round() as i64)
        }),
        _ => None,
    }
}

fn json_u32(map: &serde_json::Map<String, Value>, key: &str) -> Option<u32> {
    json_i64(map, key).and_then(|v| u32::try_from(v).ok())
}
