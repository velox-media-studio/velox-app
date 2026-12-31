//! Pure rules for remembered tracks: how a track is described, and which track
//! of another file stands for the one that was chosen.

use crate::subtitles::{classify_subtitle_suffix, normalize_language_preference};
use velox_model::tracks::{TrackCodec, TrackDescription};
use velox_player::{MediaTrack, TrackType};

/// A language code in the form it is compared in, or `None` for a track that
/// names no language. The title only settles which Chinese script is meant.
pub(crate) fn language_of(lang: Option<&str>, title: Option<&str>) -> Option<String> {
    let lang = lang?.trim().to_lowercase();
    if matches!(
        lang.as_str(),
        "" | "und" | "unknown" | "mis" | "zxx" | "mul"
    ) {
        return None;
    }
    let parts: Vec<&str> = lang.split(['-', '_', '.', '@']).collect();
    let mut code = normalize_language_preference(&lang);
    // A region or a longer tag must not lose the script.
    if code == "cmn" || code.starts_with("zh") {
        let has = |names: &[&str]| parts.iter().any(|part| names.contains(part));
        code = if code == "zh-hans" || has(&["hans", "cn", "sg"]) {
            "zh-hans".into()
        } else if code == "zh-hant" || has(&["hant", "tw", "hk", "mo"]) {
            "zh-hant".into()
        } else {
            title.and_then(chinese_script).unwrap_or("zh").into()
        };
    }
    Some(code)
}

fn chinese_script(title: &str) -> Option<&'static str> {
    let lower = title.to_lowercase();
    let tagged = classify_subtitle_suffix(title).language;
    let says = |code: &str, words: &[&str]| {
        tagged.as_deref() == Some(code) || words.iter().any(|word| lower.contains(word))
    };
    let simplified = says("zh-Hans", &["简", "簡", "simplified"]);
    let traditional = says("zh-Hant", &["繁", "traditional"]);
    match (simplified, traditional) {
        (true, false) => Some("zh-hans"),
        (false, true) => Some("zh-hant"),
        _ => None,
    }
}

fn title_says(title: Option<&str>, words: &[&str]) -> bool {
    let Some(title) = title else {
        return false;
    };
    let lower = title.to_lowercase();
    words.iter().any(|word| lower.contains(word))
}

fn is_commentary(title: Option<&str>) -> bool {
    title_says(
        title,
        &["commentary", "评论", "評論", "解说", "解說", "コメンタリ"],
    )
}

fn is_forced(title: Option<&str>) -> bool {
    title_says(title, &["forced", "强制", "強制"])
}

fn is_hearing_impaired(title: Option<&str>) -> bool {
    let words = title.unwrap_or_default().to_lowercase();
    let sdh = words
        .split(|c: char| !c.is_alphanumeric())
        .any(|word| word == "sdh" || word == "cc");
    sdh || title_says(title, &["hearing impaired", "听障", "聽障"])
}

pub(crate) fn codec_family(codec: Option<&str>, profile: Option<&str>) -> TrackCodec {
    let Some(codec) = codec.map(str::to_ascii_lowercase) else {
        return TrackCodec::Other;
    };
    match codec.as_str() {
        "flac" | "alac" | "truehd" | "mlp" | "ape" | "wavpack" | "tta" => TrackCodec::Lossless,
        name if name.starts_with("pcm_") => TrackCodec::Lossless,
        "ac3" | "eac3" => TrackCodec::Dolby,
        "dts" if profile.is_some_and(|name| name.to_ascii_uppercase().contains("HD MA")) => {
            TrackCodec::Lossless
        }
        "dts" => TrackCodec::Dts,
        "aac" => TrackCodec::Aac,
        "ass" | "ssa" => TrackCodec::Ass,
        "subrip" | "srt" | "webvtt" | "vtt" | "mov_text" | "text" | "microdvd" | "sami" | "smi"
        | "subviewer" | "txt" => TrackCodec::Text,
        "hdmv_pgs_subtitle" | "pgssub" | "sup" | "dvd_subtitle" | "dvdsub" | "dvb_subtitle"
        | "dvbsub" | "xsub" | "idx" | "sub" => TrackCodec::Bitmap,
        _ => TrackCodec::Other,
    }
}

/// The tag of an external subtitle file: what follows the video's name, or the
/// whole name when it does not start with it.
pub(crate) fn file_tag(name: &str, video_stem: &str) -> Option<String> {
    let name = name.to_lowercase();
    let stem = name
        .rsplit_once('.')
        .map_or(name.as_str(), |(stem, _)| stem);
    let rest = stem
        .strip_prefix(&video_stem.to_lowercase())
        .unwrap_or(stem);
    let tag = rest.trim_matches(|c: char| !c.is_alphanumeric());
    (!tag.is_empty()).then(|| tag.to_string())
}

/// Describes a track of the player. Its place among its kind is filled in by
/// [`place`].
pub(crate) fn describe(track: &MediaTrack) -> TrackDescription {
    let title = track
        .title
        .as_deref()
        .map(str::trim)
        .filter(|title| !title.is_empty());
    TrackDescription {
        language: language_of(track.lang.as_deref(), title),
        title: title.map(str::to_string),
        codec: codec_family(track.codec.as_deref(), track.codec_profile.as_deref()),
        channels: track
            .channels
            .filter(|_| track.track_type == TrackType::Audio),
        commentary: is_commentary(title),
        forced: track.is_forced || is_forced(title),
        hearing_impaired: track.hearing_impaired || is_hearing_impaired(title),
        external: track.is_external,
        track_id: track.id,
        ..TrackDescription::default()
    }
}

/// Describes a subtitle file, whether or not the player has it.
pub(crate) fn describe_subtitle_file(
    title: Option<&str>,
    language: Option<&str>,
    extension: Option<&str>,
    forced: bool,
) -> TrackDescription {
    let title = title.map(str::trim).filter(|title| !title.is_empty());
    TrackDescription {
        language: language_of(language, title),
        title: title.map(str::to_string),
        codec: codec_family(extension, None),
        forced: forced || is_forced(title),
        hearing_impaired: is_hearing_impaired(title),
        external: true,
        ..TrackDescription::default()
    }
}

/// Numbers the tracks of one kind. Embedded and external ones are counted
/// apart, since external ones come and go.
pub(crate) fn place<T>(tracks: &mut [(T, TrackDescription)]) {
    for external in [false, true] {
        let group = tracks.iter_mut().filter(|(_, d)| d.external == external);
        let mut group: Vec<_> = group.collect();
        let count = group.len() as u32;
        for (ordinal, (_, description)) in group.iter_mut().enumerate() {
            description.ordinal = ordinal as u32;
            description.count = count;
        }
    }
}

/// How well two language codes agree: 2 the same, 1 Chinese of which one side
/// does not say the script. Simplified and Traditional do not agree.
fn language_quality(wanted: &str, found: &str) -> Option<u8> {
    if wanted == found {
        return Some(2);
    }
    let generic = |a: &str, b: &str| a == "zh" && b.starts_with("zh");
    (generic(wanted, found) || generic(found, wanted)).then_some(1)
}

fn title_likeness(wanted: Option<&str>, found: Option<&str>) -> u8 {
    fn words(text: &str) -> Vec<String> {
        text.to_lowercase()
            .split(|c: char| !c.is_alphanumeric())
            .filter(|word| !word.is_empty())
            .map(str::to_string)
            .collect()
    }
    match (wanted, found) {
        (Some(wanted), Some(found)) => {
            let (wanted, found) = (words(wanted), words(found));
            if wanted == found {
                3
            } else if wanted.iter().any(|word| found.contains(word)) {
                2
            } else {
                0
            }
        }
        (None, None) => 1,
        _ => 0,
    }
}

/// Larger is better. The fields are compared in the order written here.
#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Score {
    /// The very track: same file, and nothing about it has changed.
    same_track: bool,
    language: u8,
    same_commentary: bool,
    same_forced: bool,
    same_hearing_impaired: bool,
    title: u8,
    /// 2: external with the same tag; 1: external or embedded as before.
    external: u8,
    same_codec: bool,
    same_channels: bool,
    same_place: bool,
    nearness: std::cmp::Reverse<u32>,
}

/// `None` when `found` cannot stand for `wanted` at all.
///
/// The language decides first: a track in another language is no match, and
/// the usual automatic selection applies then. Two unlabelled tracks only
/// match when the title or the file tag is the same, or when the place among
/// the tracks and their number both are.
fn score(wanted: &TrackDescription, found: &TrackDescription) -> Option<Score> {
    let same_track = wanted.file_id.is_some() && wanted == found;
    let same_place = wanted.ordinal == found.ordinal && wanted.count == found.count;
    let same_tag = wanted.external_tag.is_some() && wanted.external_tag == found.external_tag;
    let language = match (&wanted.language, &found.language) {
        (Some(wanted), Some(found)) => language_quality(wanted, found)?,
        (None, None) => {
            let same_title = wanted.title.is_some() && wanted.title == found.title;
            let same_position = wanted.external == found.external && same_place;
            if !(same_track || same_title || same_tag || same_position) {
                return None;
            }
            0
        }
        _ => return None,
    };
    let external = if wanted.external && found.external && same_tag {
        2
    } else {
        u8::from(wanted.external == found.external)
    };
    Some(Score {
        same_track,
        language,
        same_commentary: wanted.commentary == found.commentary,
        same_forced: wanted.forced == found.forced,
        same_hearing_impaired: wanted.hearing_impaired == found.hearing_impaired,
        title: title_likeness(wanted.title.as_deref(), found.title.as_deref()),
        external,
        same_codec: wanted.codec == found.codec,
        same_channels: wanted.channels == found.channels,
        same_place,
        nearness: std::cmp::Reverse(wanted.ordinal.abs_diff(found.ordinal)),
    })
}

/// The candidate that stands best for `wanted`, the earliest among equals.
/// `file_id` is the file the candidates belong to.
pub(crate) fn best_match<T: Copy>(
    wanted: &TrackDescription,
    candidates: &[(T, TrackDescription)],
    file_id: Option<u64>,
) -> Option<T> {
    let mut best: Option<(Score, T)> = None;
    for (target, description) in candidates {
        let mut found = description.clone();
        found.file_id = file_id;
        let Some(score) = score(wanted, &found) else {
            continue;
        };
        if best.as_ref().is_none_or(|(top, _)| score > *top) {
            best = Some((score, *target));
        }
    }
    best.map(|(_, target)| target)
}

/// Language codes to hand the player before it loads a file.
pub(crate) fn player_languages(code: &str) -> Vec<String> {
    let codes: &[&str] = match code {
        "zh-hans" => &["zh-Hans", "chs", "sc"],
        "zh-hant" => &["zh-Hant", "cht", "tc"],
        "zh" => &["zh", "chi", "zho"],
        _ => return vec![code.to_string()],
    };
    codes.iter().map(ToString::to_string).collect()
}

#[cfg(test)]
#[path = "track_match_tests.rs"]
mod tests;
