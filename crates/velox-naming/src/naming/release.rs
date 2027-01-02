use std::sync::OnceLock;

use regex::Regex;
use velox_model::HdrFormat;

use super::tokens::re_cell;
use super::ReleaseInfo;

fn normalize_resolution(raw: &str) -> String {
    match raw.to_ascii_uppercase().as_str() {
        "4K" | "UHD" | "2160P" => "2160p".to_owned(),
        "1080P" => "1080p".to_owned(),
        "1080I" => "1080i".to_owned(),
        "720P" => "720p".to_owned(),
        "576P" => "576p".to_owned(),
        "480P" => "480p".to_owned(),
        "360P" => "360p".to_owned(),
        other => other.to_ascii_lowercase(),
    }
}

fn token_bounds(full: regex::Match<'_>) -> (usize, usize) {
    let mut start = full.start();
    let mut end = full.end();
    let s = full.as_str();
    if let Some(first) = s.chars().next() {
        if !first.is_ascii_alphanumeric() {
            start += first.len_utf8();
        }
    }
    if end > start {
        if let Some(last) = full.as_str().chars().next_back() {
            if !last.is_ascii_alphanumeric() && last != '+' {
                end -= last.len_utf8();
            }
        }
    }
    (start, end)
}

fn find_contextual_label(re: &Regex, text: &str) -> Option<usize> {
    static CONTEXT: OnceLock<Regex> = OnceLock::new();
    let context_re = re_cell(
        &CONTEXT,
        r"(?i)(?:19|20)\d{2}|2160p|1080p|1080i|720p|576p|480p|4k|uhd|blu-?ray|web-?dl|webrip|bdrip|remux|hdtv|S\d{1,2}[ ._-]?E\d{1,3}|\d{1,2}x\d{1,2}|(?:Season|Series)[ ._-]*\d{1,2}|第\s*[0-9零〇一二两三四五六七八九十百壹贰貳叁參参肆伍陆陸柒捌玖拾佰兩]+\s*[季集话話期回]",
    );
    for full in re.find_iter(text) {
        let (start, end) = token_bounds(full);
        if start == 0 {
            continue;
        }
        let before = &text[..start];
        let after = text[end..].trim_matches(|c: char| {
            c.is_whitespace() || matches!(c, '.' | '_' | '-' | '[' | ']' | '(' | ')' | '【' | '】')
        });
        if after.is_empty() || context_re.is_match(before) {
            return Some(start);
        }
    }
    None
}

fn find_release_technical(text: &str, skip_initial: bool) -> Option<usize> {
    static COMBINED: OnceLock<Regex> = OnceLock::new();
    let re = re_cell(
        &COMBINED,
        r"(?i)(杜比视界|杜比全景声|全景声)|(?:^|[^A-Za-z0-9])(?:HDR[ ._-]?10[ ._-]?(?:\+|＋|PLUS)|HDR[ ._-]?Vivid|CUVA[ ._-]?HDR|(?:(?:HD|BD|FHD|UHD)[ ._-]?)?(?:8k|4320p|2160p|4k|1440p|uhd|1080p|1080i|720p|576p|480p|360p)|(?:3840|2560|1920|1280)\s*[x×]\s*(?:2160|1440|1080|720)|REMUX|Blu-?Ray|BDRip|BRRip|WEB-?DL|WEBRip|HDTVRip|HDTV|DVDRip|HDRip|DVD|HEVC|H\.?265|x265|AV1|H\.?264|x264|AVC|VC-1|MPEG-2|XviD|DivX|VP9|TrueHD|Atmos|DTS[- .:]?HD(?:[- .]?MA)?|DTS[- .:]?X|DTS|E-?AC-?3|DDP|DD\+|AC-?3|FLAC|AAC|Opus|LPCM|PCM|MP3|[A-Z]{2,5}[ ._-]+(?i:WEB-?DL|WEBRip))(?:$|[^A-Za-z0-9])",
    );
    for cap in re.captures_iter(text) {
        let m = cap.get(0).unwrap();
        let mut token_start = m.start();
        // A Chinese word starts the match itself; the rest start one
        // separator early.
        if cap.get(1).is_none() {
            if let Some(first) = m.as_str().chars().next() {
                if !first.is_ascii_alphanumeric() {
                    token_start += first.len_utf8();
                }
            }
        }
        if skip_initial && token_start == 0 {
            continue;
        }
        return Some(token_start);
    }
    None
}

fn find_release_start_with(
    hdr: &Regex,
    misc: &Regex,
    text: &str,
    skip_initial: bool,
) -> Option<usize> {
    let tech = find_release_technical(text, skip_initial);
    let hdr_pos = if text
        .bytes()
        .any(|b| matches!(b, b'H' | b'h' | b'D' | b'd' | b'V' | b'v'))
    {
        find_contextual_label(hdr, text)
    } else {
        None
    };
    let misc_pos = find_contextual_label(misc, text);
    [tech, hdr_pos, misc_pos].into_iter().flatten().min()
}

fn label_regexes() -> (&'static Regex, &'static Regex) {
    static HDR: OnceLock<Regex> = OnceLock::new();
    static MISC: OnceLock<Regex> = OnceLock::new();
    let hdr = re_cell(
        &HDR,
        r"(?i)(?:^|[^A-Za-z0-9])(HDR10\+|HDR10PLUS|HDR10|HDR|HLG|DOLBY[ .]?VISION|DOVI|DV)(?:$|[^A-Za-z0-9])",
    );
    let misc = re_cell(
        &MISC,
        r"(?i)(?:^|[^A-Za-z0-9])(?:10bit|10-bit|Ma10p|Hi10P|60fps|23\.976|2Audio|5\.1|7\.1|[257]\.[0-9]ch|LIMITED|UNRATED|UNCUT|INTERNAL|PROPER|REPACK|EXTENDED|REMASTERED|RESTORED|THEATRICAL|DOCU|HD|BD|FHD|HC|CAM|TS|TC|R5|SCR|COMPLETE)(?:$|[^A-Za-z0-9])",
    );
    (hdr, misc)
}

pub(crate) fn find_release_start_anywhere(text: &str) -> Option<usize> {
    let (hdr, misc) = label_regexes();
    find_release_start_with(hdr, misc, text, false)
}

pub(crate) fn find_release_start(text: &str) -> Option<usize> {
    let (hdr, misc) = label_regexes();
    find_release_start_with(hdr, misc, text, true)
}

pub(crate) fn detect_resolution(text: &str) -> Option<String> {
    static RES: OnceLock<Regex> = OnceLock::new();
    static RES_X: OnceLock<Regex> = OnceLock::new();
    let re = re_cell(
        &RES,
        r"(?i)(?:^|[^A-Za-z0-9])(?:(?:HD|BD|FHD|UHD)[ ._-]?)?(2160p|4k|uhd|1080p|1080i|720p|576p|480p|360p)(?:$|[^A-Za-z0-9])",
    );
    if let Some(cap) = re.captures(text) {
        if let Some(m) = cap.get(1) {
            return Some(normalize_resolution(m.as_str()));
        }
    }
    let re_x = re_cell(
        &RES_X,
        r"(?i)(?:^|[^A-Za-z0-9])(?:3840|2560|1920|1280)\s*[x×]\s*(2160|1440|1080|720)(?:$|[^A-Za-z0-9])",
    );
    re_x.captures(text)
        .and_then(|c| c.get(1))
        .map(|m| format!("{}p", m.as_str()))
}

fn token_boundaries_ok(text: &str, start: usize, end: usize) -> bool {
    let bytes = text.as_bytes();
    let prev_ok = start == 0 || !bytes[start - 1].is_ascii_alphanumeric();
    let next_ok = end >= bytes.len() || !bytes[end].is_ascii_alphanumeric();
    prev_ok && next_ok
}

pub(crate) fn detect_hdr_formats(text: &str) -> Vec<HdrFormat> {
    if !text
        .bytes()
        .any(|b| matches!(b, b'H' | b'h' | b'D' | b'd' | b'V' | b'v'))
        && !text.contains("杜比视界")
    {
        return Vec::new();
    }
    static HDR: OnceLock<Regex> = OnceLock::new();
    let re = re_cell(
        &HDR,
        r"(?i)HDR[ ._-]?10[ ._-]?(?:\+|＋|PLUS)|HDR[ ._-]?Vivid|HDR10|HDR|HLG|DOLBY[ .]?VISION|DOVI|DV|杜比视界",
    );
    let mut out = Vec::new();
    for m in re.find_iter(text) {
        let s = m.as_str();
        // Chinese has no word boundaries to hold its words to.
        let chinese = s == "杜比视界";
        if !chinese && !token_boundaries_ok(text, m.start(), m.end()) {
            continue;
        }
        let hdr = if chinese
            || s.len() >= 5 && s[..5].eq_ignore_ascii_case("dolby")
            || s.eq_ignore_ascii_case("dovi")
            || s.eq_ignore_ascii_case("dv")
        {
            HdrFormat::DolbyVision
        } else if s.ends_with('+')
            || s.ends_with('＋')
            || (s.len() >= 4 && s[s.len() - 4..].eq_ignore_ascii_case("plus"))
        {
            HdrFormat::Hdr10Plus
        } else if s.eq_ignore_ascii_case("hlg") {
            HdrFormat::Hlg
        } else {
            HdrFormat::Hdr10
        };
        if !out.contains(&hdr) {
            out.push(hdr);
        }
    }
    out
}

fn detect_source(text: &str) -> Option<String> {
    static SOURCE: OnceLock<Regex> = OnceLock::new();
    let re = re_cell(
        &SOURCE,
        r"(?i)(?:^|[^A-Za-z0-9])(REMUX|Blu-?Ray|BDRip|BRRip|WEB-?DL|WEBRip|HDTVRip|HDTV|DVDRip|HDRip|DVD)(?:$|[^A-Za-z0-9])",
    );
    let mut first: Option<&'static str> = None;
    for cap in re.captures_iter(text) {
        if let Some(m) = cap.get(1) {
            let s = m.as_str();
            let normalized = if s.eq_ignore_ascii_case("remux") {
                return Some("REMUX".to_owned());
            } else if s.eq_ignore_ascii_case("bluray") || s.eq_ignore_ascii_case("blu-ray") {
                "BluRay"
            } else if s.eq_ignore_ascii_case("bdrip") {
                "BDRip"
            } else if s.eq_ignore_ascii_case("brrip") {
                "BRRip"
            } else if s.eq_ignore_ascii_case("webdl") || s.eq_ignore_ascii_case("web-dl") {
                "WEB-DL"
            } else if s.eq_ignore_ascii_case("webrip") {
                "WEBRip"
            } else if s.eq_ignore_ascii_case("hdtvrip") {
                "HDTVRip"
            } else if s.eq_ignore_ascii_case("hdtv") {
                "HDTV"
            } else if s.eq_ignore_ascii_case("dvdrip") {
                "DVDRip"
            } else if s.eq_ignore_ascii_case("hdrip") {
                "HDRip"
            } else if s.eq_ignore_ascii_case("dvd") {
                "DVD"
            } else {
                continue;
            };
            if first.is_none() {
                first = Some(normalized);
            }
        }
    }
    first.map(str::to_owned)
}

fn detect_video_codec(text: &str) -> Option<String> {
    static CODEC: OnceLock<Regex> = OnceLock::new();
    let re = re_cell(
        &CODEC,
        r"(?i)(?:^|[^A-Za-z0-9])(HEVC|H\.?265|x265|AV1|H\.?264|x264|AVC|VC-1|MPEG-2|XviD|DivX|VP9)(?:$|[^A-Za-z0-9])",
    );
    let cap = re.captures(text)?;
    let raw = cap.get(1)?.as_str();
    let upper = raw.to_ascii_uppercase();
    let normalized = match upper.as_str() {
        "H265" | "H.265" | "X265" => "H.265",
        "H264" | "H.264" | "X264" => "H.264",
        "HEVC" => "HEVC",
        "AVC" => "AVC",
        "AV1" => "AV1",
        "VC-1" => "VC-1",
        "MPEG-2" => "MPEG-2",
        "XVID" => "XviD",
        "DIVX" => "DivX",
        "VP9" => "VP9",
        other => other,
    };
    Some(normalized.to_owned())
}

pub(crate) fn detect_audio_tracks(text: &str) -> Vec<String> {
    static AUDIO: OnceLock<Regex> = OnceLock::new();
    let re = re_cell(
        &AUDIO,
        r"(?i)(TrueHD|Atmos|杜比全景声|全景声|DTS[- .:]?HD(?:[- .]?MA)?|DTS[- .:]?X|DTS|E-?AC-?3|DDP|DD\+|AC-?3|FLAC|AAC|Opus|LPCM|PCM|MP3)(?:[ .]?([257]\.[01]|[257]ch|2Audio))?",
    );
    let mut out: Vec<String> = Vec::new();
    for cap in re.captures_iter(text) {
        let Some(base_m) = cap.get(1) else {
            continue;
        };
        let whole = cap.get(0).unwrap();
        let chinese = base_m.as_str().ends_with("全景声");
        if !chinese && !token_boundaries_ok(text, whole.start(), whole.end()) {
            continue;
        }
        let base_upper = base_m.as_str().to_ascii_uppercase();
        let base = match base_upper.as_str() {
            "TRUEHD" => "TrueHD",
            "ATMOS" | "杜比全景声" | "全景声" => "Atmos",
            "DTS:HD" | "DTS-HD" | "DTS HD" | "DTSHD" => "DTS-HD",
            "DTS-HDMA" | "DTS-HD MA" | "DTS-HD.MA" | "DTS HD MA" | "DTS HD.MA" => "DTS-HD MA",
            "DTS:X" | "DTSX" | "DTS X" | "DTS-X" => "DTS-X",
            "DTS" => "DTS",
            "EAC3" | "E-AC-3" | "E-AC3" | "EAC-3" => "EAC3",
            "DDP" => "DDP",
            "DD+" => "DDP",
            "AC3" | "AC-3" => "AC3",
            "FLAC" => "FLAC",
            "AAC" => "AAC",
            "OPUS" => "Opus",
            "LPCM" => "LPCM",
            "PCM" => "PCM",
            "MP3" => "MP3",
            _ => base_upper.as_str(),
        };
        let suffix = cap
            .get(2)
            .map(|m| m.as_str().replace(' ', ""))
            .unwrap_or_default();
        let token = if suffix.is_empty() {
            base.to_owned()
        } else {
            format!("{base}{suffix}")
        };
        if !out
            .iter()
            .any(|existing| existing.eq_ignore_ascii_case(&token))
        {
            out.push(token);
        }
    }
    out
}

fn detect_subtitle_languages(text: &str) -> Vec<String> {
    let mut langs: Vec<String> = Vec::new();
    let mut add = |code: &str| {
        if !langs.iter().any(|l| l == code) {
            langs.push(code.to_owned());
        }
    };
    let mut has_cjk = false;
    let mut has_cue = false;
    for c in text.chars() {
        if super::tokens::is_cjk_ideograph(c) {
            has_cjk = true;
        }
        if matches!(
            c,
            '字' | '幕' | '语' | '語' | '简' | '繁' | '双' | '中' | '英' | '日' | '韩' | '한'
        ) {
            has_cue = true;
        }
        if has_cjk && has_cue {
            break;
        }
    }
    if has_cjk && has_cue {
        if text.contains("简繁") {
            add("zh-Hans");
            add("zh-Hant");
        } else if text.contains("简体") || text.contains("简中") || text.contains("简英") {
            add("zh-Hans");
        } else if text.contains("繁体") || text.contains("繁中") || text.contains("繁英") {
            add("zh-Hant");
        }
        if text.contains("中英")
            || text.contains("双语")
            || text.contains("简英")
            || text.contains("繁英")
        {
            add("zh-Hans");
            add("en");
        } else if text.contains("中字")
            || text.contains("中文")
            || text.contains("国语")
            || text.contains("字幕")
        {
            add("zh-Hans");
        }
        if text.contains("日语") || text.contains("日文") {
            add("ja");
        }
        if text.contains("英文字幕") || text.contains("英语") {
            add("en");
        }
    }
    static TOKEN: OnceLock<Regex> = OnceLock::new();
    let re = re_cell(&TOKEN, r"(?i)CHS|CHT|ENG|JPN|KOR|FRA|SPA");
    for cap in re.captures_iter(text) {
        let Some(m) = cap.get(0) else {
            continue;
        };
        if !token_boundaries_ok(text, m.start(), m.end()) {
            continue;
        }
        let upper = m.as_str().to_ascii_uppercase();
        match upper.as_str() {
            "CHS" => add("zh-Hans"),
            "CHT" => add("zh-Hant"),
            "ENG" => add("en"),
            "JPN" => add("ja"),
            "KOR" => add("ko"),
            "FRA" => add("fr"),
            "SPA" => add("es"),
            _ => {}
        }
    }
    langs
}

fn detect_trailing_group(text: &str) -> Option<String> {
    static GROUP: OnceLock<Regex> = OnceLock::new();
    let re = re_cell(&GROUP, r"-([A-Za-z][A-Za-z0-9]{1,24})$");
    let trimmed = text.trim_end();
    let cap = re.captures(trimmed)?;
    let group = cap.get(1)?.as_str();
    let lower = group.to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        "dl" | "ray" | "hd" | "hdma" | "ma" | "x" | "ac" | "av" | "rip" | "264" | "265"
    ) {
        return None;
    }
    let full_lower = trimmed.to_ascii_lowercase();
    if full_lower.ends_with("-web-dl")
        || full_lower.ends_with("-blu-ray")
        || full_lower.ends_with("-dts-hd")
        || full_lower.ends_with("-dts-hd-ma")
        || full_lower.ends_with("-dts-x")
        || full_lower.ends_with("-e-ac-3")
    {
        return None;
    }
    Some(group.to_owned())
}

pub(crate) fn detect_release(text: &str) -> ReleaseInfo {
    ReleaseInfo {
        resolution: detect_resolution(text),
        hdr: detect_hdr_formats(text),
        source: detect_source(text),
        video_codec: detect_video_codec(text),
        audio: detect_audio_tracks(text),
        release_group: detect_trailing_group(text),
        subtitle_languages: detect_subtitle_languages(text),
    }
}

/// Extract the first audio codec tag for the legacy API.
pub(crate) fn legacy_audio_tag(audio: &[String]) -> Option<velox_model::AudioCodecTag> {
    use velox_model::AudioCodecTag;
    let joined = audio.join(" ");
    let upper = joined.to_ascii_uppercase();
    if upper.contains("ATMOS") {
        Some(AudioCodecTag::Atmos)
    } else if upper.contains("TRUEHD") {
        Some(AudioCodecTag::TrueHd)
    } else if upper.contains("DTS-HD") {
        Some(AudioCodecTag::DtsHdMa)
    } else if upper.contains("DTS-X") || upper.contains("DTS:X") {
        Some(AudioCodecTag::DtsX)
    } else if audio.iter().any(|a| {
        let u = a.to_ascii_uppercase();
        u == "DTS" || u.starts_with("DTS")
    }) {
        Some(AudioCodecTag::Dts)
    } else if upper.contains("EAC3") || upper.contains("DDP") || upper.contains("DD+") {
        Some(AudioCodecTag::Eac3)
    } else if upper.contains("AC3") || upper.contains("DD5") {
        Some(AudioCodecTag::Ac3)
    } else if upper.contains("FLAC") {
        Some(AudioCodecTag::Flac)
    } else if upper.contains("AAC") {
        Some(AudioCodecTag::Aac)
    } else if upper.contains("OPUS") {
        Some(AudioCodecTag::Opus)
    } else {
        None
    }
}

pub(crate) fn legacy_hdr_tag(hdr: &[HdrFormat]) -> HdrFormat {
    if hdr.contains(&HdrFormat::DolbyVision) {
        HdrFormat::DolbyVision
    } else if hdr.contains(&HdrFormat::Hdr10Plus) {
        HdrFormat::Hdr10Plus
    } else if hdr.contains(&HdrFormat::Hdr10) {
        HdrFormat::Hdr10
    } else if hdr.contains(&HdrFormat::Hlg) {
        HdrFormat::Hlg
    } else {
        HdrFormat::Sdr
    }
}
