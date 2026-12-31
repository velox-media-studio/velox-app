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
    let (width, height) = name_size(stem).unzip();
    let formats = detect_hdr_formats(stem);
    let hdr = [
        HdrFormat::DolbyVision,
        HdrFormat::Hdr10Plus,
        HdrFormat::Hdr10,
        HdrFormat::Hlg,
    ]
    .into_iter()
    .find(|format| formats.contains(format));
    let best_audio = detect_audio_tracks(stem)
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
    let channels = re_cell(&CHANNELS, r"(?:^|[^0-9])([567])\.1(?:ch)?(?:$|[^0-9])")
        .captures_iter(stem)
        .filter_map(|found| found[1].parse::<u32>().ok())
        .max()
        .map(|front| front + 1);

    static FPS: OnceLock<Regex> = OnceLock::new();
    let frame_rate_milli = re_cell(
        &FPS,
        r"(?i)(?:^|[^A-Za-z0-9])(48|50|59\.94|60|119\.88|120)[ ._-]?fps(?:$|[^A-Za-z0-9])",
    )
    .captures(stem)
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
    use velox_model::quality::QualityBadge as B;

    use super::*;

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
        ];
        assert!(cases.len() >= 25);
        for (name, expected) in cases {
            assert_eq!(file_badges(name, None), *expected, "{name}");
        }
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
