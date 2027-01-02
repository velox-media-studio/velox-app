use velox_model::library::AttachmentKind;
use velox_protocol::{DirEntry, EntryKind, ProtocolError};

const VIDEO_EXTENSIONS: &[&str] = &[
    "mkv", "mk3d", "mp4", "m4v", "mov", "avi", "wmv", "asf", "flv", "f4v", "webm", "ts", "m2ts",
    "mts", "mpg", "mpeg", "m2v", "vob", "ogv", "ogm", "rm", "rmvb", "3gp", "3g2", "divx", "dv",
    "mxf",
];
const SUBTITLE_EXTENSIONS: &[&str] = &["srt", "ass", "ssa", "sub", "idx", "sup", "vtt", "smi"];
const IMAGE_EXTENSIONS: &[&str] = &["jpg", "jpeg", "png", "webp"];
const SYSTEM_FOLDERS: &[&str] = &[
    "@eadir",
    "#recycle",
    "#snapshot",
    "@recycle",
    "@recently-snapshot",
    ".@__thumb",
    "$recycle.bin",
    "system volume information",
    "lost+found",
    "__macosx",
    "network trash folder",
    "temporary items",
];

pub fn extension_lower(name: &str) -> Option<String> {
    let index = name.rfind('.')?;
    if index + 1 >= name.len() {
        return None;
    }
    Some(name[index + 1..].to_ascii_lowercase())
}

pub fn is_video_name(name: &str) -> bool {
    extension_lower(name).is_some_and(|ext| VIDEO_EXTENSIONS.contains(&ext.as_str()))
}

/// True when a directory entry can be shown/counted as a playable video.
///
/// Dot-prefixed entries (macOS resource forks such as `._movie.mkv`),
/// symbolic links, and special/non-regular files are never treated as videos.
pub fn is_video_entry(entry: &DirEntry) -> bool {
    entry.kind == EntryKind::File
        && !entry.symlink
        && !entry.name.starts_with('.')
        && is_video_name(&entry.name)
}

/// True when an entry is a regular, non-hidden-dot file that may be classified
/// by its name (attachments such as posters and subtitles).
pub fn is_regular_named_entry(entry: &DirEntry) -> bool {
    entry.kind == EntryKind::File && !entry.symlink && !entry.name.starts_with('.')
}

pub fn is_iso_name(name: &str) -> bool {
    extension_lower(name).is_some_and(|ext| ext == "iso")
}

pub fn attachment_kind(name: &str) -> Option<AttachmentKind> {
    let ext = extension_lower(name)?;
    if SUBTITLE_EXTENSIONS.contains(&ext.as_str()) {
        Some(AttachmentKind::Subtitle)
    } else if ext == "nfo" {
        Some(AttachmentKind::Nfo)
    } else if IMAGE_EXTENSIONS.contains(&ext.as_str()) {
        Some(AttachmentKind::Image)
    } else {
        None
    }
}

pub fn is_hidden_or_system_folder(entry: &DirEntry) -> bool {
    entry.hidden == Some(true) || is_dot_or_system_folder(entry)
}

/// The folders no listing shows. One that the server only marks hidden is not
/// among them: asking to see everything shows it.
pub fn is_dot_or_system_folder(entry: &DirEntry) -> bool {
    if entry.name.starts_with('.') {
        return true;
    }
    let lower = entry.name.to_ascii_lowercase();
    SYSTEM_FOLDERS.contains(&lower.as_str())
}

pub(crate) fn is_bdmv_folder(path: &str) -> bool {
    path.rsplit('/')
        .next()
        .is_some_and(|name| name.eq_ignore_ascii_case("BDMV"))
}

pub(crate) fn is_video_ts_folder(path: &str) -> bool {
    path.rsplit('/')
        .next()
        .is_some_and(|name| name.eq_ignore_ascii_case("VIDEO_TS"))
}

pub(crate) fn is_bdmv_stream_folder(path: &str) -> bool {
    let mut parts = path.rsplit('/');
    let Some(stream) = parts.next() else {
        return false;
    };
    let Some(bdmv) = parts.next() else {
        return false;
    };
    stream.eq_ignore_ascii_case("STREAM") && bdmv.eq_ignore_ascii_case("BDMV")
}

pub(crate) fn is_aria2_name(name: &str) -> bool {
    extension_lower(name).is_some_and(|ext| ext == "aria2")
}

pub(crate) fn is_incomplete_extension(name: &str) -> bool {
    extension_lower(name).is_some_and(|ext| {
        matches!(
            ext.as_str(),
            "part" | "crdownload" | "!qb" | "downloading" | "tmp"
        )
    })
}

pub fn sanitize_error(error: &ProtocolError) -> String {
    match error {
        ProtocolError::Timeout(_) => "timed out".to_string(),
        ProtocolError::Interrupted(_) => "connection interrupted".to_string(),
        ProtocolError::Unreachable(_) => "server unreachable".to_string(),
        ProtocolError::Transient(_) => "server temporarily unavailable".to_string(),
        ProtocolError::Unauthorized => "authentication failed".to_string(),
        ProtocolError::PermissionDenied(_) => "permission denied".to_string(),
        ProtocolError::NotFound(_) => "not found".to_string(),
        ProtocolError::Io(io) => match io.kind() {
            std::io::ErrorKind::NotFound => "not found".to_string(),
            std::io::ErrorKind::PermissionDenied => "permission denied".to_string(),
            _ => "I/O error".to_string(),
        },
        ProtocolError::InvalidResponse(_) => "invalid server response".to_string(),
        ProtocolError::InvalidPath(_) => "invalid path".to_string(),
        ProtocolError::TooLarge(_) => "response too large".to_string(),
        ProtocolError::Unsupported(_)
        | ProtocolError::NotSupportedServer(_)
        | ProtocolError::ShareListingDenied
        | ProtocolError::RangeNotSupported => "unsupported server".to_string(),
        ProtocolError::SourceChanged => "source changed".to_string(),
        ProtocolError::InvalidRange => "invalid range".to_string(),
        ProtocolError::CertificateUntrusted(_) => "certificate is not trusted".to_string(),
        ProtocolError::InvalidUrl(_) => "invalid URL".to_string(),
        ProtocolError::KeychainLocked | ProtocolError::KeychainUnavailable => {
            "credential store unavailable".to_string()
        }
    }
}

pub fn epoch_sec_from_modified(modified: Option<std::time::SystemTime>) -> Option<i64> {
    let modified = modified?;
    modified
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .map(|duration| duration.as_secs() as i64)
}
