//! The badges as the apps receive them.

use velox_model::quality::QualityBadge;
use velox_player::PlaybackDetails;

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

impl From<FfiQualityBadge> for QualityBadge {
    fn from(value: FfiQualityBadge) -> Self {
        match value {
            FfiQualityBadge::Uhd8k => Self::Uhd8k,
            FfiQualityBadge::Uhd4k => Self::Uhd4k,
            FfiQualityBadge::Qhd1440 => Self::Qhd1440,
            FfiQualityBadge::Hd1080 => Self::Hd1080,
            FfiQualityBadge::Hd720 => Self::Hd720,
            FfiQualityBadge::Sd => Self::Sd,
            FfiQualityBadge::DolbyVision => Self::DolbyVision,
            FfiQualityBadge::Hdr10Plus => Self::Hdr10Plus,
            FfiQualityBadge::Hdr10 => Self::Hdr10,
            FfiQualityBadge::Hlg => Self::Hlg,
            FfiQualityBadge::DolbyAtmos => Self::DolbyAtmos,
            FfiQualityBadge::DtsX => Self::DtsX,
            FfiQualityBadge::TrueHd => Self::TrueHd,
            FfiQualityBadge::DtsHd => Self::DtsHd,
            FfiQualityBadge::Surround71 => Self::Surround71,
            FfiQualityBadge::Surround61 => Self::Surround61,
            FfiQualityBadge::Surround51 => Self::Surround51,
            FfiQualityBadge::FrameRate { fps } => Self::FrameRate { fps },
        }
    }
}

pub(crate) fn ffi_badges(badges: Vec<QualityBadge>) -> Vec<FfiQualityBadge> {
    badges.into_iter().map(Into::into).collect()
}

/// Badges of what is playing, with the sound of the current track.
pub(crate) fn playing_badges(details: &PlaybackDetails) -> Vec<FfiQualityBadge> {
    ffi_badges(velox_core::playing_badges(details))
}

/// The player only names Dolby Vision; HDR10+ beside it is known from the
/// file's record.
pub(crate) fn add_recorded_hdr10_plus(
    badges: &mut Vec<FfiQualityBadge>,
    recorded: impl FnOnce() -> Option<Vec<QualityBadge>>,
) {
    let mut core_badges: Vec<QualityBadge> = badges.iter().copied().map(Into::into).collect();
    velox_core::add_recorded_hdr10_plus(&mut core_badges, recorded);
    *badges = ffi_badges(core_badges);
}
