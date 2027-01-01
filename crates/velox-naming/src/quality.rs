//! Badges for a video whose header has not been read, going by its file name.

use std::sync::OnceLock;

use regex::Regex;
use velox_model::quality::{AudioKind, QualityBadge, QualityFacts};
use velox_model::HdrFormat;

use crate::naming::release::{detect_audio_tracks, detect_hdr_formats, detect_resolution};
use crate::naming::tokens::re_cell;

/// The header's facts win once they are known; until then the name is all
/// there is.
pub fn file_badges(file_name: &str, header: Option<&QualityFacts>) -> Vec<QualityBadge> {
    match header {
        Some(facts) => facts.badges(),
        None => quality_from_name(file_name).badges(),
    }
}

pub fn quality_from_name(file_name: &str) -> QualityFacts {
    let stem = file_name
        .rsplit_once('.')
        .map_or(file_name, |(stem, _)| stem);
    let found = Mentions::of(stem);
    // A rate written onto the size, as in "4K60", hides both.
    static GLUED: OnceLock<Regex> = OnceLock::new();
    let stem = &*if found.size {
        re_cell(&GLUED, r"(?i)(8k|4k|2160p|1080p|720p)(48|50|60|120)").replace_all(stem, "$1 $2")
    } else {
        stem.into()
    };
    let (width, height) = found.size.then(|| name_size(stem)).flatten().unzip();
    let formats = if found.range {
        detect_hdr_formats(stem)
    } else {
        Vec::new()
    };
    let hdr = [
        HdrFormat::DolbyVision,
        HdrFormat::Hdr10Plus,
        HdrFormat::Hdr10,
        HdrFormat::Hlg,
    ]
    .into_iter()
    .find(|format| formats.contains(format));
    let tracks = if found.sound {
        detect_audio_tracks(stem)
    } else {
        Vec::new()
    };
    let best_audio = tracks
        .iter()
        .filter_map(|token| {
            if token.starts_with("Atmos") {
                Some(AudioKind::Atmos)
            } else if token.starts_with("DTS-X") {
                Some(AudioKind::DtsX)
            } else if token.starts_with("TrueHD") {
                Some(AudioKind::TrueHd)
            } else if token.starts_with("DTS-HD") {
                Some(AudioKind::DtsHd)
            } else {
                None
            }
        })
        .max();

    static CHANNELS: OnceLock<Regex> = OnceLock::new();
    let channels = found
        .channels
        .then(|| {
            re_cell(&CHANNELS, r"(?:^|[^0-9])([567])\.1(?:ch)?(?:$|[^0-9])")
                .captures_iter(stem)
                .filter_map(|found| found[1].parse::<u32>().ok())
                .max()
        })
        .flatten()
        .map(|front| front + 1);

    static FPS: OnceLock<Regex> = OnceLock::new();
    let frame_rate_milli = found
        .rate
        .then(|| {
            re_cell(
                &FPS,
                r"(?i)(?:^|[^A-Za-z0-9])(48|50|59\.94|60|119\.88|120)[ ._-]?fps(?:$|[^A-Za-z0-9])",
            )
            .captures(stem)
        })
        .flatten()
        .and_then(|found| found[1].parse::<f64>().ok())
        .map(|fps| (fps * 1000.0).round() as u32);

    QualityFacts {
        width,
        height,
        hdr,
        has_hdr10_plus: formats.contains(&HdrFormat::Hdr10Plus),
        best_audio,
        audio_channels: channels,
        frame_rate_milli,
    }
}

/// Which patterns a name could match, found in one pass. They cost far more
/// than this, and a folder of thousands of names is turned into badges at
/// once. Each arm has to cover everything its pattern can match.
#[derive(Default)]
struct Mentions {
    size: bool,
    range: bool,
    sound: bool,
    channels: bool,
    rate: bool,
}

impl Mentions {
    fn of(stem: &str) -> Self {
        let lower = stem.to_ascii_lowercase();
        let mut found = Self::default();
        let mut rest = lower.as_bytes();
        while !rest.is_empty() {
            match rest {
                [b'4', b'3', b'2', b'0', ..]
                | [b'2', b'1', b'6', b'0', ..]
                | [b'1', b'4', b'4', b'0', ..]
                | [b'1', b'0', b'8', b'0', ..]
                | [b'7', b'2', b'0', ..]
                | [b'5', b'7', b'6', ..]
                | [b'4', b'8', b'0', ..]
                | [b'3', b'6', b'0', ..]
                | [b'4' | b'8', b'k', ..]
                | [b'u', b'h', b'd', ..] => found.size = true,
                [b'h', b'd', b'r', ..]
                | [b'h', b'l', b'g', ..]
                | [b'd', b'v', ..]
                | [b'd', b'o', b'v', b'i', ..]
                | [b'd', b'o', b'l', b'b', b'y', ..] => found.range = true,
                _ if rest.starts_with("杜比视界".as_bytes()) => found.range = true,
                _ if rest.starts_with("全景声".as_bytes()) => found.sound = true,
                [b'a', b't', b'm', b'o', b's', ..]
                | [b'd', b't', b's', ..]
                | [b't', b'r', b'u', b'e', b'h', b'd', ..] => found.sound = true,
                [b'.', b'1', ..] => found.channels = true,
                [b'f', b'p', b's', ..] => found.rate = true,
                _ => {}
            }
            rest = &rest[1..];
        }
        found
    }
}

/// A typical picture size for the resolution the name states.
fn name_size(stem: &str) -> Option<(u32, u32)> {
    static LARGE: OnceLock<Regex> = OnceLock::new();
    let large = re_cell(
        &LARGE,
        r"(?i)(?:^|[^A-Za-z0-9])(4320p|8k|1440p)(?:$|[^A-Za-z0-9])",
    );
    if let Some(found) = large.captures(stem) {
        return Some(if found[1].eq_ignore_ascii_case("1440p") {
            (2560, 1440)
        } else {
            (7680, 4320)
        });
    }
    Some(match detect_resolution(stem)?.as_str() {
        "2160p" => (3840, 2160),
        "1440p" => (2560, 1440),
        "1080p" | "1080i" => (1920, 1080),
        "720p" => (1280, 720),
        _ => (720, 480),
    })
}

#[cfg(test)]
mod tests {
    use velox_model::library::FolderKind;
    use velox_model::quality::QualityBadge as B;

    use super::*;
    use crate::naming::parse_folder;

    #[test]
    fn badges_from_names() {
        let cases: &[(&str, &[B])] = &[
            ("Sample.Harbor.2160p.mkv", &[B::Uhd4k]),
            ("Sample Harbor 4K.mp4", &[B::Uhd4k]),
            ("Sample.Harbor.UHD.BluRay.mkv", &[B::Uhd4k]),
            ("Sample.Harbor.8K.HDR.mkv", &[B::Uhd8k, B::Hdr10]),
            ("Sample.Harbor.4320p.mkv", &[B::Uhd8k]),
            ("Sample.Harbor.1440p.mkv", &[B::Qhd1440]),
            ("Sample.Harbor.2560x1440.mkv", &[B::Qhd1440]),
            ("Sample.Harbor.1080p.mkv", &[B::Hd1080]),
            ("Sample.Harbor.1080i.HDTV.ts", &[B::Hd1080]),
            ("Sample.Harbor.720p.mkv", &[B::Hd720]),
            ("Sample.Harbor.480p.avi", &[B::Sd]),
            ("Sample.Harbor.2160p.HDR10.mkv", &[B::Uhd4k, B::Hdr10]),
            ("Sample.Harbor.2160p.HDR10+.mkv", &[B::Uhd4k, B::Hdr10Plus]),
            (
                "Sample.Harbor.2160p.DV.HDR10Plus.mkv",
                &[B::Uhd4k, B::DolbyVision, B::Hdr10Plus],
            ),
            (
                "Sample.Harbor.2160p.DoVi.HDR.mkv",
                &[B::Uhd4k, B::DolbyVision],
            ),
            ("Sample.Harbor.Dolby.Vision.mkv", &[B::DolbyVision]),
            ("Sample.Harbor.2160p.HLG.mkv", &[B::Uhd4k, B::Hlg]),
            (
                "Sample.Harbor.1080p.TrueHD.7.1.Atmos.mkv",
                &[B::Hd1080, B::DolbyAtmos, B::Surround71],
            ),
            (
                "Sample.Harbor.1080p.DDP5.1.Atmos.mkv",
                &[B::Hd1080, B::DolbyAtmos, B::Surround51],
            ),
            ("Sample.Harbor.DTS-X.7.1.mkv", &[B::DtsX, B::Surround71]),
            ("Sample.Harbor.TrueHD.5.1.mkv", &[B::TrueHd, B::Surround51]),
            (
                "Sample.Harbor.DTS-HD.MA.6.1.mkv",
                &[B::DtsHd, B::Surround61],
            ),
            ("Sample.Harbor.AAC.5.1.mp4", &[B::Surround51]),
            ("Sample.Harbor.AAC.2.0.mp4", &[]),
            (
                "Sample.Harbor.2160p.60fps.mkv",
                &[B::Uhd4k, B::FrameRate { fps: 60 }],
            ),
            ("Sample Harbor 120 FPS.mkv", &[B::FrameRate { fps: 120 }]),
            ("Sample.Harbor.50fps.ts", &[B::FrameRate { fps: 50 }]),
            ("Sample.Harbor.59.94fps.ts", &[B::FrameRate { fps: 60 }]),
            ("Sample.Harbor.24fps.mkv", &[]),
            ("Sample.Harbor.mkv", &[]),
            ("片段_4K60帧_HDR.mkv", &[B::Uhd4k, B::Hdr10]),
            (
                "8K 120FPS HDR Vivid®HDR 10+®杜比视界® 杜比全景声.mkv",
                &[
                    B::Uhd8k,
                    B::DolbyVision,
                    B::Hdr10Plus,
                    B::DolbyAtmos,
                    B::FrameRate { fps: 120 },
                ],
            ),
            (
                "雾港.2160p.杜比视界.HDR10＋.mkv",
                &[B::Uhd4k, B::DolbyVision, B::Hdr10Plus],
            ),
            (
                "雾港 4K HDR Vivid 全景声.mp4",
                &[B::Uhd4k, B::Hdr10, B::DolbyAtmos],
            ),
            ("雾港.HDR 10+.mkv", &[B::Hdr10Plus]),
            ("雾港.HDR.10+.mkv", &[B::Hdr10Plus]),
            ("雾港.HDR-10+™.mkv", &[B::Hdr10Plus]),
            ("雾港.HDR10 Plus®.mkv", &[B::Hdr10Plus]),
            ("雾港.HDR 10.mkv", &[B::Hdr10]),
            ("雾港.HDR 10bit.mkv", &[B::Hdr10]),
            ("雾港.HDRVivid.mkv", &[B::Hdr10]),
            ("雾港.HDR Vivid®.mkv", &[B::Hdr10]),
            ("雾港.CUVA HDR.mkv", &[B::Hdr10]),
            ("雾港杜比视界版.mkv", &[B::DolbyVision]),
            ("雾港全景声Remux.mkv", &[B::DolbyAtmos]),
            ("Sample.Harbor.Dolby.Atmos.mkv", &[B::DolbyAtmos]),
            ("Sample.Harbor.DVD.HDRip.mkv", &[]),
        ];
        assert!(cases.len() >= 25);
        for (name, expected) in cases {
            assert_eq!(file_badges(name, None), *expected, "{name}");
        }
    }

    #[test]
    fn new_marks_stay_out_of_titles() {
        for name in [
            "雾港.2160p.杜比视界.HDR10＋.mkv",
            "雾港 4K HDR Vivid 全景声.mp4",
            "雾港.HDR Vivid®HDR 10+®杜比视界®.mkv",
            "雾港.HDR 10 Plus.杜比全景声.mkv",
            "雾港.CUVA HDR.mkv",
            "雾港杜比视界.mkv",
            "雾港 全景声.mkv",
            "雾港 8K 杜比视界.mkv",
            "雾港.4320p.HDR.mkv",
            "雾港.1440p.mkv",
        ] {
            let parsed = parse_folder("", &[name], FolderKind::Movie);
            assert_eq!(parsed[0].titles[0].text, "雾港", "{name}");
        }
    }

    #[test]
    fn a_name_of_only_quality_words_keeps_a_title() {
        let name = "8K 120FPS HDR Vivid®HDR 10+®杜比视界® 杜比全景声.mkv";
        let parsed = parse_folder("", &[name], FolderKind::Movie);
        let title = parsed[0].titles.first().map(|title| title.text.as_str());
        eprintln!("title: {title:?}");
        assert!(title.is_some_and(|title| !title.trim().is_empty()));
    }

    #[test]
    fn header_facts_win_over_the_name() {
        let header = QualityFacts {
            width: Some(1280),
            height: Some(720),
            ..Default::default()
        };
        assert_eq!(
            file_badges("Sample.Harbor.2160p.HDR.mkv", Some(&header)),
            vec![B::Hd720]
        );
    }
}
