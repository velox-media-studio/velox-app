//! Quality badges shown next to a video. The rules live here so that every
//! platform only draws the list it is given.

use serde::{Deserialize, Serialize};

use crate::library::{
    RESOLUTION_1080_MIN_LONG, RESOLUTION_1080_MIN_SHORT, RESOLUTION_1440_MIN_LONG,
    RESOLUTION_1440_MIN_SHORT, RESOLUTION_4K_MIN_LONG, RESOLUTION_4K_MIN_SHORT,
    RESOLUTION_720_MIN_LONG, RESOLUTION_720_MIN_SHORT,
};
use crate::HdrFormat;

pub const RESOLUTION_8K_MIN_LONG: u32 = 7600;
pub const RESOLUTION_8K_MIN_SHORT: u32 = 4200;
/// 48 fps material rounds to this; anything slower is ordinary video.
pub const HIGH_FRAME_RATE_MIN_MILLI: u32 = 47_500;

/// One badge. The declaration order is the display order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum QualityBadge {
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

impl QualityBadge {
    pub fn is_resolution(self) -> bool {
        self <= QualityBadge::Sd
    }

    pub fn is_dynamic_range(self) -> bool {
        (QualityBadge::DolbyVision..=QualityBadge::Hlg).contains(&self)
    }

    /// Whether a poster carries this badge: 8K, 4K and the dynamic range.
    pub fn on_poster(self) -> bool {
        self <= QualityBadge::Uhd4k || self.is_dynamic_range()
    }
}

/// Audio formats worth a badge, worst first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum AudioKind {
    DtsHd,
    TrueHd,
    DtsX,
    Atmos,
}

impl AudioKind {
    /// Reads the codec name and profile, as the file header reader and the
    /// player both spell them ("DTS-HD MA + DTS:X", "Atmos").
    pub fn classify(codec: Option<&str>, profile: Option<&str>) -> Option<Self> {
        let profile = profile.unwrap_or("").to_ascii_lowercase();
        if profile.contains("atmos") {
            Some(Self::Atmos)
        } else if profile.contains("dts:x") {
            Some(Self::DtsX)
        } else if codec.is_some_and(|codec| codec.eq_ignore_ascii_case("truehd")) {
            Some(Self::TrueHd)
        } else if profile.contains("dts-hd") {
            Some(Self::DtsHd)
        } else {
            None
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::DtsHd => "dts_hd",
            Self::TrueHd => "truehd",
            Self::DtsX => "dts_x",
            Self::Atmos => "atmos",
        }
    }

    pub fn from_stored(value: &str) -> Option<Self> {
        [Self::DtsHd, Self::TrueHd, Self::DtsX, Self::Atmos]
            .into_iter()
            .find(|kind| kind.as_str() == value)
    }
}

/// Whether an audio track title marks a commentary, which never decides the
/// sound badge.
pub fn is_commentary_title(title: &str) -> bool {
    let title = title.to_lowercase();
    ["commentary", "评论", "評論", "讲解", "講解"]
        .iter()
        .any(|word| title.contains(word))
}

/// What the badges are made from. Unknown values stay empty.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct QualityFacts {
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub hdr: Option<HdrFormat>,
    /// Set when HDR10+ data is present, also next to Dolby Vision.
    pub has_hdr10_plus: bool,
    pub best_audio: Option<AudioKind>,
    /// Channels of the best track, or of the default one without such a track.
    pub audio_channels: Option<u32>,
    pub frame_rate_milli: Option<u32>,
}

impl QualityFacts {
    pub fn badges(&self) -> Vec<QualityBadge> {
        let mut badges = Vec::new();
        badges.extend(resolution_badge(self.width, self.height));

        let dolby = self.hdr == Some(HdrFormat::DolbyVision);
        let plus = self.has_hdr10_plus || self.hdr == Some(HdrFormat::Hdr10Plus);
        if dolby {
            badges.push(QualityBadge::DolbyVision);
        }
        if plus {
            badges.push(QualityBadge::Hdr10Plus);
        }
        if !dolby && !plus {
            match self.hdr {
                Some(HdrFormat::Hdr10) => badges.push(QualityBadge::Hdr10),
                Some(HdrFormat::Hlg) => badges.push(QualityBadge::Hlg),
                _ => {}
            }
        }

        badges.extend(self.best_audio.map(|kind| match kind {
            AudioKind::Atmos => QualityBadge::DolbyAtmos,
            AudioKind::DtsX => QualityBadge::DtsX,
            AudioKind::TrueHd => QualityBadge::TrueHd,
            AudioKind::DtsHd => QualityBadge::DtsHd,
        }));
        badges.extend(match self.audio_channels {
            Some(8..) => Some(QualityBadge::Surround71),
            Some(7) => Some(QualityBadge::Surround61),
            Some(6) => Some(QualityBadge::Surround51),
            _ => None,
        });

        if let Some(milli) = self
            .frame_rate_milli
            .filter(|milli| *milli >= HIGH_FRAME_RATE_MIN_MILLI)
        {
            badges.push(QualityBadge::FrameRate {
                fps: milli.saturating_add(500) / 1000,
            });
        }
        badges
    }
}

/// Goes by the longer and shorter side, so a picture stored upright gets the
/// same badge as the same picture lying down.
fn resolution_badge(width: Option<u32>, height: Option<u32>) -> Option<QualityBadge> {
    let (width, height) = (width?, height?);
    if width == 0 || height == 0 {
        return None;
    }
    let (long, short) = (width.max(height), width.min(height));
    let at_least = |min_long, min_short| long >= min_long || short >= min_short;
    Some(
        if at_least(RESOLUTION_8K_MIN_LONG, RESOLUTION_8K_MIN_SHORT) {
            QualityBadge::Uhd8k
        } else if at_least(RESOLUTION_4K_MIN_LONG, RESOLUTION_4K_MIN_SHORT) {
            QualityBadge::Uhd4k
        } else if at_least(RESOLUTION_1440_MIN_LONG, RESOLUTION_1440_MIN_SHORT) {
            QualityBadge::Qhd1440
        } else if at_least(RESOLUTION_1080_MIN_LONG, RESOLUTION_1080_MIN_SHORT) {
            QualityBadge::Hd1080
        } else if at_least(RESOLUTION_720_MIN_LONG, RESOLUTION_720_MIN_SHORT) {
            QualityBadge::Hd720
        } else {
            QualityBadge::Sd
        },
    )
}

#[cfg(test)]
mod tests {
    use super::AudioKind::{Atmos, DtsHd, DtsX, TrueHd};
    use super::QualityBadge as B;
    use super::*;
    use crate::library::{resolution_bucket, ResolutionBucket};
    use crate::HdrFormat::{DolbyVision, Hdr10, Hdr10Plus, Hlg, Sdr};

    fn size(width: u32, height: u32) -> QualityFacts {
        QualityFacts {
            width: Some(width),
            height: Some(height),
            ..Default::default()
        }
    }

    fn range(hdr: HdrFormat, has_hdr10_plus: bool) -> QualityFacts {
        QualityFacts {
            hdr: Some(hdr),
            has_hdr10_plus,
            ..Default::default()
        }
    }

    fn sound(best_audio: Option<AudioKind>, channels: u32) -> QualityFacts {
        QualityFacts {
            best_audio,
            audio_channels: Some(channels),
            ..Default::default()
        }
    }

    fn rate(milli: u32) -> QualityFacts {
        QualityFacts {
            frame_rate_milli: Some(milli),
            ..Default::default()
        }
    }

    #[test]
    fn rule_table() {
        let cases: Vec<(QualityFacts, Vec<B>)> = vec![
            (size(7680, 4320), vec![B::Uhd8k]),
            (size(7600, 3000), vec![B::Uhd8k]),
            (size(6000, 4200), vec![B::Uhd8k]),
            (size(7599, 4199), vec![B::Uhd4k]),
            (size(3840, 2160), vec![B::Uhd4k]),
            (size(3840, 1600), vec![B::Uhd4k]),
            (size(3800, 1000), vec![B::Uhd4k]),
            (size(3000, 2100), vec![B::Uhd4k]),
            (size(3799, 2099), vec![B::Qhd1440]),
            (size(2560, 1440), vec![B::Qhd1440]),
            (size(2500, 1000), vec![B::Qhd1440]),
            (size(1920, 1400), vec![B::Qhd1440]),
            (size(2499, 1399), vec![B::Hd1080]),
            (size(1920, 1080), vec![B::Hd1080]),
            (size(1900, 800), vec![B::Hd1080]),
            (size(1440, 1080), vec![B::Hd1080]),
            (size(1899, 999), vec![B::Hd720]),
            (size(1280, 720), vec![B::Hd720]),
            (size(960, 720), vec![B::Hd720]),
            (size(1199, 699), vec![B::Sd]),
            (size(720, 480), vec![B::Sd]),
            (size(1080, 1920), vec![B::Hd1080]),
            (size(720, 1280), vec![B::Hd720]),
            (size(2160, 3840), vec![B::Uhd4k]),
            (size(0, 1080), vec![]),
            (
                QualityFacts {
                    width: Some(1920),
                    ..Default::default()
                },
                vec![],
            ),
            (QualityFacts::default(), vec![]),
            (range(Sdr, false), vec![]),
            (range(Hdr10, false), vec![B::Hdr10]),
            (range(Hlg, false), vec![B::Hlg]),
            (range(Hdr10Plus, false), vec![B::Hdr10Plus]),
            (range(DolbyVision, false), vec![B::DolbyVision]),
            (range(DolbyVision, true), vec![B::DolbyVision, B::Hdr10Plus]),
            (range(Hdr10, true), vec![B::Hdr10Plus]),
            (sound(Some(Atmos), 8), vec![B::DolbyAtmos, B::Surround71]),
            (sound(Some(DtsX), 7), vec![B::DtsX, B::Surround61]),
            (sound(Some(TrueHd), 6), vec![B::TrueHd, B::Surround51]),
            (sound(Some(DtsHd), 2), vec![B::DtsHd]),
            (sound(None, 16), vec![B::Surround71]),
            (sound(None, 8), vec![B::Surround71]),
            (sound(None, 7), vec![B::Surround61]),
            (sound(None, 6), vec![B::Surround51]),
            (sound(None, 5), vec![]),
            (sound(None, 2), vec![]),
            (rate(23_976), vec![]),
            (rate(30_000), vec![]),
            (rate(47_499), vec![]),
            (rate(47_500), vec![B::FrameRate { fps: 48 }]),
            (rate(50_000), vec![B::FrameRate { fps: 50 }]),
            (rate(59_940), vec![B::FrameRate { fps: 60 }]),
            (rate(119_880), vec![B::FrameRate { fps: 120 }]),
            (
                QualityFacts {
                    width: Some(3840),
                    height: Some(2160),
                    hdr: Some(DolbyVision),
                    has_hdr10_plus: true,
                    best_audio: Some(Atmos),
                    audio_channels: Some(8),
                    frame_rate_milli: Some(59_940),
                },
                vec![
                    B::Uhd4k,
                    B::DolbyVision,
                    B::Hdr10Plus,
                    B::DolbyAtmos,
                    B::Surround71,
                    B::FrameRate { fps: 60 },
                ],
            ),
        ];
        assert!(cases.len() >= 40);
        for (facts, expected) in cases {
            let badges = facts.badges();
            assert_eq!(badges, expected, "{facts:?}");
            assert!(badges.is_sorted(), "{facts:?}");
        }
    }

    #[test]
    fn filter_bucket_agrees_with_the_badge() {
        let sides = [
            1, 699, 700, 999, 1000, 1080, 1199, 1200, 1399, 1400, 1899, 1900, 1920, 2099, 2100,
            2499, 2500, 3799, 3800, 4199, 4200, 7599, 7600,
        ];
        for width in sides {
            for height in sides {
                let expected = match size(width, height).badges()[0] {
                    B::Uhd8k | B::Uhd4k => ResolutionBucket::Uhd4k,
                    B::Qhd1440 => ResolutionBucket::Qhd1440,
                    B::Hd1080 => ResolutionBucket::FullHd1080,
                    B::Hd720 => ResolutionBucket::Hd720,
                    _ => ResolutionBucket::Sd,
                };
                assert_eq!(
                    resolution_bucket(Some(width), Some(height)),
                    Some(expected),
                    "{width}x{height}"
                );
            }
        }
    }

    #[test]
    fn audio_kind_from_codec_and_profile() {
        let cases = [
            ("truehd", Some("Atmos"), Some(Atmos)),
            ("truehd", Some("Dolby TrueHD + Dolby Atmos"), Some(Atmos)),
            (
                "eac3",
                Some("Dolby Digital Plus + Dolby Atmos"),
                Some(Atmos),
            ),
            ("dts", Some("DTS:X"), Some(DtsX)),
            ("dts", Some("DTS-HD MA + DTS:X"), Some(DtsX)),
            ("truehd", None, Some(TrueHd)),
            ("dts", Some("DTS-HD MA"), Some(DtsHd)),
            ("dts", Some("DTS-HD HRA"), Some(DtsHd)),
            ("dts", Some("DTS"), None),
            ("aac", Some("LC"), None),
        ];
        for (codec, profile, expected) in cases {
            assert_eq!(AudioKind::classify(Some(codec), profile), expected);
        }
        assert!(is_commentary_title("Director's Commentary"));
        assert!(is_commentary_title("导演讲解"));
        assert!(!is_commentary_title("English 7.1"));
    }
}
