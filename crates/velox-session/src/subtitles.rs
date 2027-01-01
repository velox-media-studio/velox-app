//! External subtitle preparation: encoding conversion, caching, companion
//! discovery, and filename tag classification.

use crate::SessionError;
use encoding_rs::{UTF_16BE, UTF_16LE};
use sha2::{Digest, Sha256};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;
use velox_protocol::fs::EntryKind;
use velox_protocol::source::BoxFuture;
use velox_protocol::{FileSystem, LocalFileSystem};

/// Maximum text subtitle size accepted (20 MiB).
pub const MAX_TEXT_SUBTITLE_BYTES: u64 = 20 * 1024 * 1024;
/// Largest text subtitle read over the network (10 MiB).
pub const MAX_NETWORK_TEXT_SUBTITLE_BYTES: u64 = 10 * 1024 * 1024;
/// Largest single bitmap subtitle (128 MiB).
pub const MAX_BITMAP_SUBTITLE_BYTES: u64 = 128 * 1024 * 1024;
/// Subtitle cache directory budget (256 MiB).
pub const MAX_SUBTITLE_CACHE_BYTES: u64 = 256 * 1024 * 1024;
/// Maximum total size of automatically downloaded bitmap subtitles.
pub const MAX_AUTO_BITMAP_SUBTITLE_BYTES: u64 = 150 * 1024 * 1024;
/// Maximum companion subtitles added automatically per video.
pub const MAX_COMPANION_SUBTITLES: usize = 32;
/// Maximum combined size of a downloaded VobSub `.idx`/`.sub` pair.
pub const MAX_SUBTITLE_PAIR_BYTES: u64 = 64 * 1024 * 1024;

const SUBTITLE_FOLDER_NAMES: &[&str] = &["subs", "sub", "subtitles", "字幕"];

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
    let lower = base.to_ascii_lowercase();
    let mut subtags = lower.split(['-', '_']);
    let primary = subtags.next().unwrap_or_default();
    // Systems name Chinese as language, script and region. The script decides,
    // and the region stands for it when there is none.
    if matches!(primary, "zh" | "chi" | "zho" | "cmn" | "yue") {
        let rest: Vec<&str> = subtags.collect();
        let has = |names: &[&str]| rest.iter().any(|part| names.contains(part));
        if has(&["hans"]) {
            return "zh-hans".into();
        }
        if has(&["hant"]) {
            return "zh-hant".into();
        }
        if has(&["cn", "sg"]) {
            return "zh-hans".into();
        }
        if has(&["tw", "hk", "mo"]) {
            return "zh-hant".into();
        }
    }
    // Not file name tags: `hi` there means hearing impaired.
    match primary {
        "id" | "ind" => return "id".into(),
        "hi" | "hin" => return "hi".into(),
        _ => {}
    }
    if let Some(code) = language_alias(base).or_else(|| language_alias(primary)) {
        return code.to_lowercase();
    }
    // A two or three letter code is a language: its region is not another one.
    if matches!(primary.len(), 2 | 3) && primary.bytes().all(|b| b.is_ascii_alphabetic()) {
        return primary.to_string();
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

/// One entry in a flattened companion directory listing.
///
/// `path` is relative to the video's directory and uses `/` separators.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompanionEntry {
    pub path: String,
    pub is_dir: bool,
    pub size: Option<u64>,
}

impl CompanionEntry {
    pub fn file(path: impl Into<String>) -> Self {
        Self {
            path: path.into(),
            is_dir: false,
            size: None,
        }
    }

    pub fn file_with_size(path: impl Into<String>, size: Option<u64>) -> Self {
        Self {
            path: path.into(),
            is_dir: false,
            size,
        }
    }

    pub fn dir(path: impl Into<String>) -> Self {
        Self {
            path: path.into(),
            is_dir: true,
            size: None,
        }
    }
}

/// Why a companion subtitle was not downloaded by itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SkipReason {
    /// A bitmap subtitle in a language the user did not ask for.
    LanguageNotPreferred,
    /// The bitmap subtitles of this video already take the automatic total.
    OverDownloadLimit,
    /// Larger than a single subtitle may be; asking for it fails too.
    TooLarge,
    /// Its download failed.
    Failed,
}

/// One companion subtitle that was found and not downloaded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkippedCompanionSubtitle {
    pub path: String,
    pub title: String,
    pub language: Option<String>,
    pub size_bytes: Option<u64>,
    pub reason: SkipReason,
}

/// A companion subtitle matched by the pure filename rules.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompanionMatch {
    /// Path relative to the video's directory using `/` separators.
    pub path: String,
    pub tags: SubtitleTagInfo,
}

/// Tells a read when playback needs the connection.
#[derive(Clone)]
pub struct ReadPace(tokio::sync::watch::Receiver<bool>);

impl ReadPace {
    pub(crate) fn new(held: tokio::sync::watch::Receiver<bool>) -> Self {
        Self(held)
    }

    pub fn is_held(&self) -> bool {
        *self.0.borrow()
    }

    /// Returns once the read may go on. Call it before each piece.
    pub async fn wait(&self) {
        let mut held = self.0.clone();
        // A closed channel means the session is gone and with it the read.
        let _ = held.wait_for(|held| !*held).await;
    }
}

/// Lists names and reads files for network companion subtitle discovery.
///
/// Paths are relative to the video's directory and use `/` separators; `""`
/// denotes that directory. `list_names` returns the discovered entries for the
/// requested directory with paths relative to the video's directory.
pub trait CompanionProvider: Send + Sync {
    fn list_names<'a>(
        &'a self,
        dir: &'a str,
    ) -> BoxFuture<'a, Result<Vec<CompanionEntry>, SessionError>>;

    fn read_file<'a>(
        &'a self,
        path: &'a str,
        max_bytes: u64,
    ) -> BoxFuture<'a, Result<Vec<u8>, SessionError>>;

    /// Reads a file while reporting bytes of progress. The session uses this
    /// to implement a stall timeout instead of a whole-transfer timeout.
    fn read_file_with_progress<'a>(
        &'a self,
        path: &'a str,
        max_bytes: u64,
        progress: Arc<dyn Fn(u64) + Send + Sync>,
    ) -> BoxFuture<'a, Result<Vec<u8>, SessionError>> {
        let _ = progress;
        self.read_file(path, max_bytes)
    }

    /// Like `read_file_with_progress`, standing aside while `pace` says so.
    fn read_file_paced<'a>(
        &'a self,
        path: &'a str,
        max_bytes: u64,
        progress: Arc<dyn Fn(u64) + Send + Sync>,
        pace: ReadPace,
    ) -> BoxFuture<'a, Result<Vec<u8>, SessionError>> {
        Box::pin(async move {
            pace.wait().await;
            self.read_file_with_progress(path, max_bytes, progress)
                .await
        })
    }
}

impl CompanionProvider for LocalFileSystem {
    fn list_names<'a>(
        &'a self,
        dir: &'a str,
    ) -> BoxFuture<'a, Result<Vec<CompanionEntry>, SessionError>> {
        Box::pin(async move {
            let mut listing = self.list(dir).await?;
            let mut entries = Vec::new();
            while let Some(batch) = listing.next_batch().await {
                let batch = batch?;
                for entry in batch {
                    entries.push(CompanionEntry {
                        path: entry.path,
                        is_dir: entry.kind == EntryKind::Directory,
                        size: entry.size,
                    });
                }
            }
            Ok(entries)
        })
    }

    fn read_file<'a>(
        &'a self,
        path: &'a str,
        max_bytes: u64,
    ) -> BoxFuture<'a, Result<Vec<u8>, SessionError>> {
        Box::pin(async move {
            let bytes = self.read_small(path, max_bytes).await?;
            Ok(bytes.to_vec())
        })
    }
}

pub(crate) fn split_relative_path(path: &str) -> (&str, &str) {
    match path.rsplit_once('/') {
        Some((parent, name)) => (parent, name),
        None => ("", path),
    }
}

fn split_name_extension(name: &str) -> Option<(&str, &str)> {
    let (stem, ext) = name.rsplit_once('.')?;
    if stem.is_empty() || ext.is_empty() {
        return None;
    }
    Some((stem, ext))
}

pub(crate) fn is_subtitle_folder_name(name: &str) -> bool {
    let lower = name.to_lowercase();
    SUBTITLE_FOLDER_NAMES.contains(&lower.as_str())
}

/// Applies the companion subtitle rules to a directory listing without
/// touching the filesystem.
///
/// The listing includes direct entries of the video's directory and, for the
/// subtitle folders, their direct children and the direct children of a
/// matching named subfolder. Matching is limited to one nested level.
pub fn match_companion_subtitles(
    video_filename: &str,
    entries: &[CompanionEntry],
) -> Vec<CompanionMatch> {
    match_companion_subtitles_limited(video_filename, entries, MAX_COMPANION_SUBTITLES)
}

/// Like [`match_companion_subtitles`] with an explicit result limit.
pub fn match_companion_subtitles_limited(
    video_filename: &str,
    entries: &[CompanionEntry],
    limit: usize,
) -> Vec<CompanionMatch> {
    let video_name = split_relative_path(video_filename).1;
    let Some((video_stem, _)) = split_name_extension(video_name) else {
        return Vec::new();
    };
    let prefix = video_stem.to_lowercase();
    if prefix.is_empty() || limit == 0 {
        return Vec::new();
    }
    let video_name_lower = video_name.to_lowercase();
    let mut root_video_stems: Vec<String> = Vec::new();
    let mut root_video_count = 0usize;
    let mut saw_target_video = false;
    let target_extension = split_name_extension(video_name)
        .map(|(_, ext)| ext.to_lowercase())
        .unwrap_or_default();
    for entry in entries {
        if entry.is_dir || entry.path.contains('/') {
            continue;
        }
        let Some((stem, ext)) = split_name_extension(&entry.path) else {
            continue;
        };
        let counts_as_media = is_video_extension(ext)
            || (!target_extension.is_empty() && ext.eq_ignore_ascii_case(&target_extension));
        if counts_as_media {
            root_video_count += 1;
            root_video_stems.push(stem.to_lowercase());
            if entry.path == video_name {
                saw_target_video = true;
            }
        }
    }
    if !saw_target_video {
        root_video_stems.push(prefix.clone());
        root_video_count += 1;
    }
    let owned_by_longer_video = |lower_stem: &str| {
        root_video_stems.iter().any(|other| {
            other.len() > prefix.len() && other != &prefix && stem_matches_video(lower_stem, other)
        })
    };
    let make_match = |path: String, suffix_tags_stem: &str| -> CompanionMatch {
        CompanionMatch {
            path,
            tags: classify_subtitle_suffix(suffix_tags_stem),
        }
    };
    let mut candidates: Vec<(String, CompanionMatch)> = Vec::new();
    let add_candidate =
        |candidates: &mut Vec<(String, CompanionMatch)>, path: String, tags_stem: &str| {
            let lower_path = path.to_lowercase();
            if candidates
                .iter()
                .any(|(existing, _)| existing.to_lowercase() == lower_path)
            {
                return;
            }
            candidates.push((lower_path, make_match(path, tags_stem)));
        };
    // Same-directory subtitles. With only one video in the folder, every
    // subtitle file in that folder belongs to it.
    let root_include_all = root_video_count == 1;
    for entry in entries {
        if entry.is_dir || entry.path.contains('/') {
            continue;
        }
        let name = entry.path.as_str();
        if name == video_name {
            continue;
        }
        let Some((stem, ext)) = split_name_extension(name) else {
            continue;
        };
        if !is_subtitle_extension(ext) {
            continue;
        }
        let lower_stem = stem.to_lowercase();
        let matches =
            stem_matches_video(&lower_stem, &prefix) && !owned_by_longer_video(&lower_stem);
        if !root_include_all && !matches {
            continue;
        }
        let tags_stem = if matches {
            lower_stem[prefix.len()..].to_string()
        } else {
            lower_stem.clone()
        };
        add_candidate(&mut candidates, name.to_string(), &tags_stem);
    }
    // One-level subtitle folders.
    let subtitle_dirs: Vec<String> = entries
        .iter()
        .filter(|entry| entry.is_dir && !entry.path.contains('/'))
        .filter(|entry| is_subtitle_folder_name(&entry.path))
        .map(|entry| entry.path.clone())
        .collect();
    for dir in subtitle_dirs {
        let dir_prefix = format!("{dir}/");
        let children: Vec<&CompanionEntry> = entries
            .iter()
            .filter(|entry| entry.path.starts_with(&dir_prefix))
            .filter(|entry| !entry.path[dir_prefix.len()..].contains('/'))
            .collect();
        let include_all = root_video_count == 1;
        for child in &children {
            if child.is_dir {
                let child_name = child.path[dir_prefix.len()..].to_lowercase();
                if child_name == prefix || child_name == video_name_lower {
                    let child_prefix = format!("{}/", child.path);
                    for nested in entries.iter().filter(|entry| {
                        !entry.is_dir
                            && entry.path.starts_with(&child_prefix)
                            && !entry.path[child_prefix.len()..].contains('/')
                    }) {
                        let name = &nested.path[child_prefix.len()..];
                        let Some((stem, ext)) = split_name_extension(name) else {
                            continue;
                        };
                        if !is_subtitle_extension(ext) {
                            continue;
                        }
                        let lower_stem = stem.to_lowercase();
                        let tags_stem = if stem_matches_video(&lower_stem, &prefix) {
                            lower_stem[prefix.len()..].to_string()
                        } else {
                            lower_stem.clone()
                        };
                        add_candidate(&mut candidates, nested.path.clone(), &tags_stem);
                    }
                }
                continue;
            }
            let name = &child.path[dir_prefix.len()..];
            let Some((stem, ext)) = split_name_extension(name) else {
                continue;
            };
            if !is_subtitle_extension(ext) {
                continue;
            }
            let lower_stem = stem.to_lowercase();
            let matches =
                stem_matches_video(&lower_stem, &prefix) && !owned_by_longer_video(&lower_stem);
            if !include_all && !matches {
                continue;
            }
            let tags_stem = if matches {
                lower_stem[prefix.len()..].to_string()
            } else {
                lower_stem.clone()
            };
            add_candidate(&mut candidates, child.path.clone(), &tags_stem);
        }
    }
    // Pair rule is scoped to the same directory.
    let idx_keys: Vec<(String, String)> = candidates
        .iter()
        .filter_map(|(_, item)| {
            let (raw_parent, raw_name) = split_relative_path(&item.path);
            let (stem, ext) = split_name_extension(raw_name)?;
            if ext.eq_ignore_ascii_case("idx") {
                Some((raw_parent.to_lowercase(), stem.to_lowercase()))
            } else {
                None
            }
        })
        .collect();
    candidates.retain(|(_, item)| {
        let (parent, name) = split_relative_path(&item.path);
        let Some((stem, ext)) = split_name_extension(name) else {
            return true;
        };
        if !ext.eq_ignore_ascii_case("sub") {
            return true;
        }
        let key = (parent.to_lowercase(), stem.to_lowercase());
        !idx_keys.contains(&key)
    });
    candidates.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.path.cmp(&b.1.path)));
    candidates.truncate(limit);
    candidates.into_iter().map(|(_, item)| item).collect()
}

fn collect_local_listing(
    parent: &Path,
    prefix: &str,
    video_stem_lower: &str,
    video_name_lower: &str,
    stop: &dyn Fn() -> bool,
) -> Option<Vec<CompanionEntry>> {
    let Ok(read) = fs::read_dir(parent) else {
        return Some(Vec::new());
    };
    let mut entries = Vec::new();
    for entry in read.flatten() {
        if stop() {
            return None;
        }
        let Some(name) = entry.file_name().to_str().map(str::to_string) else {
            continue;
        };
        let path = entry.path();
        let is_dir = path.is_dir();
        let rel = if prefix.is_empty() {
            name.clone()
        } else {
            format!("{prefix}/{name}")
        };
        let size = if is_dir {
            None
        } else {
            entry.metadata().ok().map(|meta| meta.len())
        };
        entries.push(CompanionEntry {
            path: rel,
            is_dir,
            size,
        });
        if !is_dir {
            continue;
        }
        if prefix.is_empty() && is_subtitle_folder_name(&name) {
            entries.extend(collect_local_listing(
                &path,
                &name,
                video_stem_lower,
                video_name_lower,
                stop,
            )?);
        } else if !prefix.is_empty() && !prefix.contains('/') {
            let lower = name.to_lowercase();
            if lower == video_stem_lower || lower == video_name_lower {
                entries.extend(collect_local_listing(
                    &path,
                    &format!("{prefix}/{name}"),
                    video_stem_lower,
                    video_name_lower,
                    stop,
                )?);
            }
        }
    }
    Some(entries)
}

/// Scans the directory containing `video` for companion subtitle files.
///
/// A candidate's stem must equal the video stem or follow it with a separator
/// (`.`, space, `-`, `_`, `[`, `(`, `【`, `（`). A subtitle that also matches a
/// longer video filename in the same directory belongs to that longer video.
/// At most `limit` files are returned in deterministic filename order.
pub fn scan_companion_subtitles(video: &Path, limit: usize) -> Vec<CompanionSubtitle> {
    scan_companion_subtitles_unless(video, limit, &|| false).unwrap_or_default()
}

/// Like [`scan_companion_subtitles`], but gives up with `None` once `stop` says
/// so. It is asked before each directory entry: a folder can hold so many that
/// listing it takes seconds, and a replaced scan must not keep its worker.
pub(crate) fn scan_companion_subtitles_unless(
    video: &Path,
    limit: usize,
    stop: &dyn Fn() -> bool,
) -> Option<Vec<CompanionSubtitle>> {
    let Some(parent) = video.parent() else {
        return Some(Vec::new());
    };
    let Some(video_name) = video.file_name().and_then(|s| s.to_str()) else {
        return Some(Vec::new());
    };
    let Some((video_stem, _)) = split_name_extension(video_name) else {
        return Some(Vec::new());
    };
    let video_stem_lower = video_stem.to_lowercase();
    let video_name_lower = video_name.to_lowercase();
    let entries = collect_local_listing(parent, "", &video_stem_lower, &video_name_lower, stop)?;
    let found = match_companion_subtitles_limited(video_name, &entries, limit)
        .into_iter()
        .map(|matched| {
            let mut path = parent.to_path_buf();
            for segment in matched.path.split('/') {
                path.push(segment);
            }
            CompanionSubtitle {
                path,
                tags: matched.tags,
            }
        })
        .collect();
    Some(found)
}

/// Writes a downloaded VobSub `.idx`/`.sub` pair under the subtitle cache with
/// matching base names so mpv can open them together.
pub(crate) fn write_subtitle_pair_protected(
    cache_dir: &Path,
    idx_bytes: &[u8],
    sub_bytes: &[u8],
    cache_limit: u64,
    protected: &[PathBuf],
) -> Result<PathBuf, SessionError> {
    let dir = cache_subdir(cache_dir);
    fs::create_dir_all(&dir)
        .map_err(|e| SessionError::Io(format!("create subtitle cache: {e}")))?;
    let mut hasher = Sha256::new();
    hasher.update(idx_bytes);
    hasher.update(sub_bytes);
    let digest = hasher.finalize();
    let mut base = String::with_capacity(digest.len() * 2);
    for byte in digest {
        base.push_str(&format!("{byte:02x}"));
    }
    let idx_path = dir.join(format!("{base}.idx"));
    let sub_path = dir.join(format!("{base}.sub"));
    fs::write(&idx_path, idx_bytes)
        .map_err(|e| SessionError::Io(format!("write subtitle cache: {e}")))?;
    fs::write(&sub_path, sub_bytes)
        .map_err(|e| SessionError::Io(format!("write subtitle cache: {e}")))?;
    let mut keep = protected.to_vec();
    keep.push(idx_path.clone());
    keep.push(sub_path);
    prune_cache(&dir, cache_limit, &keep)?;
    Ok(idx_path)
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
    protected: &[PathBuf],
) -> Result<PathBuf, SessionError> {
    let dir = cache_subdir(cache_dir);
    fs::create_dir_all(&dir)
        .map_err(|e| SessionError::Io(format!("create subtitle cache: {e}")))?;
    let filename = format!("{}.{}", content_hash(bytes), normalize_extension(ext));
    let path = dir.join(filename);
    fs::write(&path, bytes).map_err(|e| SessionError::Io(format!("write subtitle cache: {e}")))?;
    let mut keep = protected.to_vec();
    keep.push(path.clone());
    prune_cache(&dir, cache_limit, &keep)?;
    Ok(path)
}

fn prune_cache(dir: &Path, limit: u64, keep: &[PathBuf]) -> Result<(), SessionError> {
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
    let mut keep = keep.to_vec();
    for kept in keep.clone() {
        if let Some(ext) = kept.extension().and_then(|ext| ext.to_str()) {
            let lower = ext.to_ascii_lowercase();
            if lower == "idx" || lower == "sub" {
                let sibling = kept.with_extension(if lower == "idx" { "sub" } else { "idx" });
                if !keep.contains(&sibling) {
                    keep.push(sibling);
                }
            }
        }
    }
    entries.sort_by_key(|(modified, _, _)| *modified);
    for (_, len, path) in entries {
        if total <= limit {
            break;
        }
        if keep.iter().any(|kept| kept == &path) {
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
#[cfg(test)]
pub(crate) fn prepare_local_subtitle(
    path: &Path,
    cache_dir: &Path,
    cache_limit: u64,
) -> Result<PathBuf, SessionError> {
    prepare_local_subtitle_protected(path, cache_dir, cache_limit, &[])
}

pub(crate) fn prepare_local_subtitle_protected(
    path: &Path,
    cache_dir: &Path,
    cache_limit: u64,
    protected: &[PathBuf],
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
        Decoded::Converted(utf8) => {
            write_cache_file(cache_dir, &utf8, &ext, cache_limit, protected)
        }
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
#[cfg(test)]
pub(crate) fn prepare_subtitle_bytes_with_hint(
    bytes: &[u8],
    ext: &str,
    filename_hint: Option<&str>,
    cache_dir: &Path,
    cache_limit: u64,
) -> Result<PathBuf, SessionError> {
    prepare_subtitle_bytes_with_hint_protected(
        bytes,
        ext,
        filename_hint,
        cache_dir,
        cache_limit,
        &[],
    )
}

pub(crate) fn prepare_subtitle_bytes_with_hint_protected(
    bytes: &[u8],
    ext: &str,
    filename_hint: Option<&str>,
    cache_dir: &Path,
    cache_limit: u64,
    protected: &[PathBuf],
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
        return write_cache_file(cache_dir, bytes, &ext, cache_limit, protected);
    }
    if ext == "sub" && looks_binary_sub(bytes) {
        return write_cache_file(cache_dir, bytes, &ext, cache_limit, protected);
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
    write_cache_file(cache_dir, &output, &ext, cache_limit, protected)
}
