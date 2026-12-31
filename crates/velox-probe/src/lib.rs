//! Header-only media probing for random-access sources.
//!
//! The probe reads only small metadata regions and a few packet headers. It
//! never opens a player or decodes media, and it never trusts lengths found in
//! the file: all reads go through a bounded 64 KiB page cache.

mod asf;
mod avi;
mod bitstream;
mod codec;
mod flv;
mod language;
mod matroska;
mod mp4;
mod mpegps;
mod mpegts;
mod reader;
mod rm;

use velox_model::library::{FileProbe, FileTrack, TrackKind};
use velox_model::quality::{is_commentary_title, AudioKind};
use velox_model::HdrFormat;
use velox_protocol::ProtocolError;

pub use reader::PAGE_SIZE;

/// Container detected from the file contents (never from its extension).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Container {
    Matroska,
    WebM,
    Mp4,
    QuickTime,
    MpegTs,
    Avi,
    Asf,
    Flv,
    RealMedia,
    MpegPs,
}

/// One chapter entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Chapter {
    pub start_ms: u64,
    pub title: Option<String>,
}

/// Upper bounds for one probe operation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProbeLimits {
    pub max_bytes: u64,
    pub max_requests: u32,
}

impl Default for ProbeLimits {
    fn default() -> Self {
        Self {
            max_bytes: 8 * 1024 * 1024,
            max_requests: 64,
        }
    }
}

/// Result of probing a media file header.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MediaProbe {
    pub container: Container,
    pub file: FileProbe,
    pub chapters: Vec<Chapter>,
    pub bytes_read: u64,
    pub requests: u32,
    /// True when the header was incomplete or probing stopped early. Data read
    /// so far is still valid and returned.
    pub partial: bool,
}

/// Errors returned by [`probe_media`].
#[derive(Debug, thiserror::Error)]
pub enum ProbeError {
    #[error("unsupported media format")]
    Unsupported,
    #[error("malformed media: {0}")]
    Malformed(String),
    #[error("probe limit exceeded")]
    LimitExceeded,
    #[error("media source error: {0}")]
    Source(#[from] ProtocolError),
}

/// Probe a random-access media source.
///
/// `file_name` is accepted for caller convenience; container detection uses the
/// file contents only.
pub async fn probe_media(
    source: &dyn velox_protocol::MediaSource,
    _file_name: &str,
    limits: &ProbeLimits,
) -> Result<MediaProbe, ProbeError> {
    let mut reader = reader::Reader::new(source, limits)?;
    let head = reader.read_range(0, 4096).await?;

    if head.len() < 4 {
        return Err(ProbeError::Malformed("file is too short".into()));
    }

    let kind = if head.starts_with(&[0x1A, 0x45, 0xDF, 0xA3]) {
        Detection::Matroska
    } else if is_riff_avi(&head) {
        Detection::Avi
    } else if let Some((sync_base, packet_size)) = mpegts::detect(&head) {
        Detection::MpegTs(sync_base, packet_size)
    } else if asf::detect(&head) {
        Detection::Asf
    } else if flv::detect(&head) {
        Detection::Flv
    } else if rm::detect(&head) {
        Detection::RealMedia
    } else if mpegps::detect(&head) {
        Detection::MpegPs
    } else if is_mp4_candidate(&mut reader, &head).await? {
        Detection::Mp4
    } else {
        return Err(ProbeError::Unsupported);
    };

    let (container, mut data) = match kind {
        Detection::Matroska => matroska::probe(&mut reader).await?,
        Detection::Mp4 => mp4::probe(&mut reader).await?,
        Detection::MpegTs(sync_base, packet_size) => {
            mpegts::probe(&mut reader, sync_base, packet_size).await?
        }
        Detection::Avi => avi::probe(&mut reader).await?,
        Detection::Asf => asf::probe(&mut reader).await?,
        Detection::Flv => flv::probe(&mut reader).await?,
        Detection::RealMedia => rm::probe(&mut reader).await?,
        Detection::MpegPs => mpegps::probe(&mut reader).await?,
    };

    let bytes_read = reader.bytes_read();
    let requests = reader.requests();
    let partial = data.partial || reader.was_truncated();
    let chapters = data.chapters.clone();
    let file = data.finish(reader.file_len());
    Ok(MediaProbe {
        container,
        file,
        chapters,
        bytes_read,
        requests,
        partial,
    })
}

enum Detection {
    Matroska,
    Mp4,
    MpegTs(u64, u64),
    Avi,
    Asf,
    Flv,
    RealMedia,
    MpegPs,
}

fn is_riff_avi(head: &[u8]) -> bool {
    head.len() >= 12 && &head[0..4] == b"RIFF" && &head[8..12] == b"AVI "
}

async fn is_mp4_candidate(
    reader: &mut reader::Reader<'_>,
    head: &[u8],
) -> Result<bool, ProbeError> {
    if head.len() < 8 {
        return Ok(false);
    }
    let size = u32::from_be_bytes([head[0], head[1], head[2], head[3]]) as u64;
    let typ = &head[4..8];
    let known = matches!(
        typ,
        b"ftyp"
            | b"moov"
            | b"mdat"
            | b"free"
            | b"skip"
            | b"wide"
            | b"udta"
            | b"pnot"
            | b"styp"
            | b"sidx"
            | b"moof"
            | b"mfra"
            | b"uuid"
    );
    if !known {
        return Ok(false);
    }
    if size != 0 && size != 1 && size < 8 {
        return Ok(false);
    }
    if typ == b"ftyp" {
        let brand = reader.read_range(8, 4).await?;
        if brand.len() == 4 && &brand[..] == b"qt  " {
            return Ok(true);
        }
    }
    Ok(true)
}

#[derive(Debug, Clone)]
pub(crate) struct TrackInfo {
    pub kind: TrackKind,
    pub language: Option<String>,
    pub title: Option<String>,
    pub codec: Option<String>,
    pub profile: Option<String>,
    pub channels: Option<u32>,
    pub is_default: bool,
    pub is_forced: bool,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub hdr: Option<HdrFormat>,
    pub has_atmos: bool,
    pub is_cover: bool,
    pub frame_rate_milli: Option<u32>,
    pub has_hdr10_plus: bool,
}

impl TrackInfo {
    pub(crate) fn new(kind: TrackKind) -> Self {
        Self {
            kind,
            language: None,
            title: None,
            codec: None,
            profile: None,
            channels: None,
            is_default: false,
            is_forced: false,
            width: None,
            height: None,
            hdr: None,
            has_atmos: false,
            is_cover: false,
            frame_rate_milli: None,
            has_hdr10_plus: false,
        }
    }

    fn to_file_track(&self, stream_index: u32, order: u32) -> FileTrack {
        FileTrack {
            kind: self.kind,
            order,
            stream_index,
            language: self.language.clone(),
            title: self.title.clone(),
            codec: self.codec.clone(),
            profile: self.profile.clone(),
            channels: self.channels,
            is_default: self.is_default,
            is_forced: self.is_forced,
            is_external: false,
            external_path: None,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub(crate) struct ProbeData {
    pub tracks: Vec<TrackInfo>,
    pub duration_ms: Option<u64>,
    pub chapters: Vec<Chapter>,
    pub partial: bool,
    pub primary_video: Option<usize>,
    pub default_audio: Option<usize>,
}

impl ProbeData {
    /// The best sound that is not a commentary, and its channels. Without a
    /// format worth naming, the channels of the default track.
    fn best_audio(&self) -> (Option<AudioKind>, Option<u32>) {
        let speaks = |t: &&TrackInfo| {
            t.kind == TrackKind::Audio && !t.title.as_deref().is_some_and(is_commentary_title)
        };
        let best = self
            .tracks
            .iter()
            .filter(speaks)
            .filter_map(|t| {
                let profile = if t.has_atmos {
                    Some("Atmos")
                } else {
                    t.profile.as_deref()
                };
                AudioKind::classify(t.codec.as_deref(), profile).map(|kind| (kind, t.channels))
            })
            .max();
        if let Some((kind, channels)) = best {
            return (Some(kind), channels);
        }
        let default = self
            .default_audio
            .and_then(|i| self.tracks.get(i))
            .filter(speaks)
            .or_else(|| self.tracks.iter().find(speaks));
        (None, default.and_then(|t| t.channels))
    }

    pub(crate) fn finish(&mut self, file_size: u64) -> FileProbe {
        if self.primary_video.is_none() {
            self.primary_video = self
                .tracks
                .iter()
                .position(|t| t.kind == TrackKind::Video && !t.is_cover);
        }
        if self.default_audio.is_none() {
            self.default_audio = self
                .tracks
                .iter()
                .enumerate()
                .filter(|(_, t)| t.kind == TrackKind::Audio)
                .find(|(_, t)| t.is_default)
                .map(|(i, _)| i)
                .or_else(|| self.tracks.iter().position(|t| t.kind == TrackKind::Audio));
        }

        let mut file_tracks = Vec::with_capacity(self.tracks.len());
        let mut video_order = 0u32;
        let mut audio_order = 0u32;
        let mut sub_order = 0u32;
        for (i, t) in self.tracks.iter().enumerate() {
            let order = match t.kind {
                TrackKind::Video => {
                    let v = video_order;
                    video_order += 1;
                    v
                }
                TrackKind::Audio => {
                    let v = audio_order;
                    audio_order += 1;
                    v
                }
                TrackKind::Subtitle => {
                    let v = sub_order;
                    sub_order += 1;
                    v
                }
            };
            file_tracks.push(t.to_file_track(i as u32, order));
        }

        let mut file = FileProbe {
            duration_ms: self.duration_ms,
            width: None,
            height: None,
            video_codec: None,
            hdr_format: None,
            audio_codec: None,
            audio_channels: None,
            bit_rate_bps: None,
            has_atmos: false,
            frame_rate_milli: None,
            has_hdr10_plus: false,
            best_audio: None,
            best_audio_channels: None,
            tracks: file_tracks,
        };

        if let Some(i) = self.primary_video {
            if let Some(t) = self.tracks.get(i) {
                file.video_codec = t.codec.clone();
                file.width = t.width;
                file.height = t.height;
                file.hdr_format = t.hdr;
                file.has_hdr10_plus = t.has_hdr10_plus || t.hdr == Some(HdrFormat::Hdr10Plus);
                // A header claiming more than this is not describing video.
                file.frame_rate_milli = t
                    .frame_rate_milli
                    .filter(|milli| (1_000..=1_000_000).contains(milli));
            }
        }
        if let Some(i) = self.default_audio {
            if let Some(t) = self.tracks.get(i) {
                file.audio_codec = t.codec.clone();
                file.audio_channels = t.channels;
            }
        }
        file.has_atmos = self
            .tracks
            .iter()
            .any(|t| t.kind == TrackKind::Audio && t.has_atmos);

        (file.best_audio, file.best_audio_channels) = self.best_audio();

        if let Some(ms) = file.duration_ms {
            if ms > 0 {
                let bits = (file_size as u128).saturating_mul(8);
                let bps = bits.saturating_mul(1000) / (ms as u128);
                file.bit_rate_bps = u64::try_from(bps).ok();
            }
        }
        file
    }
}
