//! Tolerant parsing of server JSON into the crate's public types.

use crate::backend::Backend;
use crate::error::MediaServerError;
use crate::types::{
    ticks_to_ms, Chapter, CollectionKind, HdrKind, ItemPage, ItemPerson, Library, LibraryPage,
    MediaItem, MediaKind, MediaTrack, MediaVersion, Session, TimeRange, TrackKind, UserItemData,
};
use serde_json::Value;
use std::collections::BTreeMap;

pub(crate) struct PublicInfoData {
    pub backend: Backend,
    pub name: String,
    pub version: String,
    pub server_id: String,
}

pub(crate) struct LoginData {
    pub session: Session,
    pub video_transcoding_allowed: Option<bool>,
}

pub(crate) struct ParsedSource {
    pub version: MediaVersion,
    pub container: Option<String>,
    pub raw_size: Option<u64>,
    pub transcoding_url: Option<String>,
    pub transcoding_container: Option<String>,
    pub supports_direct_play: bool,
    pub supports_direct_stream: bool,
    pub supports_transcoding: bool,
    pub default_audio_stream_index: Option<i32>,
    pub default_subtitle_stream_index: Option<i32>,
    pub chapters: Vec<Chapter>,
}

pub(crate) struct ParsedPlaybackInfo {
    pub play_session_id: Option<String>,
    pub error_code: Option<String>,
    pub sources: Vec<ParsedSource>,
}

fn field<'a>(value: &'a Value, key: &str) -> Option<&'a Value> {
    value.as_object().and_then(|object| object.get(key))
}

fn str_field(value: &Value, key: &str) -> Option<String> {
    field(value, key)
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
        .map(str::to_owned)
}

fn non_empty_string(value: Option<&Value>) -> Option<String> {
    value
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
        .map(str::to_owned)
}

fn number_as_u64(value: &Value) -> Option<u64> {
    match value {
        Value::Number(number) => number
            .as_u64()
            .or_else(|| number.as_i64().and_then(|n| u64::try_from(n).ok()))
            .or_else(|| {
                number.as_f64().and_then(|n| {
                    if n.is_finite() && n >= 0.0 && n <= u64::MAX as f64 {
                        Some(n as u64)
                    } else {
                        None
                    }
                })
            }),
        Value::String(text) => text.parse::<u64>().ok(),
        _ => None,
    }
}

fn number_as_i64(value: &Value) -> Option<i64> {
    match value {
        Value::Number(number) => number
            .as_i64()
            .or_else(|| number.as_u64().and_then(|n| i64::try_from(n).ok())),
        Value::String(text) => text.parse::<i64>().ok(),
        _ => None,
    }
}

fn u64_field(value: &Value, key: &str) -> Option<u64> {
    field(value, key).and_then(number_as_u64)
}

fn i64_field(value: &Value, key: &str) -> Option<i64> {
    field(value, key).and_then(number_as_i64)
}

fn f64_field(value: &Value, key: &str) -> Option<f64> {
    match field(value, key) {
        Some(Value::Number(number)) => number.as_f64(),
        Some(Value::String(text)) => text.parse::<f64>().ok(),
        _ => None,
    }
}

fn bool_field(value: &Value, key: &str) -> Option<bool> {
    match field(value, key) {
        Some(Value::Bool(flag)) => Some(*flag),
        Some(Value::String(text)) => match text.to_ascii_lowercase().as_str() {
            "true" => Some(true),
            "false" => Some(false),
            _ => None,
        },
        Some(Value::Number(number)) => number.as_i64().map(|n| n != 0),
        _ => None,
    }
}

fn array_field<'a>(value: &'a Value, key: &str) -> &'a [Value] {
    match field(value, key) {
        Some(Value::Array(items)) => items.as_slice(),
        _ => &[],
    }
}

fn string_array_field(value: &Value, key: &str) -> Vec<String> {
    array_field(value, key)
        .iter()
        .filter_map(|item| item.as_str())
        .map(str::to_owned)
        .collect()
}

fn kind_from_str(raw: Option<&str>) -> MediaKind {
    let Some(raw) = raw else {
        return MediaKind::Unknown;
    };
    match raw.to_ascii_lowercase().as_str() {
        "movie" => MediaKind::Movie,
        "series" => MediaKind::Series,
        "season" => MediaKind::Season,
        "episode" => MediaKind::Episode,
        "audio" | "audiobook" => MediaKind::Audio,
        "video" => MediaKind::Video,
        "musicalbum" => MediaKind::MusicAlbum,
        "musicartist" => MediaKind::MusicArtist,
        "playlist" => MediaKind::Playlist,
        "boxset" => MediaKind::BoxSet,
        "folder" | "collectionfolder" | "userview" | "aggregatefolder" | "userrootfolder"
        | "playlistsfolder" | "basepluginfolder" => MediaKind::Folder,
        "photo" => MediaKind::Photo,
        _ => MediaKind::Unknown,
    }
}

pub(crate) fn media_kind_wire(kind: MediaKind) -> Option<&'static str> {
    match kind {
        MediaKind::Movie => Some("Movie"),
        MediaKind::Series => Some("Series"),
        MediaKind::Season => Some("Season"),
        MediaKind::Episode => Some("Episode"),
        MediaKind::Audio => Some("Audio"),
        MediaKind::Video => Some("Video"),
        MediaKind::MusicAlbum => Some("MusicAlbum"),
        MediaKind::MusicArtist => Some("MusicArtist"),
        MediaKind::Playlist => Some("Playlist"),
        MediaKind::BoxSet => Some("BoxSet"),
        MediaKind::Folder => Some("Folder"),
        MediaKind::Photo => Some("Photo"),
        MediaKind::Unknown => None,
    }
}

fn collection_kind_from_str(raw: Option<&str>) -> CollectionKind {
    let Some(raw) = raw else {
        return CollectionKind::Unknown;
    };
    match raw.to_ascii_lowercase().as_str() {
        "movies" => CollectionKind::Movies,
        "tvshows" => CollectionKind::TvShows,
        "music" => CollectionKind::Music,
        "musicvideos" => CollectionKind::MusicVideos,
        "trailers" => CollectionKind::Trailers,
        "homevideos" => CollectionKind::HomeVideos,
        "boxsets" => CollectionKind::BoxSets,
        "books" => CollectionKind::Books,
        "photos" => CollectionKind::Photos,
        "livetv" => CollectionKind::LiveTv,
        "playlists" => CollectionKind::Playlists,
        "folders" => CollectionKind::Folders,
        _ => CollectionKind::Unknown,
    }
}

fn track_kind_from_str(raw: Option<&str>) -> TrackKind {
    match raw.map(|text| text.to_ascii_lowercase()).as_deref() {
        Some("video") => TrackKind::Video,
        Some("audio") => TrackKind::Audio,
        Some("subtitle") => TrackKind::Subtitle,
        _ => TrackKind::Other,
    }
}

fn looks_like_text_subtitle(codec: Option<&str>) -> bool {
    let Some(codec) = codec else {
        return false;
    };
    matches!(
        codec.to_ascii_lowercase().as_str(),
        "srt"
            | "subrip"
            | "ass"
            | "ssa"
            | "vtt"
            | "webvtt"
            | "mov_text"
            | "tx3g"
            | "ttml"
            | "dfxp"
            | "sami"
            | "smi"
            | "sub"
            | "microdvd"
            | "jacosub"
            | "mpl2"
            | "pjs"
            | "realtext"
            | "stl"
            | "lrc"
    )
}

fn parse_track(value: &Value, media_source_id: &str) -> Option<MediaTrack> {
    value.as_object()?;
    let index_i64 = i64_field(value, "Index")?;
    let index = i32::try_from(index_i64).ok()?;
    let kind = track_kind_from_str(str_field(value, "Type").as_deref());
    let codec = str_field(value, "Codec");
    let is_text_subtitle = match bool_field(value, "IsTextSubtitleStream") {
        Some(flag) => flag,
        None => kind == TrackKind::Subtitle && looks_like_text_subtitle(codec.as_deref()),
    };
    Some(MediaTrack {
        media_source_id: Some(media_source_id.to_string()),
        index,
        kind,
        codec,
        language: str_field(value, "Language"),
        title: str_field(value, "Title").or_else(|| str_field(value, "DisplayTitle")),
        is_default: bool_field(value, "IsDefault").is_some_and(|flag| flag),
        is_forced: bool_field(value, "IsForced").is_some_and(|flag| flag),
        is_external: bool_field(value, "IsExternal").is_some_and(|flag| flag),
        is_text_subtitle,
        width: u64_field(value, "Width").and_then(|n| u32::try_from(n).ok()),
        height: u64_field(value, "Height").and_then(|n| u32::try_from(n).ok()),
        channels: u64_field(value, "Channels").and_then(|n| u32::try_from(n).ok()),
        delivery_url: str_field(value, "DeliveryUrl"),
        profile: str_field(value, "Profile"),
        bitrate_bps: u64_field(value, "BitRate"),
        frame_rate_milli: f64_field(value, "RealFrameRate")
            .or_else(|| f64_field(value, "AverageFrameRate"))
            .filter(|rate| *rate > 0.0 && *rate < 1000.0)
            .map(|rate| (rate * 1000.0).round() as u32),
        hdr: parse_hdr(value),
        dolby_vision_profile: parse_dolby_vision_profile(value),
        hdr10_plus: bool_field(value, "Hdr10PlusPresentFlag").is_some_and(|flag| flag)
            || parse_hdr(value) == Some(HdrKind::Hdr10Plus)
            || str_field(value, "VideoRangeType")
                .is_some_and(|range| range.to_ascii_lowercase().ends_with("hdr10plus")),
        atmos: ["AudioSpatialFormat", "Profile", "DisplayTitle"]
            .iter()
            .filter_map(|key| str_field(value, key))
            .any(|text| text.to_ascii_lowercase().contains("atmos")),
    })
}

/// Jellyfin says `VideoRangeType`; Emby says `ExtendedVideoType`.
fn parse_hdr(value: &Value) -> Option<HdrKind> {
    let named = str_field(value, "VideoRangeType")
        .into_iter()
        .chain(str_field(value, "ExtendedVideoType"))
        .find_map(|raw| {
            let raw = raw.to_ascii_lowercase();
            if raw.starts_with("dovi") || raw == "dolbyvision" {
                Some(HdrKind::DolbyVision)
            } else {
                match raw.as_str() {
                    "hdr10plus" => Some(HdrKind::Hdr10Plus),
                    "hdr10" => Some(HdrKind::Hdr10),
                    "hlg" | "hyperloggamma" => Some(HdrKind::Hlg),
                    _ => None,
                }
            }
        });
    named.or_else(|| {
        str_field(value, "VideoRange")
            .filter(|range| range.eq_ignore_ascii_case("HDR"))
            .map(|_| HdrKind::Hdr10)
    })
}

/// Emby spells profile 8.1 as `DoviProfile81`.
fn parse_dolby_vision_profile(value: &Value) -> Option<u8> {
    if let Some(profile) = u64_field(value, "DvProfile") {
        return u8::try_from(profile).ok();
    }
    let sub_type = str_field(value, "ExtendedVideoSubType")?;
    let digits = sub_type.strip_prefix("DoviProfile")?;
    digits
        .chars()
        .next()?
        .to_digit(10)
        .and_then(|digit| u8::try_from(digit).ok())
}

/// `ProviderIds` keys differ in case between servers and plugins.
fn provider_id(value: &Value, name: &str) -> Option<String> {
    let Some(Value::Object(ids)) = field(value, "ProviderIds") else {
        return None;
    };
    ids.iter()
        .find(|(key, _)| key.eq_ignore_ascii_case(name))
        .and_then(|(_, id)| non_empty_string(Some(id)))
}

fn parse_people(value: &Value) -> Vec<ItemPerson> {
    array_field(value, "People")
        .iter()
        .filter_map(|person| {
            Some(ItemPerson {
                name: str_field(person, "Name").filter(|name| !name.is_empty())?,
                role: str_field(person, "Role").filter(|role| !role.is_empty()),
                kind: str_field(person, "Type").unwrap_or_default(),
            })
        })
        .collect()
}

/// Reads the `2024-01-02T03:04:05.000Z` form both servers send, in UTC.
fn parse_date_time(raw: &str) -> Option<i64> {
    let number = |from: usize, to: usize| raw.get(from..to)?.parse::<i64>().ok();
    let (year, month, day) = (number(0, 4)?, number(5, 7)?, number(8, 10)?);
    let seconds = number(11, 13)? * 3600 + number(14, 16)? * 60 + number(17, 19)?;
    // Days since 1970 of a proleptic Gregorian date.
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let of_era = year - era * 400;
    let of_year = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    let days = era * 146_097 + of_era * 365 + of_era / 4 - of_era / 100 + of_year - 719_468;
    Some(days * 86_400 + seconds)
}

fn parse_version(
    value: &Value,
    fallback_id: &str,
    fallback_container: Option<&str>,
    fallback_duration_ms: u64,
) -> Option<MediaVersion> {
    value.as_object()?;
    let id = match str_field(value, "Id") {
        Some(value) => value,
        None => fallback_id.to_string(),
    };
    let container = str_field(value, "Container").or_else(|| fallback_container.map(str::to_owned));
    let size_bytes = u64_field(value, "Size");
    let duration_ms = match i64_field(value, "RunTimeTicks").map(ticks_to_ms) {
        Some(value) => value,
        None => fallback_duration_ms,
    };
    let bitrate_bps = u64_field(value, "Bitrate").and_then(|n| u32::try_from(n).ok());
    let tracks = array_field(value, "MediaStreams")
        .iter()
        .filter_map(|stream| parse_track(stream, &id))
        .collect();
    let disc = str_field(value, "VideoType")
        .is_some_and(|kind| !kind.eq_ignore_ascii_case("VideoFile"))
        || container.as_deref().is_some_and(|name| {
            ["iso", "bluray", "bdmv", "dvd"]
                .iter()
                .any(|disc| name.eq_ignore_ascii_case(disc))
        });
    // Only the last part is kept; the server's folders are nobody's business.
    let file_name = str_field(value, "Path").and_then(|path| {
        path.rsplit(['/', '\\'])
            .next()
            .filter(|name| !name.is_empty())
            .map(str::to_string)
    });

    Some(MediaVersion {
        file_name,
        disc,
        id,
        name: str_field(value, "Name"),
        container,
        size_bytes,
        duration_ms,
        bitrate_bps,
        tracks,
    })
}

fn parse_user_data(value: &Value) -> UserItemData {
    let Some(user_data) = field(value, "UserData") else {
        return UserItemData::default();
    };
    UserItemData {
        reported: bool_field(user_data, "Played").is_some(),
        played: bool_field(user_data, "Played").is_some_and(|flag| flag),
        playback_position_ms: match i64_field(user_data, "PlaybackPositionTicks") {
            Some(ticks) => ticks_to_ms(ticks),
            None => 0,
        },
        play_count: u64_field(user_data, "PlayCount").and_then(|n| u32::try_from(n).ok()),
        is_favorite: bool_field(user_data, "IsFavorite").is_some_and(|flag| flag),
        played_percentage: f64_field(user_data, "PlayedPercentage").map(|value| value as f32),
        unplayed_item_count: u64_field(user_data, "UnplayedItemCount")
            .and_then(|n| u32::try_from(n).ok()),
        last_played_at_epoch_sec: str_field(user_data, "LastPlayedDate")
            .and_then(|raw| parse_date_time(&raw)),
    }
}

fn parse_chapters(value: &Value) -> Vec<Chapter> {
    array_field(value, "Chapters")
        .iter()
        .filter_map(|chapter| {
            let start_ticks = i64_field(chapter, "StartPositionTicks")?;
            Some(Chapter {
                start_ms: ticks_to_ms(start_ticks),
                name: str_field(chapter, "Name"),
                image_tag: str_field(chapter, "ImageTag"),
            })
        })
        .collect()
}

fn parse_image_tags(value: &Value) -> BTreeMap<String, String> {
    let mut tags = BTreeMap::new();
    if let Some(Value::Object(map)) = field(value, "ImageTags") {
        for (key, entry) in map {
            if let Some(tag) = entry.as_str().filter(|text| !text.is_empty()) {
                tags.insert(key.clone(), tag.to_string());
            }
        }
    }
    tags
}

pub(crate) fn parse_item(value: &Value) -> Option<MediaItem> {
    value.as_object()?;
    let id = non_empty_string(field(value, "Id"))?;
    let name = str_field(value, "Name")?;
    let container = str_field(value, "Container");
    let duration_ms = match i64_field(value, "RunTimeTicks") {
        Some(ticks) => ticks_to_ms(ticks),
        None => 0,
    };
    let mut versions: Vec<MediaVersion> = array_field(value, "MediaSources")
        .iter()
        .filter_map(|source| parse_version(source, &id, None, duration_ms))
        .collect();
    if versions.is_empty() && !array_field(value, "MediaStreams").is_empty() {
        if let Some(version) = parse_version(value, &id, container.as_deref(), duration_ms) {
            versions.push(version);
        }
    }
    let mut chapters = parse_chapters(value);
    if chapters.is_empty() {
        for source in array_field(value, "MediaSources") {
            let source_chapters = parse_chapters(source);
            if !source_chapters.is_empty() {
                chapters = source_chapters;
                break;
            }
        }
    }
    let image_tags = parse_image_tags(value);
    let primary_image_tag = image_tags
        .get("Primary")
        .cloned()
        .or_else(|| str_field(value, "PrimaryImageTag"));
    let backdrop_image_tags = string_array_field(value, "BackdropImageTags");
    Some(MediaItem {
        id,
        name,
        original_title: str_field(value, "OriginalTitle"),
        kind: kind_from_str(str_field(value, "Type").as_deref()),
        overview: str_field(value, "Overview"),
        production_year: u64_field(value, "ProductionYear").and_then(|n| u16::try_from(n).ok()),
        index_number: u64_field(value, "IndexNumber").and_then(|n| u32::try_from(n).ok()),
        parent_index_number: u64_field(value, "ParentIndexNumber")
            .and_then(|n| u32::try_from(n).ok()),
        series_id: str_field(value, "SeriesId"),
        series_name: str_field(value, "SeriesName"),
        season_id: str_field(value, "SeasonId"),
        season_name: str_field(value, "SeasonName"),
        container,
        duration_ms,
        genres: string_array_field(value, "Genres"),
        primary_image_tag,
        backdrop_image_tags,
        series_primary_image_tag: str_field(value, "SeriesPrimaryImageTag"),
        user_data: parse_user_data(value),
        versions,
        chapters,
        image_tags,
        tmdb_id: provider_id(value, "Tmdb").and_then(|id| id.parse().ok()),
        imdb_id: provider_id(value, "Imdb"),
        tvdb_id: provider_id(value, "Tvdb"),
        rating: f64_field(value, "CommunityRating"),
        premiere_date: str_field(value, "PremiereDate")
            .and_then(|date| date.get(..10).map(str::to_string)),
        people: parse_people(value),
        index_number_end: u64_field(value, "IndexNumberEnd").and_then(|n| u32::try_from(n).ok()),
        is_virtual: str_field(value, "LocationType")
            .is_some_and(|location| location.eq_ignore_ascii_case("Virtual")),
    })
}

pub(crate) fn parse_page(value: &Value) -> Result<ItemPage, MediaServerError> {
    let object = value.as_object().ok_or(MediaServerError::InvalidResponse)?;
    let items_array: &[Value] = match object.get("Items") {
        Some(Value::Array(items)) => items.as_slice(),
        Some(Value::Null) | None => &[],
        Some(_) => &[],
    };
    let mut items = Vec::new();
    let mut skipped = 0u32;
    for entry in items_array {
        match parse_item(entry) {
            Some(item) => items.push(item),
            None => skipped = skipped.saturating_add(1),
        }
    }
    let total = object
        .get("TotalRecordCount")
        .and_then(number_as_u64)
        .and_then(|n| u32::try_from(n).ok());
    let start_index = object
        .get("StartIndex")
        .and_then(number_as_u64)
        .and_then(|n| u32::try_from(n).ok())
        .unwrap_or_default();
    Ok(ItemPage {
        items,
        total,
        start_index,
        skipped,
    })
}

pub(crate) fn parse_bare_items(value: &Value) -> Result<ItemPage, MediaServerError> {
    if let Some(array) = value.as_array() {
        let mut items = Vec::new();
        let mut skipped = 0u32;
        for entry in array {
            match parse_item(entry) {
                Some(item) => items.push(item),
                None => skipped = skipped.saturating_add(1),
            }
        }
        return Ok(ItemPage {
            items,
            total: None,
            start_index: 0,
            skipped,
        });
    }
    if value.is_object() {
        return parse_page(value);
    }
    Err(MediaServerError::InvalidResponse)
}

pub(crate) fn parse_libraries(value: &Value) -> Result<LibraryPage, MediaServerError> {
    let entries: &[Value] = if let Some(array) = value.as_array() {
        array.as_slice()
    } else if let Some(object) = value.as_object() {
        match object.get("Items") {
            Some(Value::Array(items)) => items.as_slice(),
            Some(Value::Null) | None => &[],
            Some(_) => &[],
        }
    } else {
        return Err(MediaServerError::InvalidResponse);
    };
    let mut libraries = Vec::new();
    let mut skipped = 0u32;
    for entry in entries {
        match parse_library(entry) {
            Some(library) => libraries.push(library),
            None => skipped = skipped.saturating_add(1),
        }
    }
    Ok(LibraryPage { libraries, skipped })
}

fn parse_library(value: &Value) -> Option<Library> {
    value.as_object()?;
    let id = non_empty_string(field(value, "Id"))?;
    let name = str_field(value, "Name")?;
    let image_tags = parse_image_tags(value);
    Some(Library {
        id,
        name,
        collection_type: collection_kind_from_str(str_field(value, "CollectionType").as_deref()),
        primary_image_tag: image_tags.get("Primary").cloned(),
    })
}

pub(crate) fn parse_public_info(value: &Value) -> Result<PublicInfoData, MediaServerError> {
    value.as_object().ok_or(MediaServerError::InvalidResponse)?;
    // Emby sends no product name. Jellyfin always does.
    let backend = match str_field(value, "ProductName") {
        Some(product) => {
            Backend::from_product_name(&product).ok_or(MediaServerError::Unsupported)?
        }
        None if str_field(value, "ServerName").is_some() => Backend::Emby,
        None => return Err(MediaServerError::InvalidResponse),
    };
    let server_id =
        non_empty_string(field(value, "Id")).ok_or(MediaServerError::InvalidResponse)?;
    let version = str_field(value, "Version").ok_or(MediaServerError::InvalidResponse)?;
    let name = str_field(value, "ServerName")
        .or_else(|| str_field(value, "ProductName"))
        .ok_or(MediaServerError::InvalidResponse)?;
    Ok(PublicInfoData {
        backend,
        name,
        version,
        server_id,
    })
}

pub(crate) fn parse_login(
    value: &Value,
    fallback_server_id: Option<&str>,
    fallback_username: &str,
    device_id: &str,
    base_url: &str,
) -> Result<LoginData, MediaServerError> {
    value.as_object().ok_or(MediaServerError::InvalidResponse)?;
    let token = str_field(value, "AccessToken").ok_or(MediaServerError::InvalidResponse)?;
    let user = field(value, "User").ok_or(MediaServerError::InvalidResponse)?;
    let user_id = non_empty_string(field(user, "Id")).ok_or(MediaServerError::InvalidResponse)?;
    let username = match str_field(user, "Name") {
        Some(value) => value,
        None => fallback_username.to_string(),
    };
    let server_id = str_field(value, "ServerId")
        .or_else(|| str_field(user, "ServerId"))
        .or_else(|| fallback_server_id.map(str::to_owned))
        .ok_or(MediaServerError::InvalidResponse)?;
    let video_transcoding_allowed = field(user, "Policy")
        .and_then(|policy| bool_field(policy, "EnableVideoPlaybackTranscoding"));
    Ok(LoginData {
        session: Session {
            server_id,
            user_id,
            username,
            token,
            device_id: device_id.to_string(),
            base_url: base_url.to_string(),
        },
        video_transcoding_allowed,
    })
}

pub(crate) fn parse_quick_connect(value: &Value) -> (String, String, bool) {
    let code = str_field(value, "Code").unwrap_or_default();
    let secret = str_field(value, "Secret").unwrap_or_default();
    let authenticated = bool_field(value, "Authenticated").is_some_and(|flag| flag);
    (code, secret, authenticated)
}

pub(crate) fn parse_playback_info(
    value: &Value,
    item_id: &str,
    backend: Backend,
) -> Result<ParsedPlaybackInfo, MediaServerError> {
    value.as_object().ok_or(MediaServerError::InvalidResponse)?;
    let mut sources = Vec::new();
    for source in array_field(value, "MediaSources") {
        if let Some(parsed) = parse_source(source, item_id, backend) {
            sources.push(parsed);
        }
    }
    Ok(ParsedPlaybackInfo {
        play_session_id: str_field(value, "PlaySessionId"),
        error_code: str_field(value, "ErrorCode"),
        sources,
    })
}

fn parse_source(value: &Value, fallback_item_id: &str, backend: Backend) -> Option<ParsedSource> {
    value.as_object()?;
    let version = parse_version(value, fallback_item_id, None, 0)?;
    let raw_size = version.size_bytes;
    let container = str_field(value, "Container").or_else(|| version.container.clone());
    Some(ParsedSource {
        transcoding_url: backend.transcoding_url(value),
        transcoding_container: str_field(value, "TranscodingContainer"),
        supports_direct_play: bool_field(value, "SupportsDirectPlay").is_none_or(|flag| flag),
        supports_direct_stream: bool_field(value, "SupportsDirectStream").is_none_or(|flag| flag),
        supports_transcoding: bool_field(value, "SupportsTranscoding").is_none_or(|flag| flag),
        default_audio_stream_index: i64_field(value, "DefaultAudioStreamIndex")
            .and_then(|n| i32::try_from(n).ok()),
        default_subtitle_stream_index: i64_field(value, "DefaultSubtitleStreamIndex")
            .and_then(|n| i32::try_from(n).ok()),
        chapters: parse_chapters(value),
        container,
        raw_size,
        version,
    })
}

pub(crate) fn parse_segments(value: &Value) -> (Option<TimeRange>, Option<TimeRange>) {
    let mut intro = None;
    let mut outro = None;
    for segment in array_field(value, "Items") {
        let segment_type = match str_field(segment, "Type") {
            Some(text) => text.to_ascii_lowercase(),
            None => String::new(),
        };
        let Some(start_ticks) = i64_field(segment, "StartTicks") else {
            continue;
        };
        let Some(end_ticks) = i64_field(segment, "EndTicks") else {
            continue;
        };
        let start_ms = ticks_to_ms(start_ticks);
        let end_ms = ticks_to_ms(end_ticks);
        if end_ms <= start_ms {
            continue;
        }
        let range = TimeRange { start_ms, end_ms };
        match segment_type.as_str() {
            "intro" if intro.is_none() => intro = Some(range),
            "outro" if outro.is_none() => outro = Some(range),
            _ => {}
        }
    }
    (intro, outro)
}

pub(crate) struct CurrentUserData {
    pub(crate) user_id: String,
    pub(crate) username: Option<String>,
    pub(crate) video_transcoding_allowed: Option<bool>,
}

pub(crate) fn parse_current_user(value: &Value) -> Result<CurrentUserData, MediaServerError> {
    value.as_object().ok_or(MediaServerError::InvalidResponse)?;
    let user_id = non_empty_string(field(value, "Id")).ok_or(MediaServerError::InvalidResponse)?;
    Ok(CurrentUserData {
        user_id,
        username: str_field(value, "Name"),
        video_transcoding_allowed: field(value, "Policy")
            .and_then(|policy| bool_field(policy, "EnableVideoPlaybackTranscoding")),
    })
}
