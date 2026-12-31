//! The badges as the apps receive them.

use velox_model::quality::{AudioKind, QualityBadge, QualityFacts};
use velox_model::HdrFormat;
use velox_player::{HdrType, PlaybackDetails};

/// One quality badge. Lists arrive in the order they are drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiQualityBadge {
    Uhd8k,
    Uhd4k,
    Qhd1440,
    Hd1080,
    Hd720,
    Sd,
    DolbyVision,
    Hdr10Plus,
    Hdr10,
    Hlg,
    DolbyAtmos,
    DtsX,
    TrueHd,
    DtsHd,
    Surround71,
    Surround61,
    Surround51,
    FrameRate { fps: u32 },
}

impl From<QualityBadge> for FfiQualityBadge {
    fn from(value: QualityBadge) -> Self {
        match value {
            QualityBadge::Uhd8k => Self::Uhd8k,
            QualityBadge::Uhd4k => Self::Uhd4k,
            QualityBadge::Qhd1440 => Self::Qhd1440,
            QualityBadge::Hd1080 => Self::Hd1080,
            QualityBadge::Hd720 => Self::Hd720,
            QualityBadge::Sd => Self::Sd,
            QualityBadge::DolbyVision => Self::DolbyVision,
            QualityBadge::Hdr10Plus => Self::Hdr10Plus,
            QualityBadge::Hdr10 => Self::Hdr10,
            QualityBadge::Hlg => Self::Hlg,
            QualityBadge::DolbyAtmos => Self::DolbyAtmos,
            QualityBadge::DtsX => Self::DtsX,
            QualityBadge::TrueHd => Self::TrueHd,
            QualityBadge::DtsHd => Self::DtsHd,
            QualityBadge::Surround71 => Self::Surround71,
            QualityBadge::Surround61 => Self::Surround61,
            QualityBadge::Surround51 => Self::Surround51,
            QualityBadge::FrameRate { fps } => Self::FrameRate { fps },
        }
    }
}

pub(crate) fn ffi_badges(badges: Vec<QualityBadge>) -> Vec<FfiQualityBadge> {
    badges.into_iter().map(Into::into).collect()
}

/// Badges of what is playing, with the sound of the current track.
pub(crate) fn playing_badges(details: &PlaybackDetails) -> Vec<FfiQualityBadge> {
    // Cover art of a music file is not a video.
    let video = details.video.as_ref().filter(|video| !video.album_art);
    let audio = details.audio.as_ref();
    let facts = QualityFacts {
        width: video.and_then(|video| video.width),
        height: video.and_then(|video| video.height),
        hdr: video.and_then(|video| video.hdr).map(|hdr| match hdr {
            HdrType::Sdr => HdrFormat::Sdr,
            HdrType::Hdr10 => HdrFormat::Hdr10,
            HdrType::Hdr10Plus => HdrFormat::Hdr10Plus,
            HdrType::Hlg => HdrFormat::Hlg,
            HdrType::DolbyVision => HdrFormat::DolbyVision,
        }),
        has_hdr10_plus: false,
        best_audio: audio.and_then(|audio| {
            AudioKind::classify(audio.codec.as_deref(), audio.profile.as_deref())
        }),
        audio_channels: audio.and_then(|audio| audio.channels),
        frame_rate_milli: video
            .and_then(|video| video.fps)
            .map(|fps| (fps * 1000.0).round() as u32),
    };
    ffi_badges(facts.badges())
}

/// The player only names Dolby Vision; HDR10+ beside it is known from the
/// file's record.
pub(crate) fn add_recorded_hdr10_plus(
    badges: &mut Vec<FfiQualityBadge>,
    recorded: impl FnOnce() -> Option<Vec<QualityBadge>>,
) {
    let Some(dolby) = badges
        .iter()
        .position(|badge| *badge == FfiQualityBadge::DolbyVision)
    else {
        return;
    };
    if !badges.contains(&FfiQualityBadge::Hdr10Plus)
        && recorded().is_some_and(|known| known.contains(&QualityBadge::Hdr10Plus))
    {
        badges.insert(dolby + 1, FfiQualityBadge::Hdr10Plus);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use FfiQualityBadge::{DolbyVision, Hd1080, Hdr10, Hdr10Plus, Uhd4k};

    #[test]
    fn recorded_hdr10_plus_joins_only_a_dolby_vision_picture() {
        let recorded = || Some(vec![QualityBadge::Hdr10Plus]);
        let mut badges = vec![Uhd4k, DolbyVision];
        add_recorded_hdr10_plus(&mut badges, recorded);
        assert_eq!(badges, vec![Uhd4k, DolbyVision, Hdr10Plus]);
        add_recorded_hdr10_plus(&mut badges, recorded);
        assert_eq!(badges.len(), 3, "not twice");

        let mut badges = vec![Hd1080, Hdr10];
        add_recorded_hdr10_plus(&mut badges, || panic!("not looked up"));
        assert_eq!(badges, vec![Hd1080, Hdr10]);

        let mut badges = vec![DolbyVision];
        add_recorded_hdr10_plus(&mut badges, || None);
        assert_eq!(badges, vec![DolbyVision]);
    }
}
