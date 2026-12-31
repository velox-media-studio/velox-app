use serde::{Deserialize, Serialize};

pub mod browse;
pub mod library;
pub mod quality;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum MediaKind {
    Movie,
    Episode,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum HdrFormat {
    Sdr,
    Hdr10,
    Hdr10Plus,
    Hlg,
    DolbyVision,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum AudioCodecTag {
    Atmos,
    TrueHd,
    DtsHdMa,
    DtsX,
    Dts,
    Eac3,
    Ac3,
    Flac,
    Aac,
    Opus,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MediaItem {
    pub id: String,
    pub source_uri: String,
    pub file_name: String,
    pub title: String,
    pub kind: MediaKind,
    pub year: Option<u16>,
    pub season: Option<u32>,
    pub episode: Option<u32>,
    pub tmdb_id: Option<u64>,
    pub poster_path: Option<String>,
    pub backdrop_path: Option<String>,
    pub overview: Option<String>,
    pub duration_ms: u64,
    pub hdr_format: HdrFormat,
    pub audio_tag: Option<AudioCodecTag>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct TrackPreference {
    pub scope_id: String,
    pub preferred_audio_lang: Option<String>,
    pub preferred_audio_track_id: Option<i64>,
    pub preferred_subtitle_lang: Option<String>,
    pub preferred_subtitle_track_id: Option<i64>,
    pub preferred_subtitle_lang_2: Option<String>,
    pub preferred_subtitle_track_id_2: Option<i64>,
    pub subtitles_enabled: bool,
}
