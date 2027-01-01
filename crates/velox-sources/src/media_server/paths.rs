//! How server ids become paths and names. See `docs/design/media-servers.md`.

use velox_mediaserver::{MediaItem, MediaKind, MediaTrack, MediaVersion, TrackKind};
use velox_protocol::{DirEntry, EntryKind};

/// Longest name shown for an entry, in bytes, before the extension.
const MAX_NAME_BYTES: usize = 200;
const DISC_MARK: &str = "disc";
const DISC_EXTENSION: &str = "m2ts";

/// Which image of an item a path points at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServerImage {
    Primary,
    Backdrop,
}

impl ServerImage {
    fn word(self) -> &'static str {
        match self {
            Self::Primary => "primary",
            Self::Backdrop => "backdrop",
        }
    }
}

/// What the last segment of a path stands for. Ids are already decoded.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Leaf {
    Folder(String),
    Video {
        item: String,
        version: String,
        disc: bool,
    },
    Subtitle {
        item: String,
        version: String,
    },
    Image {
        item: String,
        image: ServerImage,
    },
}

pub(crate) fn encode_id(id: &str) -> String {
    let mut out = String::with_capacity(id.len());
    for ch in id.chars() {
        match ch {
            '%' => out.push_str("%25"),
            '.' => out.push_str("%2E"),
            '/' => out.push_str("%2F"),
            '\\' => out.push_str("%5C"),
            '\0' => {}
            other => out.push(other),
        }
    }
    out
}

pub(crate) fn decode_id(segment: &str) -> String {
    percent_encoding::percent_decode_str(segment)
        .decode_utf8_lossy()
        .into_owned()
}

pub(crate) fn join(folder: &str, name: &str) -> String {
    if folder.is_empty() {
        name.to_string()
    } else {
        format!("{folder}/{name}")
    }
}

fn split(path: &str) -> (&str, &str) {
    path.rsplit_once('/').unwrap_or(("", path))
}

pub(crate) fn parse_leaf(path: &str) -> Option<Leaf> {
    let (_, name) = split(path);
    let parts: Vec<&str> = name.split('.').collect();
    if parts.iter().any(|part| part.is_empty()) {
        return None;
    }
    let count = parts.len();
    if count == 1 {
        return Some(Leaf::Folder(decode_id(name)));
    }
    let item = decode_id(parts[0]);
    let extension = parts[count - 1];
    if count == 3 && extension == "jpg" {
        let image = match parts[1] {
            "primary" => ServerImage::Primary,
            "backdrop" => ServerImage::Backdrop,
            _ => return None,
        };
        return Some(Leaf::Image { item, image });
    }
    if count < 3 {
        return None;
    }
    let version = decode_id(parts[1]);
    if velox_scan::media::attachment_kind(name)
        == Some(velox_model::library::AttachmentKind::Subtitle)
    {
        return Some(Leaf::Subtitle { item, version });
    }
    let disc = count == 4 && parts[2] == DISC_MARK;
    (count == 3 || disc).then_some(Leaf::Video {
        item,
        version,
        disc,
    })
}

/// The item and the version a video path of a server source stands for.
pub fn video_ids(path: &str) -> Option<(String, String)> {
    match parse_leaf(path)? {
        Leaf::Video { item, version, .. } => Some((item, version)),
        _ => None,
    }
}

/// The id of the library a path of a server source is under.
pub fn library_id(path: &str) -> String {
    decode_id(path.split('/').next().unwrap_or_default())
}

/// Whether a path of a server source is a disc, which cannot be played.
pub fn is_disc_path(path: &str) -> bool {
    matches!(parse_leaf(path), Some(Leaf::Video { disc: true, .. }))
}

/// Path of the image of the thing at `path`: a library, series, season,
/// folder or video.
pub fn image_path(path: &str, image: ServerImage) -> String {
    let (parent, name) = split(path);
    let id = name.split('.').next().unwrap_or(name);
    join(parent, &format!("{id}.{}.jpg", image.word()))
}

/// The extension for a server's container string, which may be a list.
fn extension_for(container: Option<&str>) -> String {
    for part in container.unwrap_or("").split(',') {
        let part = part.trim().to_ascii_lowercase();
        let extension = match part.as_str() {
            "matroska" => "mkv",
            "mpegts" => "ts",
            "quicktime" => "mov",
            other => other,
        };
        if velox_scan::media::is_video_name(&format!("a.{extension}")) {
            return extension.to_string();
        }
    }
    "mkv".to_string()
}

/// Path of one version of an item inside `folder`.
pub fn video_path(folder: &str, item_id: &str, version: &MediaVersion) -> String {
    let version_id = if version.id.is_empty() {
        item_id
    } else {
        &version.id
    };
    let stem = format!("{}.{}", encode_id(item_id), encode_id(version_id));
    let file = if version.disc {
        format!("{stem}.{DISC_MARK}.{DISC_EXTENSION}")
    } else {
        format!("{stem}.{}", extension_for(version.container.as_deref()))
    };
    join(folder, &file)
}

/// One playable version of an item, as a library import stores it.
pub struct LibraryVersion<'a> {
    pub path: String,
    /// The name to show instead of the path.
    pub name: String,
    pub version: &'a MediaVersion,
    /// Stream index and path of each external subtitle.
    pub subtitles: Vec<(i32, String)>,
}

/// The folder under a library, and under a series and season, for these ids.
pub fn library_folder(ids: &[&str]) -> String {
    ids.iter()
        .fold(String::new(), |folder, id| join(&folder, &encode_id(id)))
}

/// The versions of a movie or episode in `folder`, with the paths and names
/// browsing gives them. Discs are left out.
pub fn library_versions<'a>(folder: &str, item: &'a MediaItem) -> Vec<LibraryVersion<'a>> {
    let entries = item_entries(folder, item);
    item.versions
        .iter()
        .filter(|version| !version.disc)
        .filter_map(|version| {
            let path = video_path(folder, &item.id, version);
            let video = entries.iter().find(|entry| entry.path == path)?;
            Some(LibraryVersion {
                subtitles: subtitle_files(folder, video, version)
                    .into_iter()
                    .map(|subtitle| (subtitle.stream_index, subtitle.path))
                    .collect(),
                name: video.name.clone(),
                path,
                version,
            })
        })
        .collect()
}

/// A server title made fit to be a file name.
pub(crate) fn display_name(title: &str) -> String {
    let mut clean: String = title
        .chars()
        .map(|ch| match ch {
            '/' | '\\' => '-',
            ch if ch.is_control() => ' ',
            ch => ch,
        })
        .collect();
    clean = clean
        .trim()
        .trim_start_matches('.')
        .trim_start()
        .to_string();
    if clean.len() > MAX_NAME_BYTES {
        let mut end = MAX_NAME_BYTES;
        while !clean.is_char_boundary(end) {
            end -= 1;
        }
        clean.truncate(end);
    }
    if clean.is_empty() {
        "Untitled".to_string()
    } else {
        clean
    }
}

pub(crate) fn entry(
    path: String,
    name: String,
    kind: EntryKind,
    size: Option<u64>,
    etag: Option<String>,
) -> DirEntry {
    DirEntry {
        name,
        path,
        kind,
        size,
        modified: None,
        etag,
        hidden: Some(false),
        symlink: false,
    }
}

fn title_of(item: &MediaItem) -> String {
    match (item.kind, item.parent_index_number, item.index_number) {
        (MediaKind::Episode, Some(season), Some(episode)) => {
            format!("S{season:02}E{episode:02} - {}", item.name)
        }
        (MediaKind::Movie, _, _) => match item.production_year {
            Some(year) => format!("{} ({year})", item.name),
            None => item.name.clone(),
        },
        _ => item.name.clone(),
    }
}

/// One subtitle file the server keeps beside a version.
pub(crate) struct SubtitleFile {
    pub name: String,
    pub path: String,
    pub stream_index: i32,
    pub format: &'static str,
}

/// File extension and the format to ask the server for.
fn subtitle_kind(codec: Option<&str>) -> Option<(&'static str, &'static str)> {
    match codec?.to_ascii_lowercase().as_str() {
        "srt" | "subrip" | "mov_text" | "tx3g" => Some(("srt", "srt")),
        "ass" => Some(("ass", "ass")),
        "ssa" => Some(("ssa", "ass")),
        "vtt" | "webvtt" => Some(("vtt", "vtt")),
        "pgs" | "pgssub" | "sup" | "hdmv_pgs_subtitle" => Some(("sup", "pgssub")),
        _ => None,
    }
}

fn subtitle_tags(track: &MediaTrack) -> String {
    let language: String = track
        .language
        .as_deref()
        .unwrap_or("")
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric() || *ch == '-')
        .take(12)
        .collect();
    let mut tags = String::new();
    if !language.is_empty() {
        tags.push('.');
        tags.push_str(&language);
    }
    if track.is_forced {
        tags.push_str(".forced");
    }
    if track.is_default {
        tags.push_str(".default");
    }
    tags
}

/// The external subtitles of one version, named so that they are found beside
/// `video`.
pub(crate) fn subtitle_files(
    folder: &str,
    video: &DirEntry,
    version: &MediaVersion,
) -> Vec<SubtitleFile> {
    let (_, file) = split(&video.path);
    let mut parts = file.split('.');
    let (Some(item), Some(version_id)) = (parts.next(), parts.next()) else {
        return Vec::new();
    };
    let title = video
        .name
        .rsplit_once('.')
        .map_or(video.name.as_str(), |(stem, _)| stem);
    let mut found: Vec<SubtitleFile> = Vec::new();
    for track in &version.tracks {
        if track.kind != TrackKind::Subtitle || !track.is_external {
            continue;
        }
        let Some((extension, format)) = subtitle_kind(track.codec.as_deref()) else {
            continue;
        };
        let tags = subtitle_tags(track);
        let mut ordinal = 1;
        let mut suffix = format!("{tags}.{extension}");
        while found.iter().any(|other| other.path.ends_with(&suffix)) {
            ordinal += 1;
            suffix = format!("{tags}.{ordinal}.{extension}");
        }
        found.push(SubtitleFile {
            name: format!("{title}{suffix}"),
            path: join(folder, &format!("{item}.{version_id}{suffix}")),
            stream_index: track.index,
            format,
        });
    }
    found
}

/// The entries one item adds to `folder`: a folder, or a file for each version
/// followed by its subtitle files. Items with nothing to show add nothing.
pub(crate) fn item_entries(folder: &str, item: &MediaItem) -> Vec<DirEntry> {
    match item.kind {
        MediaKind::Series | MediaKind::Season | MediaKind::Folder | MediaKind::BoxSet => {
            vec![entry(
                join(folder, &encode_id(&item.id)),
                display_name(&item.name),
                EntryKind::Directory,
                None,
                item.primary_image_tag.clone(),
            )]
        }
        MediaKind::Movie | MediaKind::Episode | MediaKind::Video | MediaKind::Unknown => {
            let mut entries = Vec::new();
            // A missing or unaired episode has no version and adds nothing.
            let versions = item.versions.iter().filter(|version| {
                item.kind != MediaKind::Unknown
                    || version
                        .tracks
                        .iter()
                        .any(|track| track.kind == TrackKind::Video)
            });
            for (index, version) in versions.enumerate() {
                let path = video_path(folder, &item.id, version);
                let mut title = title_of(item);
                if item.versions.len() > 1 {
                    let label = match version.name.as_deref() {
                        Some(name) if !name.trim().is_empty() => name.to_string(),
                        _ => (index + 1).to_string(),
                    };
                    title = format!("{title} - {label}");
                }
                if version.disc {
                    title.push_str(" [disc]");
                }
                let extension = path.rsplit('.').next().unwrap_or("mkv");
                let name = format!("{}.{extension}", display_name(&title));
                let video = entry(
                    path.clone(),
                    name,
                    EntryKind::File,
                    version.size_bytes,
                    None,
                );
                let subtitles = subtitle_files(folder, &video, version);
                entries.push(video);
                entries.extend(
                    subtitles
                        .into_iter()
                        .map(|sub| entry(sub.path, sub.name, EntryKind::File, None, None)),
                );
            }
            entries
        }
        _ => Vec::new(),
    }
}
