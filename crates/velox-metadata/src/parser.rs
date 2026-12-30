use serde::{Deserialize, Serialize};
use velox_model::library::FolderKind;
use velox_model::MediaKind;

pub use crate::naming::{
    parse_folder, Confidence, ExternalIds, ExtraKind, Numbering, ParsedKind, ParsedMedia,
    ParsedTitle, ReleaseInfo, TitleOrigin, TitleScript,
};

/// Legacy single-file parsed result kept for FFI compatibility.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ParsedFilename {
    pub raw_name: String,
    pub clean_title: String,
    pub kind: MediaKind,
    pub year: Option<u16>,
    pub season: Option<u32>,
    pub episode: Option<u32>,
    pub episode_end: Option<u32>,
    pub resolution: Option<String>,
    pub hdr_format: velox_model::HdrFormat,
    pub audio_tag: Option<velox_model::AudioCodecTag>,
    pub source: Option<String>,
    pub video_codec: Option<String>,
    pub release_group: Option<String>,
}

pub fn parse_media_filename(input: &str) -> ParsedFilename {
    let parsed = parse_folder("", &[input], FolderKind::Auto);
    let media = parsed.into_iter().next().unwrap_or_else(|| ParsedMedia {
        kind: ParsedKind::Unknown,
        titles: Vec::new(),
        year: None,
        air_date: None,
        final_season: false,
        numbering: Numbering::None,
        episode_title: None,
        part: None,
        edition: None,
        ids: Default::default(),
        release: Default::default(),
        confidence: Confidence::Low,
        display_name: String::new(),
    });

    let clean_title = media
        .titles
        .first()
        .map(|t| t.text.clone())
        .unwrap_or_else(|| media.display_name.clone());

    let kind = match media.kind {
        ParsedKind::Movie => MediaKind::Movie,
        ParsedKind::Episode => MediaKind::Episode,
        _ => MediaKind::Unknown,
    };

    let (season, episode, episode_end) = match &media.numbering {
        Numbering::Season {
            season, episodes, ..
        } => (
            Some(*season),
            episodes.first().copied(),
            if episodes.len() > 1 {
                episodes.last().copied()
            } else {
                None
            },
        ),
        Numbering::Running { episodes } => (
            Some(1),
            episodes.first().copied(),
            if episodes.len() > 1 {
                episodes.last().copied()
            } else {
                None
            },
        ),
        Numbering::Date { season, .. } | Numbering::MonthDay { season, .. } => {
            (*season, None, None)
        }
        Numbering::Special { number, .. } => (None, *number, None),
        Numbering::None => (None, None, None),
    };

    ParsedFilename {
        raw_name: input.to_owned(),
        clean_title,
        kind,
        year: media.year,
        season,
        episode,
        episode_end,
        resolution: media.release.resolution.clone(),
        hdr_format: crate::naming::legacy_hdr_tag(&media.release.hdr),
        audio_tag: crate::naming::legacy_audio_tag(&media.release.audio),
        source: media.release.source.clone(),
        video_codec: media.release.video_codec.clone(),
        release_group: media.release.release_group.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_4k_dv_atmos_movie_remux() {
        let p = parse_media_filename(
            "Reed.Canal.Part.Two.2024.2160p.UHD.BluRay.REMUX.DV.HDR10.TrueHD.Atmos.7.1.HEVC-OrchidRip.mkv",
        );
        assert_eq!(p.kind, MediaKind::Movie);
        assert_eq!(p.clean_title, "Reed Canal Part Two");
        assert_eq!(p.year, Some(2024));
        assert_eq!(p.resolution.as_deref(), Some("2160p"));
        assert_eq!(p.hdr_format, velox_model::HdrFormat::DolbyVision);
        assert_eq!(p.audio_tag, Some(velox_model::AudioCodecTag::Atmos));
        assert_eq!(p.release_group.as_deref(), Some("OrchidRip"));
    }

    #[test]
    fn parses_tv_multi_episode() {
        let p = parse_media_filename(
            "Shiftline.S02E01-E02.2160p.ATVP.WEB-DL.DDP5.1.Atmos.DV.H.265-HarborRip.mkv",
        );
        assert_eq!(p.kind, MediaKind::Episode);
        assert_eq!(p.clean_title, "Shiftline");
        assert_eq!(p.season, Some(2));
        assert_eq!(p.episode, Some(1));
        assert_eq!(p.episode_end, Some(2));
        assert_eq!(p.hdr_format, velox_model::HdrFormat::DolbyVision);
    }

    #[test]
    fn parses_anime_fansub_naming() {
        let p = parse_media_filename("[OrchidSub] Aster - 28 [1080p][FLAC].mkv");
        assert_eq!(p.kind, MediaKind::Episode);
        assert_eq!(p.clean_title, "Aster");
        assert_eq!(p.season, Some(1));
        assert_eq!(p.episode, Some(28));
        assert_eq!(p.resolution.as_deref(), Some("1080p"));
        assert_eq!(p.audio_tag, Some(velox_model::AudioCodecTag::Flac));
    }

    #[test]
    fn legacy_unknown_camcorder() {
        let p = parse_media_filename("VID_20240101_120000.mp4");
        assert_eq!(p.kind, MediaKind::Unknown);
    }
}
