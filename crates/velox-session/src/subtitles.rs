//! External subtitle preparation: encoding conversion, caching, companion
//! discovery, and filename tag classification.

use crate::SessionError;
use encoding_rs::{UTF_16BE, UTF_16LE};
use sha2::{Digest, Sha256};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// Maximum text subtitle size accepted (20 MiB).
pub const MAX_TEXT_SUBTITLE_BYTES: u64 = 20 * 1024 * 1024;
/// Subtitle cache directory budget (50 MiB).
pub const MAX_SUBTITLE_CACHE_BYTES: u64 = 50 * 1024 * 1024;
/// Maximum companion subtitles added automatically per video.
pub const MAX_COMPANION_SUBTITLES: usize = 20;

const SUBTITLE_EXTENSIONS: &[&str] = &[
    "srt", "ass", "ssa", "vtt", "smi", "txt", "sub", "sup", "idx",
];

const VIDEO_EXTENSIONS: &[&str] = &[
    "mkv", "mp4", "m4v", "mov", "avi", "webm", "ts", "m2ts", "mts", "wmv", "flv", "mpg", "mpeg",
    "3gp", "ogm", "vob",
];

fn is_video_extension(ext: &str) -> bool {
    VIDEO_EXTENSIONS
        .iter()
        .any(|known| known.eq_ignore_ascii_case(ext))
}

fn stem_matches_video(lower_stem: &str, lower_prefix: &str) -> bool {
    if lower_prefix.is_empty() {
        return false;
    }
    let Some(suffix) = lower_stem.strip_prefix(lower_prefix) else {
        return false;
    };
    match suffix.chars().next() {
        None => true,
        Some(ch) => matches!(ch, '.' | ' ' | '-' | '_' | '[' | '(' | '【' | '（'),
    }
}

/// Classification of the middle part of a companion subtitle filename.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubtitleTagInfo {
    /// Normalized language code such as `zh-Hans`, `zh-Hant`, `en`, or `ja`.
    pub language: Option<String>,
    /// Whether the `forced` tag was present.
    pub forced: bool,
    /// Whether the `default` tag was present.
    pub default: bool,
    /// Remaining tokens describing the track.
    pub description: String,
}

/// One automatically discovered companion subtitle.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompanionSubtitle {
    pub path: PathBuf,
    pub tags: SubtitleTagInfo,
}

/// Returns whether `ext` is a known subtitle extension (case-insensitive).
pub fn is_subtitle_extension(ext: &str) -> bool {
    SUBTITLE_EXTENSIONS
        .iter()
        .any(|known| known.eq_ignore_ascii_case(ext))
}

fn normalize_extension(ext: &str) -> String {
    let lower = ext.trim_start_matches('.').to_ascii_lowercase();
    if !lower.is_empty() && lower.chars().all(|c| c.is_ascii_alphanumeric()) {
        lower
    } else {
        "srt".into()
    }
}

fn is_bitmap_extension(ext: &str) -> bool {
    matches!(ext, "sup" | "idx")
}

fn language_alias(token: &str) -> Option<&'static str> {
    let lower = token.to_lowercase();
    let code = match lower.as_str() {
        "zh" | "chi" | "zho" | "chinese" | "中文" | "中" | "汉语" | "華語" | "华语" | "國語"
        | "国语" => "zh",
        "chs" | "sc" | "hans" | "zh-hans" | "zh_hans" | "zhcn" | "zh-cn" | "zh_cn" | "cn"
        | "简" | "简体" | "简体中文" | "簡體中文" | "简中" | "簡中" => "zh-Hans",
        "cht" | "tc" | "hant" | "zh-hant" | "zh_hant" | "zhtw" | "zh-tw" | "zh_tw" | "tw"
        | "繁" | "繁體" | "繁体" | "繁体中文" | "繁體中文" | "繁中" => "zh-Hant",
        "en" | "eng" | "english" | "英" | "英文" | "英语" => "en",
        "ja" | "jpn" | "jp" | "japanese" | "日" | "日文" | "日语" | "日本語" => "ja",
        "ko" | "kor" | "kr" | "korean" | "韩" | "韩文" | "韩语" | "한국어" => "ko",
        "fr" | "fre" | "fra" | "french" | "法" | "法文" | "法语" => "fr",
        "de" | "ger" | "deu" | "german" | "德" | "德文" | "德语" => "de",
        "es" | "spa" | "spanish" | "西" | "西班牙文" | "西班牙语" => "es",
        "it" | "ita" | "italian" | "意" | "意大利文" | "意大利语" => "it",
        "pt" | "por" | "portuguese" | "葡" | "葡萄牙文" | "葡萄牙语" => "pt",
        "ru" | "rus" | "russian" | "俄" | "俄文" | "俄语" => "ru",
        "ar" | "ara" | "arabic" | "阿" | "阿拉伯文" | "阿拉伯语" => "ar",
        "th" | "tha" | "thai" | "泰" | "泰文" | "泰语" => "th",
        "vi" | "vie" | "vietnamese" | "越" | "越文" | "越南语" => "vi",
        _ => return None,
    };
    Some(code)
}

fn language_specificity(code: &str) -> u8 {
    if code.contains('-') {
        2
    } else {
        1
    }
}

fn combined_ascii_language(token: &str) -> Option<&'static str> {
    if !token.is_ascii() {
        return None;
    }
    if token.contains('&') {
        let parts: Vec<&str> = token.split('&').collect();
        if parts.len() >= 2
            && parts
                .iter()
                .all(|part| !part.is_empty() && language_alias(part).is_some())
        {
            return language_alias(parts[0]);
        }
        return None;
    }
    if token.len() < 4 || token.len() > 16 {
        return None;
    }
    fn search(token: &str, position: usize, pieces: &mut Vec<(&'static str, usize)>) -> bool {
        if position == token.len() {
            return pieces.len() >= 2;
        }
        let max_end = (position + 6).min(token.len());
        for end in (position + 2)..=max_end {
            if !token.is_char_boundary(end) {
                continue;
            }
            let part = &token[position..end];
            let Some(code) = language_alias(part) else {
                continue;
            };
            pieces.push((code, part.len()));
            if search(token, end, pieces) {
                return true;
            }
            pieces.pop();
        }
        false
    }
    let mut pieces = Vec::new();
    if !search(token, 0, &mut pieces) {
        return None;
    }
    let has_chinese = pieces.iter().any(|(code, _)| code.starts_with("zh"));
    let all_long = pieces.iter().all(|(_, len)| *len >= 3);
    if has_chinese || all_long {
        Some(pieces[0].0)
    } else {
        None
    }
}

fn chinese_combined_language(token: &str) -> Option<&'static str> {
    if token.is_ascii() {
        return None;
    }
    const SUFFIXES: &[&str] = &["双语", "双字", "字幕", "特效", "雙語", "雙字", "中字"];
    let mut remainder = token;
    let mut stripped_suffix = false;
    loop {
        let mut matched = false;
        for suffix in SUFFIXES {
            if let Some(rest) = remainder.strip_suffix(suffix) {
                if !rest.is_empty() {
                    remainder = rest;
                    stripped_suffix = true;
                    matched = true;
                    break;
                }
            }
        }
        if !matched {
            break;
        }
    }
    if remainder.is_empty() || remainder.is_ascii() {
        return None;
    }
    let mut pieces: Vec<&'static str> = Vec::new();
    let mut position = 0usize;
    while position < remainder.len() {
        let rest = &remainder[position..];
        let mut matched = None;
        let mut ends: Vec<usize> = rest.char_indices().skip(1).map(|(i, _)| i).collect();
        ends.push(rest.len());
        ends.sort_unstable_by(|a, b| b.cmp(a));
        for offset in ends {
            let candidate = &rest[..offset];
            if candidate.is_ascii() {
                continue;
            }
            if let Some(code) = language_alias(candidate) {
                matched = Some((offset, code));
                break;
            }
        }
        let (consumed, code) = matched?;
        pieces.push(code);
        position += consumed;
    }
    if pieces.is_empty() || (pieces.len() < 2 && !stripped_suffix) {
        return None;
    }
    Some(pieces[0])
}

fn combined_language(token: &str) -> Option<&'static str> {
    combined_ascii_language(token).or_else(|| chinese_combined_language(token))
}

/// Classifies the text following the video stem in a subtitle filename.
pub fn classify_subtitle_suffix(suffix: &str) -> SubtitleTagInfo {
    let mut tokens = Vec::new();
    let mut current = String::new();
    for ch in suffix.chars() {
        if ch.is_alphanumeric() || ch == '&' {
            current.push(ch);
        } else if !current.is_empty() {
            tokens.push(std::mem::take(&mut current));
        }
    }
    if !current.is_empty() {
        tokens.push(current);
    }

    let mut language: Option<String> = None;
    let mut forced = false;
    let mut default = false;
    let mut description_tokens = Vec::new();
    for token in tokens {
        let lower = token.to_lowercase();
        match lower.as_str() {
            "forced" | "force" | "强制" | "必須" | "必须" => {
                forced = true;
            }
            "default" | "默认" | "默認" => {
                default = true;
            }
            _ => {
                let (code, keep_in_description) = if let Some(code) = language_alias(&lower) {
                    (Some(code), false)
                } else if let Some(code) = combined_language(&lower) {
                    (Some(code), true)
                } else {
                    (None, true)
                };
                if let Some(code) = code {
                    let replace = match language.as_deref() {
                        None => true,
                        Some(existing) => {
                            language_specificity(code) > language_specificity(existing)
                        }
                    };
                    if replace {
                        language = Some(code.to_string());
                    }
                }
                if keep_in_description {
                    description_tokens.push(token);
                }
            }
        }
    }

    SubtitleTagInfo {
        language,
        forced,
        default,
        description: description_tokens.join(" "),
    }
}

/// Infers the language and title of a manually added subtitle from its
/// display filename (including extension).
pub(crate) fn infer_subtitle_metadata(filename: &str) -> (Option<String>, String) {
    let stem = Path::new(filename)
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or(filename);
    let tags = classify_subtitle_suffix(stem);
    let title = if tags.description.is_empty() {
        stem.to_string()
    } else {
        tags.description
    };
    (tags.language, title)
}

/// Returns whether a movie subtitle language matches a user preference.
///
/// Matches are case-insensitive and `zh` matches both `zh-Hans` and `zh-Hant`.
pub fn subtitle_language_matches(preference: &str, language: &str) -> bool {
    let pref = normalize_language_preference(preference);
    let lang = normalize_language_preference(language);
    if pref.is_empty() || lang.is_empty() {
        return false;
    }
    pref == lang
        || (pref == "zh" && lang.starts_with("zh"))
        || (lang == "zh" && pref.starts_with("zh"))
        || pref.split('-').next() == Some(lang.split('-').next().unwrap_or(""))
            && !pref.starts_with("zh")
            && !lang.starts_with("zh")
}

pub(crate) fn normalize_language_preference(value: &str) -> String {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    // Strip region/encoding suffixes such as zh_CN.UTF-8 or en-US.
    let base = trimmed.split(['.', '@']).next().unwrap_or(trimmed);
    if let Some(code) = language_alias(base) {
        return code.to_lowercase();
    }
    for part in base.split(['-', '_']) {
        if let Some(code) = language_alias(part) {
            return code.to_lowercase();
        }
    }
    base.to_ascii_lowercase()
}

/// Returns how closely `language` matches preference `preference`.
///
/// Lower values are better: `0` is an exact or script-specific match, `1` is
/// a generic-language match. Simplified and Traditional Chinese do not match
/// each other.
pub(crate) fn language_match_quality(preference: &str, language: &str) -> Option<u8> {
    let pref = normalize_language_preference(preference);
    let lang = normalize_language_preference(language);
    if pref.is_empty() || lang.is_empty() {
        return None;
    }
    if pref == lang {
        return Some(0);
    }
    if pref.starts_with("zh") || lang.starts_with("zh") {
        if pref == "zh" && lang.starts_with("zh") {
            return Some(if lang.contains('-') { 0 } else { 1 });
        }
        if lang == "zh" && pref.starts_with("zh") {
            return Some(1);
        }
        return None;
    }
    let pref_base = pref.split('-').next().unwrap_or("");
    let lang_base = lang.split('-').next().unwrap_or("");
    if pref_base == lang_base {
        return Some(if lang.contains('-') { 0 } else { 1 });
    }
    None
}

/// Rank of `language` against the preference list, plus whether this is the
/// same-name, language-less fallback. Lower tuples are better.
pub(crate) fn language_rank(
    language: Option<&str>,
    same_name_without_language: bool,
    preferences: &[String],
) -> Option<(usize, u8, u8)> {
    if let Some(language) = language {
        for (index, preference) in preferences.iter().enumerate() {
            if let Some(quality) = language_match_quality(preference, language) {
                return Some((index, quality, 0));
            }
        }
        None
    } else if same_name_without_language && !preferences.is_empty() {
        Some((0, 2, 1))
    } else {
        None
    }
}

/// Returns whether `language` appears in the configured preference list.
pub fn preferred_language(language: Option<&str>, preferences: &[String]) -> bool {
    let Some(language) = language else {
        return false;
    };
    preferences
        .iter()
        .any(|preference| subtitle_language_matches(preference, language))
}

/// Scans the directory containing `video` for companion subtitle files.
///
/// A candidate's stem must equal the video stem or follow it with a separator
/// (`.`, space, `-`, `_`, `[`, `(`, `【`, `（`). A subtitle that also matches a
/// longer video filename in the same directory belongs to that longer video.
/// At most `limit` files are returned in deterministic filename order.
pub fn scan_companion_subtitles(video: &Path, limit: usize) -> Vec<CompanionSubtitle> {
    let Some(parent) = video.parent() else {
        return Vec::new();
    };
    let Some(video_stem) = video.file_stem().and_then(|s| s.to_str()) else {
        return Vec::new();
    };
    let video_name = video.file_name().and_then(|s| s.to_str());
    let prefix = video_stem.to_lowercase();
    if prefix.is_empty() || limit == 0 {
        return Vec::new();
    }
    let Ok(entries) = fs::read_dir(parent) else {
        return Vec::new();
    };
    let entries: Vec<_> = entries.flatten().collect();
    let mut video_stems: Vec<String> = Vec::new();
    for entry in &entries {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let Some(ext) = path.extension().and_then(|s| s.to_str()) else {
            continue;
        };
        if !is_video_extension(ext) {
            continue;
        }
        if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
            video_stems.push(stem.to_lowercase());
        }
    }
    let mut candidates: Vec<(String, PathBuf, SubtitleTagInfo)> = Vec::new();
    for entry in entries {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let Some(name) = path.file_name().and_then(|s| s.to_str()) else {
            continue;
        };
        if Some(name) == video_name {
            continue;
        }
        let Some(ext) = path.extension().and_then(|s| s.to_str()) else {
            continue;
        };
        if !is_subtitle_extension(ext) {
            continue;
        }
        let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        let lower_stem = stem.to_lowercase();
        if !stem_matches_video(&lower_stem, &prefix) {
            continue;
        }
        let owned_by_longer_video = video_stems.iter().any(|other| {
            other.len() > prefix.len() && other != &prefix && stem_matches_video(&lower_stem, other)
        });
        if owned_by_longer_video {
            continue;
        }
        let suffix = &lower_stem[prefix.len()..];
        let tags = classify_subtitle_suffix(suffix);
        candidates.push((name.to_lowercase(), path, tags));
    }
    // Skip the binary `.sub` when its `.idx` companion is present.
    let idx_stems: Vec<String> = candidates
        .iter()
        .filter(|(_, path, _)| {
            path.extension()
                .and_then(|s| s.to_str())
                .is_some_and(|ext| ext.eq_ignore_ascii_case("idx"))
        })
        .filter_map(|(_, path, _)| {
            path.file_stem()
                .and_then(|s| s.to_str())
                .map(|s| s.to_lowercase())
        })
        .collect();
    candidates.retain(|(_, path, _)| {
        let is_sub = path
            .extension()
            .and_then(|s| s.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("sub"));
        if !is_sub {
            return true;
        }
        let stem = path
            .file_stem()
            .and_then(|s| s.to_str())
            .map(|s| s.to_lowercase())
            .unwrap_or_default();
        !idx_stems.contains(&stem)
    });
    candidates.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    candidates.truncate(limit);
    candidates
        .into_iter()
        .map(|(_, path, tags)| CompanionSubtitle { path, tags })
        .collect()
}

#[derive(Debug)]
enum Decoded {
    /// Input was already UTF-8 (with or without BOM).
    Utf8(Vec<u8>),
    /// Input needed conversion to UTF-8.
    Converted(Vec<u8>),
}

fn language_hint_from_filename(name: &str) -> Option<&'static [u8]> {
    let lower = name.to_lowercase();
    let mut token = String::new();
    let check = |token: &str| -> Option<&'static [u8]> {
        match token {
            "cn" | "chs" | "sc" | "gb" | "gbk" | "hans" | "zhcn" | "简" | "简体" | "简中"
            | "简体中文" => Some(b"cn"),
            "tw" | "cht" | "tc" | "big5" | "hant" | "zhtw" | "繁" | "繁體" | "繁体" | "繁中"
            | "繁体中文" | "繁體中文" => Some(b"tw"),
            "jp" | "jpn" | "ja" | "japanese" | "日" | "日文" | "日语" | "日本語" => {
                Some(b"jp")
            }
            "kr" | "kor" | "ko" | "korean" | "韩" | "韩文" | "韩语" | "한국어" => {
                Some(b"kr")
            }
            _ => None,
        }
    };
    for ch in lower.chars() {
        if ch.is_alphanumeric() {
            token.push(ch);
        } else if !token.is_empty() {
            if let Some(hint) = check(&token) {
                return Some(hint);
            }
            token.clear();
        }
    }
    if !token.is_empty() {
        if let Some(hint) = check(&token) {
            return Some(hint);
        }
    }
    let tags = classify_subtitle_suffix(&lower);
    match tags.language.as_deref() {
        Some("zh-Hans") | Some("zh") => Some(b"cn"),
        Some("zh-Hant") => Some(b"tw"),
        Some("ja") => Some(b"jp"),
        Some("ko") => Some(b"kr"),
        Some("en") => Some(b"us"),
        _ => None,
    }
}

fn looks_mostly_utf8(bytes: &[u8]) -> bool {
    let mut valid_multibyte = 0usize;
    let mut invalid = 0usize;
    let mut offset = 0usize;
    while offset < bytes.len() {
        match std::str::from_utf8(&bytes[offset..]) {
            Ok(text) => {
                valid_multibyte += text.chars().filter(|c| c.len_utf8() > 1).count();
                break;
            }
            Err(error) => {
                let valid = error.valid_up_to();
                if valid > 0 {
                    let text = &bytes[offset..offset + valid];
                    // The prefix is guaranteed valid UTF-8.
                    let text = std::str::from_utf8(text).unwrap_or("");
                    valid_multibyte += text.chars().filter(|c| c.len_utf8() > 1).count();
                }
                offset += valid;
                let bad = error.error_len().unwrap_or(bytes.len() - offset);
                invalid += bad;
                offset += bad;
            }
        }
    }
    invalid > 0 && valid_multibyte >= 2 && invalid <= (bytes.len() / 200).max(4)
}

fn detect_utf16_without_bom(bytes: &[u8]) -> Option<bool> {
    if bytes.len() < 4 {
        return None;
    }
    let sample = &bytes[..bytes.len().min(4096)];
    let pairs = sample.len() / 2;
    if pairs == 0 {
        return None;
    }
    let even_zeros = sample.iter().step_by(2).filter(|&&byte| byte == 0).count();
    let odd_zeros = sample
        .iter()
        .skip(1)
        .step_by(2)
        .filter(|&&byte| byte == 0)
        .count();
    if odd_zeros * 6 > pairs && even_zeros * 4 < odd_zeros {
        Some(true)
    } else if even_zeros * 6 > pairs && odd_zeros * 4 < even_zeros {
        Some(false)
    } else {
        None
    }
}

fn decode_text(bytes: &[u8], hint: Option<&[u8]>) -> Decoded {
    if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
        if std::str::from_utf8(bytes).is_ok() {
            return Decoded::Utf8(bytes.to_vec());
        }
        let text = String::from_utf8_lossy(bytes);
        return Decoded::Converted(text.into_owned().into_bytes());
    }
    if bytes.starts_with(&[0xFF, 0xFE]) {
        let (text, _) = UTF_16LE.decode_with_bom_removal(bytes);
        return Decoded::Converted(text.into_owned().into_bytes());
    }
    if bytes.starts_with(&[0xFE, 0xFF]) {
        let (text, _) = UTF_16BE.decode_with_bom_removal(bytes);
        return Decoded::Converted(text.into_owned().into_bytes());
    }
    if let Some(little_endian) = detect_utf16_without_bom(bytes) {
        let encoding = if little_endian { UTF_16LE } else { UTF_16BE };
        let (text, _) = encoding.decode_without_bom_handling(bytes);
        return Decoded::Converted(text.into_owned().into_bytes());
    }
    if std::str::from_utf8(bytes).is_ok() {
        return Decoded::Utf8(bytes.to_vec());
    }
    if looks_mostly_utf8(bytes) {
        let text = String::from_utf8_lossy(bytes);
        return Decoded::Converted(text.into_owned().into_bytes());
    }
    let mut detector = chardetng::EncodingDetector::new();
    detector.feed(bytes, true);
    let encoding = detector.guess(hint, false);
    let (text, _) = encoding.decode_without_bom_handling(bytes);
    Decoded::Converted(text.into_owned().into_bytes())
}

fn looks_binary_sub(bytes: &[u8]) -> bool {
    if bytes.starts_with(&[0xFF, 0xFE])
        || bytes.starts_with(&[0xFE, 0xFF])
        || detect_utf16_without_bom(bytes).is_some()
    {
        return false;
    }
    bytes.iter().take(4096).any(|&b| b == 0)
}

fn content_hash(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(digest.len() * 2);
    for byte in digest {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

fn cache_subdir(cache_dir: &Path) -> PathBuf {
    cache_dir.join("subtitles")
}

fn write_cache_file(
    cache_dir: &Path,
    bytes: &[u8],
    ext: &str,
    cache_limit: u64,
) -> Result<PathBuf, SessionError> {
    let dir = cache_subdir(cache_dir);
    fs::create_dir_all(&dir)
        .map_err(|e| SessionError::Io(format!("create subtitle cache: {e}")))?;
    let filename = format!("{}.{}", content_hash(bytes), normalize_extension(ext));
    let path = dir.join(filename);
    fs::write(&path, bytes).map_err(|e| SessionError::Io(format!("write subtitle cache: {e}")))?;
    prune_cache(&dir, cache_limit, Some(&path))?;
    Ok(path)
}

fn prune_cache(dir: &Path, limit: u64, keep: Option<&Path>) -> Result<(), SessionError> {
    let mut entries: Vec<(SystemTime, u64, PathBuf)> = Vec::new();
    let mut total = 0u64;
    let Ok(read) = fs::read_dir(dir) else {
        return Ok(());
    };
    for entry in read.flatten() {
        let path = entry.path();
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if !meta.is_file() {
            continue;
        }
        let modified = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
        total = total.saturating_add(meta.len());
        entries.push((modified, meta.len(), path));
    }
    if total <= limit {
        return Ok(());
    }
    entries.sort_by_key(|(modified, _, _)| *modified);
    for (_, len, path) in entries {
        if total <= limit {
            break;
        }
        if keep.is_some_and(|kept| kept == path) {
            continue;
        }
        if fs::remove_file(&path).is_ok() {
            total = total.saturating_sub(len);
        }
    }
    Ok(())
}

/// Prepares a local subtitle path for passing to mpv.
///
/// UTF-8 text subtitles and bitmap formats are returned as the original path;
/// other text encodings are converted to UTF-8 and written under the cache
/// directory.
pub(crate) fn prepare_local_subtitle(
    path: &Path,
    cache_dir: &Path,
    cache_limit: u64,
) -> Result<PathBuf, SessionError> {
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .map(normalize_extension)
        .unwrap_or_else(|| "srt".into());
    if is_bitmap_extension(&ext) {
        return Ok(path.to_path_buf());
    }
    if ext == "sub" {
        let idx = path.with_extension("idx");
        if idx.is_file() {
            return Ok(path.to_path_buf());
        }
    }
    let meta = fs::metadata(path).map_err(|e| SessionError::Io(format!("read subtitle: {e}")))?;
    if meta.len() > MAX_TEXT_SUBTITLE_BYTES {
        return Err(SessionError::SubtitleTooLarge {
            limit: MAX_TEXT_SUBTITLE_BYTES,
        });
    }
    let mut bytes = Vec::with_capacity(meta.len() as usize);
    fs::File::open(path)
        .and_then(|mut file| file.read_to_end(&mut bytes))
        .map_err(|e| SessionError::Io(format!("read subtitle: {e}")))?;
    if bytes.len() as u64 > MAX_TEXT_SUBTITLE_BYTES {
        return Err(SessionError::SubtitleTooLarge {
            limit: MAX_TEXT_SUBTITLE_BYTES,
        });
    }
    if ext == "sub" && looks_binary_sub(&bytes) {
        return Ok(path.to_path_buf());
    }
    let hint = path
        .file_name()
        .and_then(|name| name.to_str())
        .and_then(language_hint_from_filename);
    match decode_text(&bytes, hint) {
        Decoded::Utf8(_) => Ok(path.to_path_buf()),
        Decoded::Converted(utf8) => write_cache_file(cache_dir, &utf8, &ext, cache_limit),
    }
}

/// Prepares subtitle bytes read from a descriptor or media source.
#[cfg(test)]
pub(crate) fn prepare_subtitle_bytes(
    bytes: &[u8],
    ext: &str,
    cache_dir: &Path,
    cache_limit: u64,
) -> Result<PathBuf, SessionError> {
    prepare_subtitle_bytes_with_hint(bytes, ext, None, cache_dir, cache_limit)
}

/// Prepares subtitle bytes with an optional filename carrying language tags
/// used as an encoding guess hint.
pub(crate) fn prepare_subtitle_bytes_with_hint(
    bytes: &[u8],
    ext: &str,
    filename_hint: Option<&str>,
    cache_dir: &Path,
    cache_limit: u64,
) -> Result<PathBuf, SessionError> {
    let ext = normalize_extension(ext);
    if ext == "idx" {
        return Err(SessionError::Unsupported {
            feature: "VobSub .idx from a descriptor or network source without a companion .sub"
                .into(),
        });
    }
    let hint = filename_hint.and_then(language_hint_from_filename);
    if is_bitmap_extension(&ext) {
        return write_cache_file(cache_dir, bytes, &ext, cache_limit);
    }
    if ext == "sub" && looks_binary_sub(bytes) {
        return write_cache_file(cache_dir, bytes, &ext, cache_limit);
    }
    if bytes.len() as u64 > MAX_TEXT_SUBTITLE_BYTES {
        return Err(SessionError::SubtitleTooLarge {
            limit: MAX_TEXT_SUBTITLE_BYTES,
        });
    }
    let output = match decode_text(bytes, hint) {
        Decoded::Utf8(raw) => raw,
        Decoded::Converted(utf8) => utf8,
    };
    write_cache_file(cache_dir, &output, &ext, cache_limit)
}
