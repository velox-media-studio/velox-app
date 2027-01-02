//! Typed player properties and the mirror of the loaded file.
//!
//! [`Prop::parse`] runs outside the session lock, so large JSON values never
//! hold it.

use super::refill::CacheSample;
use super::types::QueryKind;
use velox_player::{
    parse_chapter_list, parse_display_size, parse_track_list, parse_video_params, Chapter,
    MediaTrack, PropertyValue, RawVideoParams, SubtitleRole, TrackType,
};

/// One property value of the file the player is showing.
#[derive(Debug, Clone, PartialEq)]
pub enum Prop {
    EofReached(bool),
    Buffering(bool),
    Seekable(bool),
    /// Only read with a query; true while a seek has not finished.
    Seeking(bool),
    Duration(Option<u64>),
    Position(Option<u64>),
    /// Only read with a query; size of the file in bytes.
    FileSize(Option<u64>),
    /// Only read with a query; byte position the player has reached.
    StreamPos(Option<u64>),
    CacheEnd(Option<u64>),
    /// What is buffered; put together by the shell, which knows the source.
    Cache(CacheSample),
    ContainerFps(Option<f64>),
    Chapter(Option<u32>),
    Tracks(Vec<MediaTrack>),
    Chapters(Vec<Chapter>),
    VideoParams(RawVideoParams),
    /// The size the picture is shown at.
    DisplaySize(Option<(u32, u32)>),
    /// The clockwise rotation the file asks for, without the user's.
    FileRotation(i64),
    /// Only read with a query; the file is an MPEG transport stream.
    TransportStream(bool),
    Title(Option<String>),
    Hwdec(Option<String>),
    GpuContext(Option<String>),
}

impl Prop {
    /// Translates a raw player property. Returns `None` for values the core
    /// does not take from the player: pause, volume, mute, speed, and delays
    /// belong to the user, so their notifications are only echoes.
    pub fn parse(name: &str, value: PropertyValue) -> Option<Self> {
        let flag = |value: &PropertyValue| match value {
            PropertyValue::Flag(flag) => Some(*flag),
            PropertyValue::Text(text) => match text.as_str() {
                "yes" => Some(true),
                "no" => Some(false),
                _ => None,
            },
            PropertyValue::Unavailable => Some(false),
            _ => None,
        };
        Some(match name {
            "eof-reached" => Self::EofReached(flag(&value)?),
            "paused-for-cache" => Self::Buffering(flag(&value)?),
            "seekable" => Self::Seekable(flag(&value)?),
            "seeking" => Self::Seeking(flag(&value)?),
            "duration" => Self::Duration(millis(&value)),
            // The first frame may start slightly before zero.
            "time-pos" => Self::Position(
                number(&value)
                    .filter(|seconds| seconds.is_finite())
                    .map(|seconds| (seconds.max(0.0) * 1000.0).round() as u64),
            ),
            "file-size" => Self::FileSize(bytes(&value)),
            "stream-pos" => Self::StreamPos(bytes(&value)),
            "demuxer-cache-time" => Self::CacheEnd(millis(&value)),
            "container-fps" => {
                Self::ContainerFps(number(&value).filter(|fps| fps.is_finite() && *fps > 0.0))
            }
            "chapter" => Self::Chapter(
                number(&value)
                    .filter(|index| *index >= 0.0)
                    .map(|index| index as u32),
            ),
            "track-list" => Self::Tracks(json(value, parse_track_list)?),
            "chapter-list" => Self::Chapters(json(value, parse_chapter_list)?),
            "video-params" => Self::VideoParams(json(value, parse_video_params)?),
            "video-out-params" => Self::DisplaySize(json(value, parse_display_size)?),
            "current-tracks/video/demux-rotation" => {
                Self::FileRotation(number(&value).map_or(0, |degrees| degrees as i64))
            }
            "file-format" => Self::TransportStream(text(value).as_deref() == Some("mpegts")),
            "media-title" => Self::Title(text(value).filter(|title| !title.is_empty())),
            "hwdec-current" => {
                Self::Hwdec(text(value).filter(|name| !name.is_empty() && name != "no"))
            }
            "current-gpu-context" => Self::GpuContext(text(value).filter(|name| !name.is_empty())),
            _ => return None,
        })
    }

    fn slot(&self) -> u32 {
        match self {
            Self::EofReached(_) => 0,
            Self::Buffering(_) => 1,
            Self::Seekable(_) => 2,
            Self::Seeking(_) => 3,
            Self::Duration(_) => 4,
            Self::Position(_) => 5,
            Self::CacheEnd(_) => 6,
            Self::ContainerFps(_) => 7,
            Self::Chapter(_) => 8,
            Self::Tracks(_) => 9,
            Self::Chapters(_) => 10,
            Self::VideoParams(_) => 11,
            Self::Title(_) => 12,
            Self::Hwdec(_) => 13,
            Self::FileSize(_) => 14,
            Self::StreamPos(_) => 15,
            Self::DisplaySize(_) => 16,
            Self::FileRotation(_) => 17,
            Self::Cache(_) => 18,
            Self::GpuContext(_) => 19,
            Self::TransportStream(_) => 20,
        }
    }

    pub(crate) fn same_kind(&self, other: &Self) -> bool {
        self.slot() == other.slot()
    }
}

impl QueryKind {
    /// Properties the shell reads, in order, passing each through
    /// [`Prop::parse`].
    pub fn properties(self) -> &'static [&'static str] {
        match self {
            Self::Position => &[
                "eof-reached",
                "seeking",
                "duration",
                "time-pos",
                "file-size",
                "stream-pos",
            ],
            Self::Full => &[
                "eof-reached",
                "seeking",
                "duration",
                "time-pos",
                "file-size",
                "stream-pos",
                "paused-for-cache",
                "seekable",
                "demuxer-cache-time",
                "container-fps",
                "chapter",
                "track-list",
                "chapter-list",
                "current-tracks/video/demux-rotation",
                "video-params",
                "video-out-params",
                "media-title",
                "hwdec-current",
                "current-gpu-context",
                "file-format",
            ],
        }
    }
}

fn bytes(value: &PropertyValue) -> Option<u64> {
    number(value)
        .filter(|bytes| bytes.is_finite() && *bytes >= 0.0)
        .map(|bytes| bytes as u64)
}

fn number(value: &PropertyValue) -> Option<f64> {
    match value {
        PropertyValue::Double(number) => Some(*number),
        PropertyValue::Int64(number) => Some(*number as f64),
        PropertyValue::Text(text) => text.parse().ok(),
        _ => None,
    }
}

fn millis(value: &PropertyValue) -> Option<u64> {
    number(value)
        .filter(|seconds| seconds.is_finite() && *seconds >= 0.0)
        .map(|seconds| (seconds * 1000.0).round() as u64)
}

fn text(value: PropertyValue) -> Option<String> {
    match value {
        PropertyValue::Text(text) => Some(text),
        _ => None,
    }
}

fn json<T: Default>(value: PropertyValue, parse: fn(&str) -> Option<T>) -> Option<T> {
    match value {
        PropertyValue::Text(text) => parse(&text),
        PropertyValue::Unavailable => Some(T::default()),
        _ => None,
    }
}

/// Last known properties of the current attempt's file. Starts empty for every
/// attempt, so nothing leaks from the previous file.
#[derive(Debug, Clone, Default)]
pub(crate) struct Mirror {
    pub buffering: bool,
    pub seekable: bool,
    pub seeking: bool,
    pub duration_ms: Option<u64>,
    pub position_ms: u64,
    pub buffered_ms: Option<u64>,
    pub container_fps: Option<f64>,
    pub chapter: Option<u32>,
    pub tracks: Vec<MediaTrack>,
    pub chapters: Vec<Chapter>,
    pub video_params: RawVideoParams,
    pub display_size: Option<(u32, u32)>,
    pub file_rotation: i64,
    pub title: Option<String>,
    pub hwdec: Option<String>,
    pub gpu_context: Option<String>,
    /// Properties that were notified after the file loaded. A notification is
    /// newer than the full query answered later.
    notified: u32,
}

impl Mirror {
    /// Stores a value. Position, seeking, and end-of-file need decisions and
    /// are handled by the core.
    pub fn store(&mut self, prop: Prop) {
        match prop {
            Prop::EofReached(_)
            | Prop::Seeking(_)
            | Prop::Position(_)
            | Prop::FileSize(_)
            | Prop::StreamPos(_)
            | Prop::Cache(_)
            | Prop::TransportStream(_) => {}
            Prop::Buffering(value) => self.buffering = value,
            Prop::Seekable(value) => self.seekable = value,
            Prop::Duration(value) => self.duration_ms = value,
            Prop::CacheEnd(value) => self.buffered_ms = value,
            Prop::ContainerFps(value) => self.container_fps = value,
            Prop::Chapter(value) => self.chapter = value,
            Prop::Tracks(value) => self.tracks = value,
            Prop::Chapters(value) => self.chapters = value,
            Prop::VideoParams(value) => self.video_params = value,
            Prop::DisplaySize(value) => self.display_size = value,
            Prop::FileRotation(value) => self.file_rotation = value,
            Prop::Title(value) => self.title = value,
            Prop::Hwdec(value) => self.hwdec = value,
            Prop::GpuContext(value) => self.gpu_context = value,
        }
    }

    pub fn notify(&mut self, prop: Prop) {
        self.notified |= 1 << prop.slot();
        self.store(prop);
    }

    /// Stores a queried value unless a notification already brought a newer one.
    pub fn fill(&mut self, prop: Prop) {
        if self.notified & (1 << prop.slot()) == 0 {
            self.store(prop);
        }
    }

    /// A reload carries displayed values over, but transient state and the
    /// notification mask start fresh.
    pub fn carried_over(&mut self) {
        self.notified = 0;
        self.seeking = false;
        self.buffering = false;
    }

    /// The shown selection was only a wish; the next query replaces it.
    pub fn distrust_tracks(&mut self) {
        self.notified &= !(1 << Prop::Tracks(Vec::new()).slot());
    }

    pub fn select_audio(&mut self, id: i64) {
        for track in &mut self.tracks {
            if track.track_type == TrackType::Audio {
                track.is_selected = track.id == id;
            }
        }
    }

    /// Shows a subtitle choice before the player confirms it.
    pub fn select_subtitle(&mut self, id: Option<i64>, role: SubtitleRole) {
        for track in &mut self.tracks {
            if track.track_type != TrackType::Subtitle {
                continue;
            }
            let held = track.is_selected && track.subtitle_role == Some(SubtitleRole::Secondary);
            let holds_role = track.is_selected && held == (role == SubtitleRole::Secondary);
            if Some(track.id) == id {
                track.is_selected = true;
                track.subtitle_role = Some(role);
            } else if holds_role {
                track.is_selected = false;
                track.subtitle_role = None;
            }
        }
    }
}
