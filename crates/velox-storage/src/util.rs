use rusqlite::types::Type;
use rusqlite::Error as SqlError;
use std::time::{SystemTime, UNIX_EPOCH};
use velox_model::library::{
    FileMatchState, ImageKind, MatchStatus, MediaRef, ScanStatus, SourceKind,
};
use velox_model::HdrFormat;

pub(crate) fn now_epoch_sec() -> i64 {
    match SystemTime::now().duration_since(UNIX_EPOCH) {
        Ok(duration) => duration.as_secs() as i64,
        Err(_) => 0,
    }
}

/// Lowercases, converts full-width ASCII to half-width and drops punctuation
/// and whitespace so search ignores those differences.
pub(crate) fn mapped_search_chars(input: &str) -> Vec<char> {
    use unicode_normalization::UnicodeNormalization;

    let decomposed: String = input.nfkd().collect();
    let without_combining_accents: String = decomposed
        .chars()
        .filter(|ch| !('\u{0300}'..='\u{036F}').contains(ch))
        .collect();
    let accent_free: String = without_combining_accents.nfc().collect();
    let mut out = Vec::with_capacity(input.len());
    for ch in accent_free.chars() {
        let mapped = match ch {
            '\u{3000}' => ' ',
            '\u{FF01}'..='\u{FF5E}' => {
                let code = ch as u32 - 0xFEE0;
                match char::from_u32(code) {
                    Some(c) => c,
                    None => ch,
                }
            }
            _ => ch,
        };
        for lower in mapped.to_lowercase() {
            out.push(lower);
        }
    }
    out
}

pub(crate) fn normalize_search(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in mapped_search_chars(input) {
        if ch.is_alphanumeric() {
            out.push(ch);
        }
    }
    out
}

/// Fallback used only for titles/keywords that contain no letters or digits
/// (for example `!!!` or emoji-only titles). Whitespace is discarded and
/// symbols keep their order so those titles remain searchable.
pub(crate) fn normalize_search_fallback(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in mapped_search_chars(input) {
        if !ch.is_whitespace() {
            out.push(ch);
        }
    }
    out
}

pub(crate) fn title_search_text(input: &str) -> String {
    let normalized = normalize_search(input);
    if normalized.is_empty() {
        normalize_search_fallback(input)
    } else {
        normalized
    }
}

/// Pinyin as it is typed, with "v" for "ü". Folding would drop the dots and
/// read "lü" as "lu".
pub(crate) fn pinyin_typed(input: &str) -> String {
    input
        .replace("u\u{308}", "v")
        .replace("U\u{308}", "v")
        .replace(['ü', 'Ü'], "v")
}

/// [`title_search_text`] with traditional characters read as simplified ones.
/// Only search uses it; matching keeps titles as they are.
pub(crate) fn search_fold(input: &str) -> String {
    title_search_text(input)
        .chars()
        .map(crate::variants::simplified)
        .collect()
}

pub(crate) fn search_query_text(input: &str) -> String {
    if input.trim().is_empty() {
        return String::new();
    }
    let normalized = normalize_search(input);
    if normalized.is_empty() {
        normalize_search_fallback(input)
    } else {
        normalized
    }
}

pub(crate) fn invalid_column(column: usize, message: impl Into<String>) -> SqlError {
    SqlError::FromSqlConversionFailure(column, Type::Text, message.into().into())
}

pub(crate) fn source_kind_str(kind: SourceKind) -> &'static str {
    match kind {
        SourceKind::Local => "local",
        SourceKind::Smb => "smb",
        SourceKind::Webdav => "webdav",
        SourceKind::Jellyfin => "jellyfin",
        SourceKind::Emby => "emby",
        SourceKind::Plex => "plex",
    }
}

pub(crate) fn source_kind_from_str(value: &str) -> Option<SourceKind> {
    match value {
        "local" => Some(SourceKind::Local),
        "smb" => Some(SourceKind::Smb),
        "webdav" => Some(SourceKind::Webdav),
        "jellyfin" => Some(SourceKind::Jellyfin),
        "emby" => Some(SourceKind::Emby),
        "plex" => Some(SourceKind::Plex),
        _ => None,
    }
}

pub(crate) fn scan_status_from_str(value: &str) -> Option<ScanStatus> {
    match value {
        "completed" => Some(ScanStatus::Completed),
        "interrupted" => Some(ScanStatus::Interrupted),
        "failed" => Some(ScanStatus::Failed),
        _ => None,
    }
}

pub(crate) fn match_status_str(status: MatchStatus) -> &'static str {
    match status {
        MatchStatus::Auto => "auto",
        MatchStatus::Manual => "manual",
        MatchStatus::Unmatched => "unmatched",
    }
}

pub(crate) fn match_status_from_str(value: &str) -> Option<MatchStatus> {
    match value {
        "auto" => Some(MatchStatus::Auto),
        "manual" => Some(MatchStatus::Manual),
        "unmatched" => Some(MatchStatus::Unmatched),
        _ => None,
    }
}

pub(crate) fn hdr_str(hdr: HdrFormat) -> &'static str {
    match hdr {
        HdrFormat::Sdr => "sdr",
        HdrFormat::Hdr10 => "hdr10",
        HdrFormat::Hdr10Plus => "hdr10_plus",
        HdrFormat::Hlg => "hlg",
        HdrFormat::DolbyVision => "dolby_vision",
    }
}

pub(crate) fn hdr_from_str(value: &str) -> Option<HdrFormat> {
    match value {
        "sdr" => Some(HdrFormat::Sdr),
        "hdr10" => Some(HdrFormat::Hdr10),
        "hdr10_plus" => Some(HdrFormat::Hdr10Plus),
        "hlg" => Some(HdrFormat::Hlg),
        "dolby_vision" => Some(HdrFormat::DolbyVision),
        _ => None,
    }
}

pub(crate) fn image_kind_str(kind: ImageKind) -> &'static str {
    match kind {
        ImageKind::Poster => "poster",
        ImageKind::Backdrop => "backdrop",
        ImageKind::Still => "still",
        ImageKind::Logo => "logo",
        ImageKind::Avatar => "avatar",
        ImageKind::PauseFrame => "pause_frame",
    }
}

pub(crate) fn image_kind_from_str(value: &str) -> Option<ImageKind> {
    match value {
        "poster" => Some(ImageKind::Poster),
        "backdrop" => Some(ImageKind::Backdrop),
        "still" => Some(ImageKind::Still),
        "logo" => Some(ImageKind::Logo),
        "avatar" => Some(ImageKind::Avatar),
        "pause_frame" => Some(ImageKind::PauseFrame),
        _ => None,
    }
}

pub(crate) fn file_match_state_from_str(value: &str) -> Option<FileMatchState> {
    match value {
        "pending" => Some(FileMatchState::Pending),
        "auto" => Some(FileMatchState::Auto),
        "manual" => Some(FileMatchState::Manual),
        "ignored" => Some(FileMatchState::Ignored),
        _ => None,
    }
}

pub(crate) fn media_ref_from_db(
    owner_type: &str,
    owner_id: i64,
    column: usize,
) -> Result<MediaRef, SqlError> {
    let id = u64::try_from(owner_id).map_err(|_| invalid_column(column, "negative owner id"))?;
    match owner_type {
        "movie" => Ok(MediaRef::Movie(id)),
        "show" => Ok(MediaRef::Show(id)),
        "season" => Ok(MediaRef::Season(id)),
        "episode" => Ok(MediaRef::Episode(id)),
        "person" => Ok(MediaRef::Person(id)),
        "file" => Ok(MediaRef::File(id)),
        other => Err(invalid_column(
            column,
            format!("unknown owner type {other}"),
        )),
    }
}

pub(crate) fn sort_title_or(sort_title: Option<&str>, title: &str) -> String {
    match sort_title {
        Some(value) if !value.trim().is_empty() => value.trim().to_string(),
        _ => title.trim().to_string(),
    }
}

/// Validates a source-relative path. Paths stored in the library always use
/// `/` separators, are relative, contain no `.`/`..` segments or leading
/// drive prefixes, and must not be empty unless the caller allows the root
/// path. Colons elsewhere in a file name are allowed.
pub(crate) fn validate_relative_path(
    path: &str,
    allow_empty: bool,
) -> Result<(), crate::StorageError> {
    let bytes = path.as_bytes();
    let drive_prefix = bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':';
    if path.contains('\0') || path.contains('\\') || path.starts_with('/') || drive_prefix {
        return Err(crate::StorageError::InvalidData(
            "path must be a relative path with '/' separators".to_string(),
        ));
    }
    if path.is_empty() {
        return if allow_empty {
            Ok(())
        } else {
            Err(crate::StorageError::InvalidData(
                "path must not be empty".to_string(),
            ))
        };
    }
    for part in path.split('/') {
        if part.is_empty() || part == "." || part == ".." {
            return Err(crate::StorageError::InvalidData(
                "path must not contain empty, '.' or '..' segments".to_string(),
            ));
        }
    }
    Ok(())
}

/// Returns the parent folder of a locator (empty for files in the root).
pub(crate) fn folder_of_locator(locator: &str) -> &str {
    match locator.rfind('/') {
        Some(index) => &locator[..index],
        None => "",
    }
}

/// Returns the final path component of a locator.
pub(crate) fn file_name_of_locator(locator: &str) -> &str {
    match locator.rfind('/') {
        Some(index) => &locator[index + 1..],
        None => locator,
    }
}

/// Normalizes a folder path for boundary matching while enforcing the same
/// relative `/` path rules. A single trailing slash is accepted for folders.
pub(crate) fn normalize_folder_path(folder: &str) -> Result<String, crate::StorageError> {
    if folder.starts_with('/') {
        return Err(crate::StorageError::InvalidData(
            "path must be a relative path with '/' separators".to_string(),
        ));
    }
    let trimmed = folder.trim_end_matches('/');
    validate_relative_path(trimmed, true)?;
    Ok(trimmed.to_string())
}

pub(crate) fn path_within_folder(path: &str, folder: &str) -> bool {
    if folder.is_empty() {
        return true;
    }
    path == folder
        || path
            .strip_prefix(folder)
            .is_some_and(|rest| rest.starts_with('/'))
}

pub(crate) fn bump_revision(conn: &rusqlite::Connection) -> Result<(), crate::StorageError> {
    conn.execute(
        "UPDATE library_revision SET revision = revision + 1 WHERE id = 0",
        [],
    )?;
    Ok(())
}

pub(crate) fn current_revision(conn: &rusqlite::Connection) -> Result<u64, crate::StorageError> {
    let revision: i64 = conn.query_row(
        "SELECT revision FROM library_revision WHERE id = 0",
        [],
        |row| row.get(0),
    )?;
    Ok(revision.max(0) as u64)
}
