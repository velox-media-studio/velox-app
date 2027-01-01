//! Quality badge calculation for currently playing media.

use velox_model::quality::{AudioKind, QualityBadge, QualityFacts};
use velox_model::HdrFormat;
use velox_player::{HdrType, PlaybackDetails};

/// Badges of what is playing, with the sound of the current track.
pub fn playing_badges(details: &PlaybackDetails) -> Vec<QualityBadge> {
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
    facts.badges()
}

/// The player only names Dolby Vision; HDR10+ beside it is known from the
/// file's record.
pub fn add_recorded_hdr10_plus(
    badges: &mut Vec<QualityBadge>,
    recorded: impl FnOnce() -> Option<Vec<QualityBadge>>,
) {
    let Some(dolby) = badges
        .iter()
        .position(|badge| *badge == QualityBadge::DolbyVision)
    else {
        return;
    };
    if !badges.contains(&QualityBadge::Hdr10Plus)
        && recorded().is_some_and(|known| known.contains(&QualityBadge::Hdr10Plus))
    {
        badges.insert(dolby + 1, QualityBadge::Hdr10Plus);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use QualityBadge::{DolbyVision, Hd1080, Hdr10, Hdr10Plus, Uhd4k};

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
