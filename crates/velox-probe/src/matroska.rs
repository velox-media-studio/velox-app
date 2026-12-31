use std::collections::{HashMap, HashSet, VecDeque};

use velox_model::library::TrackKind;
use velox_model::HdrFormat;

use crate::bitstream::{inspect_hevc_nals, length_prefixed_nals, parse_avcc, parse_hvcc, VideoSps};
use crate::codec::{
    analyze_audio, dv_profile_string, map_matroska_audio_codec, map_matroska_subtitle_codec,
    map_matroska_video_codec, parse_audio_specific_config, parse_flac_streaminfo_channels,
    parse_opus_head_channels, AudioInfo,
};
use crate::language::{language_is_chinese, language_is_english, normalize_language};
use crate::reader::Reader;
use crate::{Container, ProbeData, ProbeError, TrackInfo};

const ID_EBML: u32 = 0x1A45_DFA3;
const ID_DOCTYPE: u32 = 0x4282;
const ID_SEGMENT: u32 = 0x1853_8067;
const ID_SEEKHEAD: u32 = 0x114D_9B74;
const ID_SEEK: u32 = 0x4DBB;
const ID_SEEKID: u32 = 0x53AB;
const ID_SEEKPOSITION: u32 = 0x53AC;
const ID_INFO: u32 = 0x1549_A966;
const ID_TIMESTAMP_SCALE: u32 = 0x002A_D7B1;
const ID_DURATION: u32 = 0x4489;
const ID_TRACKS: u32 = 0x1654_AE6B;
const ID_TRACK_ENTRY: u32 = 0xAE;
const ID_TRACK_NUMBER: u32 = 0xD7;
const ID_TRACK_UID: u32 = 0x73C5;
const ID_TRACK_TYPE: u32 = 0x83;
const ID_FLAG_DEFAULT: u32 = 0x88;
const ID_FLAG_FORCED: u32 = 0x55AA;
const ID_NAME: u32 = 0x536E;
const ID_DEFAULT_DURATION: u32 = 0x23E383;
const ID_LANGUAGE: u32 = 0x22B59C;
const ID_LANGUAGE_BCP47: u32 = 0x22B59D;
const ID_CODEC_ID: u32 = 0x86;
const ID_CODEC_PRIVATE: u32 = 0x63A2;
const ID_VIDEO: u32 = 0xE0;
const ID_PIXEL_WIDTH: u32 = 0xB0;
const ID_PIXEL_HEIGHT: u32 = 0xBA;
const ID_CROP_BOTTOM: u32 = 0x54AA;
const ID_CROP_TOP: u32 = 0x54BB;
const ID_CROP_LEFT: u32 = 0x54CC;
const ID_CROP_RIGHT: u32 = 0x54DD;
const ID_COLOUR: u32 = 0x55B0;
const ID_TRANSFER: u32 = 0x55BA;
const ID_AUDIO: u32 = 0xE1;
const ID_CHANNELS: u32 = 0x9F;
const ID_BIT_DEPTH: u32 = 0x6264;
const ID_BLOCK_ADDITION_MAPPING: u32 = 0x41E4;
const ID_BLOCK_ADD_TYPE: u32 = 0x41E7;
const ID_BLOCK_ADD_EXTRA: u32 = 0x41ED;
const ID_CHAPTERS: u32 = 0x1043_A770;
const ID_EDITION_ENTRY: u32 = 0x45B9;
const ID_EDITION_FLAG_DEFAULT: u32 = 0x45DB;
const ID_CHAPTER_ATOM: u32 = 0xB6;
const ID_CHAPTER_TIME_START: u32 = 0x91;
const ID_CHAPTER_DISPLAY: u32 = 0x80;
const ID_CHAP_STRING: u32 = 0x85;
const ID_CHAP_LANGUAGE: u32 = 0x437C;
const ID_CHAP_LANGUAGE_BCP47: u32 = 0x437D;
const ID_TAGS: u32 = 0x1254_C367;
const ID_TAG: u32 = 0x7373;
const ID_TARGETS: u32 = 0x63C0;
const ID_TARGET_TRACK_UID: u32 = 0x63C5;
const ID_SIMPLE_TAG: u32 = 0x67C8;
const ID_TAG_NAME: u32 = 0x45A3;
const ID_TAG_STRING: u32 = 0x4487;
const ID_CUES: u32 = 0x1C53_BB6B;
const ID_CUE_POINT: u32 = 0xBB;
const ID_CUE_TIME: u32 = 0xB3;
const ID_CLUSTER: u32 = 0x1F43_B675;
const ID_SIMPLE_BLOCK: u32 = 0xA3;
const ID_BLOCK_GROUP: u32 = 0xA0;
const ID_BLOCK: u32 = 0xA1;

#[derive(Debug, Clone)]
struct Element {
    id: u32,
    size: Option<u64>,
    header_offset: u64,
    data_offset: u64,
    data_end: u64,
    next_offset: Option<u64>,
}

#[derive(Debug, Default, Clone)]
struct MkvTrack {
    /// Nanoseconds per frame.
    default_duration: Option<u64>,
    track_number: u64,
    track_uid: u64,
    track_type: u64,
    codec_id: String,
    codec_private: Vec<u8>,
    language_bcp47: Option<String>,
    language: Option<String>,
    name: Option<String>,
    is_default: bool,
    is_forced: bool,
    pixel_width: Option<u32>,
    pixel_height: Option<u32>,
    crop_left: u32,
    crop_right: u32,
    crop_top: u32,
    crop_bottom: u32,
    color_transfer: Option<u8>,
    audio_channels: Option<u32>,
    bit_depth: Option<u32>,
    dv_type: Option<u32>,
    dv_extra: Option<Vec<u8>>,
}

#[derive(Default)]
struct State {
    data: ProbeData,
    timestamp_scale: u64,
    raw_duration: Option<f64>,
    cue_duration_ms: Option<u64>,
    info_seen: bool,
    tracks_seen: bool,
    chapters_seen: bool,
    tags_durations: Vec<(Option<u64>, u64)>,
    seek_entries: Vec<(u32, u64)>,
    visited_top: HashSet<u64>,
    first_cluster: Option<Element>,
    cluster_tracks: Vec<(u64, usize)>,
    audio_targets: Vec<(usize, String)>,
    video_target: Option<(usize, String, usize)>,
    /// HEVC video tracks as (index, NAL length size).
    hevc_tracks: Vec<(usize, usize)>,
    frames: HashMap<usize, Vec<u8>>,
    mkv_tracks: Vec<MkvTrack>,
}

pub(crate) async fn probe(reader: &mut Reader<'_>) -> Result<(Container, ProbeData), ProbeError> {
    let head = reader.read_range(0, 12).await?;
    let doc_type = parse_ebml_header(reader, head.first().copied()).await?;
    let container = if doc_type.eq_ignore_ascii_case("webm") {
        Container::WebM
    } else {
        Container::Matroska
    };
    let mut state = State {
        timestamp_scale: 1_000_000,
        ..Default::default()
    };

    let file_len = reader.file_len();
    let seg_off = after_ebml_header(&head, reader, file_len).await?;
    let Some(seg) = read_element(reader, seg_off, file_len).await? else {
        state.data.partial = true;
        return Ok((container, state.data));
    };
    if seg.id != ID_SEGMENT {
        return Err(ProbeError::Malformed("missing Matroska Segment".into()));
    }
    let seg_start = seg.data_offset;
    let declared_seg_end = seg.size.and_then(|s| seg_start.checked_add(s));
    let seg_end = match declared_seg_end {
        Some(e) if e <= file_len => e,
        Some(_) => {
            state.data.partial = true;
            file_len
        }
        None => file_len,
    };

    // Sequential scan until the first Cluster; clusters are skipped by size
    // rather than read.
    let mut offset = seg_start;
    let mut guard = 0usize;
    while offset < seg_end && guard < 20_000 {
        guard += 1;
        let Some(elem) = read_element(reader, offset, seg_end).await? else {
            state.data.partial = true;
            break;
        };
        state.visited_top.insert(elem.header_offset);
        if elem.id == ID_CLUSTER {
            if state.first_cluster.is_none() {
                state.first_cluster = Some(elem.clone());
            }
            break;
        }
        process_top_element(reader, &elem, seg_start, &mut state, false).await?;
        match elem.next_offset {
            Some(next) if next > offset => offset = next,
            _ => {
                state.data.partial = true;
                break;
            }
        }
    }

    // Follow SeekHead pointers for metadata that has not been seen yet. This
    // also handles SeekHead entries that point at another SeekHead, with a
    // visited set and a hard cap so cycles cannot loop.
    let mut queue: VecDeque<(u32, u64)> = state.seek_entries.iter().copied().collect();
    let mut seek_guard = 0usize;
    let mut chapters_attempted = state.chapters_seen;
    let mut tags_attempted = false;
    let mut cues_attempted = false;
    while let Some((id, abs)) = queue.pop_front() {
        seek_guard += 1;
        if seek_guard > 64 {
            state.data.partial = true;
            break;
        }
        let need = match id {
            ID_INFO => !state.info_seen,
            ID_TRACKS => !state.tracks_seen,
            ID_CHAPTERS => !chapters_attempted,
            ID_TAGS => state.raw_duration.is_none() && !tags_attempted,
            ID_CUES => {
                state.raw_duration.is_none() && state.tags_durations.is_empty() && !cues_attempted
            }
            ID_SEEKHEAD => true,
            _ => false,
        };
        if !need {
            continue;
        }
        if abs < seg_start || abs >= seg_end || state.visited_top.contains(&abs) {
            continue;
        }
        state.visited_top.insert(abs);
        let Some(elem) = read_element(reader, abs, seg_end).await? else {
            state.data.partial = true;
            continue;
        };
        if elem.id != id {
            continue;
        }
        match id {
            ID_CHAPTERS => chapters_attempted = true,
            ID_TAGS => tags_attempted = true,
            ID_CUES => cues_attempted = true,
            _ => {}
        }
        let before_seek = state.seek_entries.len();
        process_top_element(reader, &elem, seg_start, &mut state, false).await?;
        // Newly discovered SeekHead entries from a chained SeekHead.
        while state.seek_entries.len() > before_seek && state.seek_entries.len() <= 128 {
            let entry = state.seek_entries[before_seek];
            state.seek_entries.remove(before_seek);
            queue.push_back(entry);
        }
        if state.seek_entries.len() > 128 {
            state.seek_entries.truncate(128);
        }
    }

    resolve_tracks(&mut state);
    compute_duration(&mut state);

    // Read the first Cluster only when codec details require packet headers.
    let need_cluster = !state.audio_targets.is_empty() || state.video_target.is_some();
    if need_cluster {
        if let Some(cluster) = state.first_cluster.clone() {
            parse_first_cluster(reader, &cluster, &mut state).await?;
            apply_frame_analysis(&mut state);
        } else {
            state.data.partial = true;
        }
    }

    peek_hdr10_plus(reader, &mut state);

    if !state.tracks_seen && state.data.tracks.is_empty() {
        state.data.partial = true;
    }
    Ok((container, state.data))
}

async fn parse_ebml_header(
    reader: &mut Reader<'_>,
    first_byte: Option<u8>,
) -> Result<String, ProbeError> {
    if first_byte.is_none() {
        return Ok("matroska".into());
    }
    let Some(elem) = read_element(reader, 0, reader.file_len()).await? else {
        return Ok("matroska".into());
    };
    if elem.id != ID_EBML {
        return Err(ProbeError::Unsupported);
    }
    let end = elem.data_end.min(elem.data_offset.saturating_add(4096));
    let mut offset = elem.data_offset;
    let mut doc = "matroska".to_string();
    let mut guard = 0usize;
    while offset < end && guard < 64 {
        guard += 1;
        let Some(ch) = read_element(reader, offset, end).await? else {
            break;
        };
        if ch.id == ID_DOCTYPE {
            let body = read_body_capped(reader, &ch, 64).await?;
            let s = String::from_utf8_lossy(&body);
            let s = s.trim_matches('\0').trim();
            if !s.is_empty() {
                doc = s.to_string();
            }
        }
        match ch.next_offset {
            Some(n) if n > offset => offset = n,
            _ => break,
        }
    }
    Ok(doc)
}

async fn after_ebml_header(
    head: &[u8],
    reader: &mut Reader<'_>,
    file_len: u64,
) -> Result<u64, ProbeError> {
    let Some(elem) = read_element(reader, 0, file_len).await? else {
        return Err(ProbeError::Malformed("truncated EBML header".into()));
    };
    let _ = head;
    match elem.next_offset {
        Some(n) => Ok(n),
        None => Ok(elem.data_end),
    }
}

async fn read_element(
    reader: &mut Reader<'_>,
    offset: u64,
    parent_end: u64,
) -> Result<Option<Element>, ProbeError> {
    let file_len = reader.file_len();
    let limit = parent_end.min(file_len);
    if offset >= limit {
        return Ok(None);
    }
    let want = (limit - offset).min(12) as usize;
    let buf = reader.read_range(offset, want).await?;
    if buf.is_empty() {
        return Ok(None);
    }
    let (id, id_len) = match parse_ebml_id(&buf) {
        Some(v) => v,
        None => return Ok(None),
    };
    if id_len >= buf.len() {
        return Ok(None);
    }
    let (size, size_len) = match parse_ebml_size(&buf[id_len..]) {
        Some(v) => v,
        None => return Ok(None),
    };
    let header_len = (id_len + size_len) as u64;
    let data_offset = offset.saturating_add(header_len);
    if data_offset > limit {
        return Ok(None);
    }
    let declared_end = size.and_then(|s| data_offset.checked_add(s));
    let data_end = match declared_end {
        Some(e) => e.min(limit),
        None => limit,
    };
    let next_offset = match size {
        Some(s) => data_offset.checked_add(s).filter(|&n| n > offset),
        None => None,
    };
    Ok(Some(Element {
        id,
        size,
        header_offset: offset,
        data_offset,
        data_end,
        next_offset,
    }))
}

fn parse_ebml_id(buf: &[u8]) -> Option<(u32, usize)> {
    let first = *buf.first()?;
    if first == 0 {
        return None;
    }
    let zeros = first.leading_zeros() as usize;
    if zeros > 3 {
        return None;
    }
    let len = zeros + 1;
    if buf.len() < len {
        return None;
    }
    let mut v = 0u32;
    for &b in &buf[..len] {
        v = (v << 8) | b as u32;
    }
    Some((v, len))
}

fn parse_ebml_size(buf: &[u8]) -> Option<(Option<u64>, usize)> {
    let first = *buf.first()?;
    if first == 0 {
        return None;
    }
    let zeros = first.leading_zeros() as usize;
    if zeros > 7 {
        return None;
    }
    let len = zeros + 1;
    if buf.len() < len {
        return None;
    }
    let mask = if zeros >= 7 { 0 } else { 0xFFu8 >> (zeros + 1) };
    let mut v = (first & mask) as u64;
    for &b in &buf[1..len] {
        v = (v << 8) | b as u64;
    }
    let all_ones = if len == 8 {
        (1u64 << 56) - 1
    } else {
        (1u64 << (7 * len)) - 1
    };
    if v == all_ones {
        Some((None, len))
    } else {
        Some((Some(v), len))
    }
}

async fn read_body_capped(
    reader: &mut Reader<'_>,
    elem: &Element,
    cap: usize,
) -> Result<Vec<u8>, ProbeError> {
    let avail = elem.data_end.saturating_sub(elem.data_offset);
    let len = avail.min(cap as u64) as usize;
    if len == 0 {
        return Ok(Vec::new());
    }
    reader.read_range(elem.data_offset, len).await
}

fn be_uint(bytes: &[u8]) -> Option<u64> {
    if bytes.len() > 8 {
        return None;
    }
    let mut v = 0u64;
    for &b in bytes {
        v = (v << 8) | b as u64;
    }
    Some(v)
}

fn be_uint_u32(bytes: &[u8]) -> Option<u32> {
    if bytes.len() > 4 {
        return None;
    }
    let mut v = 0u32;
    for &b in bytes {
        v = (v << 8) | b as u32;
    }
    Some(v)
}

fn be_float(bytes: &[u8]) -> Option<f64> {
    match bytes.len() {
        4 => Some(f32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) as f64),
        8 => Some(f64::from_be_bytes([
            bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5], bytes[6], bytes[7],
        ])),
        _ => None,
    }
}

fn utf8_trim(bytes: &[u8]) -> Option<String> {
    let s = String::from_utf8_lossy(bytes);
    let s = s.trim_matches('\0').trim();
    if s.is_empty() {
        None
    } else {
        Some(s.to_string())
    }
}

async fn process_top_element(
    reader: &mut Reader<'_>,
    elem: &Element,
    seg_start: u64,
    state: &mut State,
    _seek_target: bool,
) -> Result<(), ProbeError> {
    match elem.id {
        ID_INFO => {
            state.info_seen = true;
            parse_info(reader, elem, state).await?;
        }
        ID_TRACKS => {
            state.tracks_seen = true;
            parse_tracks(reader, elem, state).await?;
        }
        ID_SEEKHEAD => {
            parse_seekhead(reader, elem, seg_start, state).await?;
        }
        ID_CHAPTERS => {
            state.chapters_seen = true;
            let chapters = parse_chapters(reader, elem).await?;
            if !chapters.is_empty() || state.data.chapters.is_empty() {
                state.data.chapters = chapters;
            }
        }
        ID_TAGS => {
            if state.raw_duration.is_none() {
                parse_tags(reader, elem, state).await?;
            }
        }
        ID_CUES => {
            if state.raw_duration.is_none() && state.tags_durations.is_empty() {
                parse_cues(reader, elem, state).await?;
            }
        }
        ID_CLUSTER if state.first_cluster.is_none() => {
            state.first_cluster = Some(elem.clone());
        }
        _ => {}
    }
    Ok(())
}

async fn parse_info(
    reader: &mut Reader<'_>,
    elem: &Element,
    state: &mut State,
) -> Result<(), ProbeError> {
    let mut offset = elem.data_offset;
    let mut guard = 0usize;
    while offset < elem.data_end && guard < 256 {
        guard += 1;
        let Some(ch) = read_element(reader, offset, elem.data_end).await? else {
            break;
        };
        match ch.id {
            ID_TIMESTAMP_SCALE => {
                let body = read_body_capped(reader, &ch, 8).await?;
                if let Some(v) = be_uint(&body) {
                    if v > 0 {
                        state.timestamp_scale = v;
                    }
                }
            }
            ID_DURATION => {
                let body = read_body_capped(reader, &ch, 8).await?;
                if let Some(v) = be_float(&body) {
                    if v.is_finite() && v > 0.0 {
                        state.raw_duration = Some(v);
                    }
                }
            }
            _ => {}
        }
        match ch.next_offset {
            Some(n) if n > offset => offset = n,
            _ => break,
        }
    }
    Ok(())
}

async fn parse_seekhead(
    reader: &mut Reader<'_>,
    elem: &Element,
    seg_start: u64,
    state: &mut State,
) -> Result<(), ProbeError> {
    let mut offset = elem.data_offset;
    let mut guard = 0usize;
    while offset < elem.data_end && guard < 256 {
        guard += 1;
        let Some(seek) = read_element(reader, offset, elem.data_end).await? else {
            break;
        };
        if seek.id == ID_SEEK {
            let mut inner = seek.data_offset;
            let mut id_val: Option<u32> = None;
            let mut pos_val: Option<u64> = None;
            let mut inner_guard = 0usize;
            while inner < seek.data_end && inner_guard < 16 {
                inner_guard += 1;
                let Some(ch) = read_element(reader, inner, seek.data_end).await? else {
                    break;
                };
                match ch.id {
                    ID_SEEKID => {
                        let body = read_body_capped(reader, &ch, 4).await?;
                        id_val = be_uint_u32(&body);
                    }
                    ID_SEEKPOSITION => {
                        let body = read_body_capped(reader, &ch, 8).await?;
                        pos_val = be_uint(&body);
                    }
                    _ => {}
                }
                match ch.next_offset {
                    Some(n) if n > inner => inner = n,
                    _ => break,
                }
            }
            if let (Some(id), Some(pos)) = (id_val, pos_val) {
                if matches!(
                    id,
                    ID_INFO | ID_TRACKS | ID_CHAPTERS | ID_TAGS | ID_CUES | ID_SEEKHEAD
                ) {
                    if let Some(abs) = seg_start.checked_add(pos) {
                        if state.seek_entries.len() < 128
                            && !state
                                .seek_entries
                                .iter()
                                .any(|(i, p)| *i == id && *p == abs)
                        {
                            state.seek_entries.push((id, abs));
                        }
                    }
                }
            }
        }
        match seek.next_offset {
            Some(n) if n > offset => offset = n,
            _ => break,
        }
    }
    Ok(())
}

async fn parse_tracks(
    reader: &mut Reader<'_>,
    elem: &Element,
    state: &mut State,
) -> Result<(), ProbeError> {
    let mut offset = elem.data_offset;
    let mut guard = 0usize;
    while offset < elem.data_end && guard < 1024 {
        guard += 1;
        let Some(entry) = read_element(reader, offset, elem.data_end).await? else {
            break;
        };
        if entry.id == ID_TRACK_ENTRY {
            if let Some(t) = parse_track_entry(reader, &entry).await? {
                state.mkv_tracks.push(t);
            }
        }
        match entry.next_offset {
            Some(n) if n > offset => offset = n,
            _ => break,
        }
    }
    Ok(())
}

async fn parse_track_entry(
    reader: &mut Reader<'_>,
    entry: &Element,
) -> Result<Option<MkvTrack>, ProbeError> {
    let mut t = MkvTrack {
        is_default: true,
        ..Default::default()
    };
    let mut offset = entry.data_offset;
    let mut guard = 0usize;
    while offset < entry.data_end && guard < 512 {
        guard += 1;
        let Some(ch) = read_element(reader, offset, entry.data_end).await? else {
            break;
        };
        match ch.id {
            ID_TRACK_NUMBER => {
                let b = read_body_capped(reader, &ch, 8).await?;
                if let Some(v) = be_uint(&b) {
                    t.track_number = v;
                }
            }
            ID_TRACK_UID => {
                let b = read_body_capped(reader, &ch, 8).await?;
                if let Some(v) = be_uint(&b) {
                    t.track_uid = v;
                }
            }
            ID_TRACK_TYPE => {
                let b = read_body_capped(reader, &ch, 8).await?;
                if let Some(v) = be_uint(&b) {
                    t.track_type = v;
                }
            }
            ID_FLAG_DEFAULT => {
                let b = read_body_capped(reader, &ch, 8).await?;
                if let Some(v) = be_uint(&b) {
                    t.is_default = v != 0;
                }
            }
            ID_FLAG_FORCED => {
                let b = read_body_capped(reader, &ch, 8).await?;
                if let Some(v) = be_uint(&b) {
                    t.is_forced = v != 0;
                }
            }
            ID_NAME => {
                let b = read_body_capped(reader, &ch, 1024).await?;
                t.name = utf8_trim(&b);
            }
            ID_DEFAULT_DURATION => {
                let b = read_body_capped(reader, &ch, 8).await?;
                t.default_duration = be_uint(&b).filter(|ns| *ns > 0);
            }
            ID_LANGUAGE => {
                let b = read_body_capped(reader, &ch, 64).await?;
                t.language = utf8_trim(&b);
            }
            ID_LANGUAGE_BCP47 => {
                let b = read_body_capped(reader, &ch, 128).await?;
                t.language_bcp47 = utf8_trim(&b);
            }
            ID_CODEC_ID => {
                let b = read_body_capped(reader, &ch, 128).await?;
                if let Some(s) = utf8_trim(&b) {
                    t.codec_id = s;
                }
            }
            ID_CODEC_PRIVATE => {
                let b = read_body_capped(reader, &ch, 256 * 1024).await?;
                t.codec_private = b;
            }
            ID_VIDEO => {
                parse_video_master(reader, &ch, &mut t).await?;
            }
            ID_AUDIO => {
                parse_audio_master(reader, &ch, &mut t).await?;
            }
            ID_BLOCK_ADDITION_MAPPING => {
                parse_block_addition_mapping(reader, &ch, &mut t).await?;
            }
            _ => {}
        }
        match ch.next_offset {
            Some(n) if n > offset => offset = n,
            _ => break,
        }
    }
    if t.track_number == 0 {
        return Ok(None);
    }
    Ok(Some(t))
}

async fn parse_video_master(
    reader: &mut Reader<'_>,
    elem: &Element,
    t: &mut MkvTrack,
) -> Result<(), ProbeError> {
    let mut offset = elem.data_offset;
    let mut guard = 0usize;
    while offset < elem.data_end && guard < 256 {
        guard += 1;
        let Some(ch) = read_element(reader, offset, elem.data_end).await? else {
            break;
        };
        match ch.id {
            ID_PIXEL_WIDTH => {
                let b = read_body_capped(reader, &ch, 8).await?;
                t.pixel_width = be_uint(&b).and_then(|v| u32::try_from(v).ok());
            }
            ID_PIXEL_HEIGHT => {
                let b = read_body_capped(reader, &ch, 8).await?;
                t.pixel_height = be_uint(&b).and_then(|v| u32::try_from(v).ok());
            }
            ID_CROP_LEFT => {
                let b = read_body_capped(reader, &ch, 8).await?;
                t.crop_left = be_uint(&b).and_then(|v| u32::try_from(v).ok()).unwrap_or(0);
            }
            ID_CROP_RIGHT => {
                let b = read_body_capped(reader, &ch, 8).await?;
                t.crop_right = be_uint(&b).and_then(|v| u32::try_from(v).ok()).unwrap_or(0);
            }
            ID_CROP_TOP => {
                let b = read_body_capped(reader, &ch, 8).await?;
                t.crop_top = be_uint(&b).and_then(|v| u32::try_from(v).ok()).unwrap_or(0);
            }
            ID_CROP_BOTTOM => {
                let b = read_body_capped(reader, &ch, 8).await?;
                t.crop_bottom = be_uint(&b).and_then(|v| u32::try_from(v).ok()).unwrap_or(0);
            }
            ID_COLOUR => {
                let mut inner = ch.data_offset;
                let mut g = 0usize;
                while inner < ch.data_end && g < 64 {
                    g += 1;
                    let Some(c2) = read_element(reader, inner, ch.data_end).await? else {
                        break;
                    };
                    if c2.id == ID_TRANSFER {
                        let b = read_body_capped(reader, &c2, 8).await?;
                        t.color_transfer = be_uint(&b).and_then(|v| u8::try_from(v).ok());
                    }
                    match c2.next_offset {
                        Some(n) if n > inner => inner = n,
                        _ => break,
                    }
                }
            }
            _ => {}
        }
        match ch.next_offset {
            Some(n) if n > offset => offset = n,
            _ => break,
        }
    }
    Ok(())
}

async fn parse_audio_master(
    reader: &mut Reader<'_>,
    elem: &Element,
    t: &mut MkvTrack,
) -> Result<(), ProbeError> {
    let mut offset = elem.data_offset;
    let mut guard = 0usize;
    while offset < elem.data_end && guard < 128 {
        guard += 1;
        let Some(ch) = read_element(reader, offset, elem.data_end).await? else {
            break;
        };
        match ch.id {
            ID_CHANNELS => {
                let b = read_body_capped(reader, &ch, 8).await?;
                t.audio_channels = be_uint(&b).and_then(|v| u32::try_from(v).ok());
            }
            ID_BIT_DEPTH => {
                let b = read_body_capped(reader, &ch, 8).await?;
                t.bit_depth = be_uint(&b).and_then(|v| u32::try_from(v).ok());
            }
            _ => {}
        }
        match ch.next_offset {
            Some(n) if n > offset => offset = n,
            _ => break,
        }
    }
    Ok(())
}

async fn parse_block_addition_mapping(
    reader: &mut Reader<'_>,
    elem: &Element,
    t: &mut MkvTrack,
) -> Result<(), ProbeError> {
    let mut offset = elem.data_offset;
    let mut guard = 0usize;
    while offset < elem.data_end && guard < 64 {
        guard += 1;
        let Some(ch) = read_element(reader, offset, elem.data_end).await? else {
            break;
        };
        match ch.id {
            ID_BLOCK_ADD_TYPE => {
                let b = read_body_capped(reader, &ch, 4).await?;
                t.dv_type = be_uint_u32(&b);
            }
            ID_BLOCK_ADD_EXTRA => {
                let b = read_body_capped(reader, &ch, 64).await?;
                t.dv_extra = Some(b);
            }
            _ => {}
        }
        match ch.next_offset {
            Some(n) if n > offset => offset = n,
            _ => break,
        }
    }
    Ok(())
}

fn dv_type_is_dolby(kind: Option<u32>) -> bool {
    matches!(
        kind,
        Some(0x6476_6343) // dvcC
            | Some(0x6476_7643) // dvvC
            | Some(0x6476_6831) // dvh1
            | Some(0x6476_6865) // dvhe
    )
}

fn hdr_from_transfer(t: Option<u8>) -> Option<HdrFormat> {
    match t {
        Some(16) => Some(HdrFormat::Hdr10),
        Some(18) => Some(HdrFormat::Hlg),
        Some(1 | 4 | 5 | 6 | 7 | 11 | 12 | 13 | 14 | 15) => Some(HdrFormat::Sdr),
        _ => None,
    }
}

fn resolve_tracks(state: &mut State) {
    let mut accepted: Vec<(MkvTrack, TrackInfo, bool)> = Vec::new();
    for m in state.mkv_tracks.clone() {
        let kind = match m.track_type {
            1 => TrackKind::Video,
            2 => TrackKind::Audio,
            17 => TrackKind::Subtitle,
            _ => continue,
        };
        let mut info = TrackInfo::new(kind);
        info.language = m
            .language_bcp47
            .as_deref()
            .and_then(normalize_language)
            .or_else(|| m.language.as_deref().and_then(normalize_language));
        info.title = m
            .name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| s.to_string());
        info.is_default = m.is_default;
        info.is_forced = m.is_forced;
        let mut needs_video = false;
        match kind {
            TrackKind::Video => {
                let codec = map_matroska_video_codec(&m.codec_id, Some(&m.codec_private));
                info.codec = Some(codec.clone());
                let sps: Option<VideoSps> = match codec.as_str() {
                    "hevc" => parse_hvcc(&m.codec_private),
                    "h264" => parse_avcc(&m.codec_private),
                    _ => None,
                };
                if let Some(s) = sps.as_ref() {
                    if info.profile.is_none() {
                        info.profile = s.profile.clone();
                    }
                    if info.hdr.is_none() {
                        info.hdr = hdr_from_transfer(s.transfer);
                    }
                }
                let mut w = m.pixel_width.or_else(|| sps.as_ref().and_then(|s| s.width));
                let mut h = m
                    .pixel_height
                    .or_else(|| sps.as_ref().and_then(|s| s.height));
                if let (Some(w0), Some(h0)) = (w, h) {
                    let cw = w0.saturating_sub(m.crop_left).saturating_sub(m.crop_right);
                    let ch = h0.saturating_sub(m.crop_top).saturating_sub(m.crop_bottom);
                    if cw > 0 && ch > 0 {
                        w = Some(cw);
                        h = Some(ch);
                    }
                }
                info.width = w;
                info.height = h;
                info.frame_rate_milli = m
                    .default_duration
                    .and_then(|ns| u32::try_from((1_000_000_000_000 + ns / 2) / ns).ok());
                if info.hdr.is_none() {
                    info.hdr = hdr_from_transfer(
                        m.color_transfer
                            .or_else(|| sps.as_ref().and_then(|s| s.transfer)),
                    );
                }
                if dv_type_is_dolby(m.dv_type) {
                    info.hdr = Some(HdrFormat::DolbyVision);
                    if let Some(extra) = m.dv_extra.as_deref() {
                        if let Some((profile, compat)) = crate::codec::map_mp4_dv_config(extra) {
                            info.profile = Some(dv_profile_string(profile, compat));
                        }
                    }
                    if info.profile.is_none() {
                        info.profile = Some("Dolby Vision".into());
                    }
                } else if codec == "hevc" {
                    needs_video = true;
                }
                if codec == "mjpeg" {
                    let lower = info.title.as_deref().unwrap_or("").to_ascii_lowercase();
                    if lower.contains("cover")
                        || lower.contains("poster")
                        || lower.contains("thumb")
                    {
                        info.is_cover = true;
                    }
                }
            }
            TrackKind::Audio => {
                let codec = map_matroska_audio_codec(&m.codec_id, m.bit_depth);
                info.codec = Some(codec.clone());
                info.channels = m.audio_channels.or_else(|| match codec.as_str() {
                    "aac" => parse_audio_specific_config(&m.codec_private),
                    "flac" => parse_flac_streaminfo_channels(&m.codec_private),
                    "opus" => parse_opus_head_channels(&m.codec_private),
                    _ => None,
                });
            }
            TrackKind::Subtitle => {
                info.codec = Some(map_matroska_subtitle_codec(&m.codec_id));
            }
        }
        accepted.push((m, info, needs_video));
    }

    let video_count = accepted
        .iter()
        .filter(|(_, info, _)| info.kind == TrackKind::Video)
        .count();
    if video_count > 1 {
        for (_, info, _) in accepted.iter_mut() {
            if info.kind == TrackKind::Video && info.codec.as_deref() == Some("mjpeg") {
                info.is_cover = true;
            }
        }
    }

    state.cluster_tracks.clear();
    state.audio_targets.clear();
    state.video_target = None;
    for (idx, (m, info, need_video)) in accepted.into_iter().enumerate() {
        if info.kind == TrackKind::Video && need_video && state.video_target.is_none() {
            state.video_target = Some((idx, info.codec.clone().unwrap_or_default(), 0));
        }
        if info.kind == TrackKind::Audio
            && matches!(info.codec.as_deref(), Some("truehd" | "eac3" | "dts"))
        {
            state
                .audio_targets
                .push((idx, info.codec.clone().unwrap_or_default()));
        }
        state.cluster_tracks.push((m.track_number, idx));
        if info.kind == TrackKind::Video && info.codec.as_deref() == Some("hevc") {
            let length_size = m.codec_private.get(21).map_or(4, |b| (b & 3) as usize + 1);
            state.hevc_tracks.push((idx, length_size));
        }
        state.data.tracks.push(info);
    }
    // Store hevc length size for video frame parsing from CodecPrivate.
    if let Some((vidx, _, ls)) = state.video_target.as_mut() {
        // Find the matching MkvTrack by track number stored in cluster mapping.
        if let Some(tn) = state
            .cluster_tracks
            .iter()
            .find(|(_, i)| *i == *vidx)
            .map(|(tn, _)| *tn)
        {
            if let Some(m) = state.mkv_tracks.iter().find(|m| m.track_number == tn) {
                if m.codec_private.len() >= 22 && m.codec_private[0] == 1 {
                    *ls = (m.codec_private[21] & 3) as usize + 1;
                } else {
                    *ls = 4;
                }
            }
        }
    }
}

fn compute_duration(state: &mut State) {
    if let Some(raw) = state.raw_duration {
        let ms = raw * state.timestamp_scale as f64 / 1_000_000.0;
        if ms.is_finite() && ms >= 0.0 && ms < u64::MAX as f64 {
            state.data.duration_ms = Some(ms.round() as u64);
            return;
        }
    }
    if !state.tags_durations.is_empty() {
        // Prefer the primary video track's DURATION tag if associated, else max.
        let video_uid = state
            .data
            .tracks
            .iter()
            .position(|t| t.kind == TrackKind::Video && !t.is_cover)
            .and_then(|idx| {
                state
                    .cluster_tracks
                    .iter()
                    .find(|(_, i)| *i == idx)
                    .and_then(|(tn, _)| {
                        state
                            .mkv_tracks
                            .iter()
                            .find(|m| m.track_number == *tn)
                            .map(|m| m.track_uid)
                    })
            });
        let chosen = video_uid
            .and_then(|uid| {
                state
                    .tags_durations
                    .iter()
                    .find(|(u, _)| *u == Some(uid))
                    .map(|(_, ms)| *ms)
            })
            .or_else(|| state.tags_durations.iter().map(|(_, ms)| *ms).max());
        if let Some(ms) = chosen {
            state.data.duration_ms = Some(ms);
        }
    }
    if state.data.duration_ms.is_none() {
        state.data.duration_ms = state.cue_duration_ms;
    }
}

async fn parse_tags(
    reader: &mut Reader<'_>,
    elem: &Element,
    state: &mut State,
) -> Result<(), ProbeError> {
    let mut offset = elem.data_offset;
    let mut guard = 0usize;
    while offset < elem.data_end && guard < 512 {
        guard += 1;
        let Some(tag) = read_element(reader, offset, elem.data_end).await? else {
            break;
        };
        if tag.id == ID_TAG {
            let mut target_uid: Option<u64> = None;
            let mut durations: Vec<u64> = Vec::new();
            let mut inner = tag.data_offset;
            let mut g = 0usize;
            while inner < tag.data_end && g < 256 {
                g += 1;
                let Some(ch) = read_element(reader, inner, tag.data_end).await? else {
                    break;
                };
                match ch.id {
                    ID_TARGETS => {
                        let mut t_off = ch.data_offset;
                        let mut tg = 0usize;
                        while t_off < ch.data_end && tg < 32 {
                            tg += 1;
                            let Some(tc) = read_element(reader, t_off, ch.data_end).await? else {
                                break;
                            };
                            if tc.id == ID_TARGET_TRACK_UID {
                                let b = read_body_capped(reader, &tc, 8).await?;
                                target_uid = be_uint(&b);
                            }
                            match tc.next_offset {
                                Some(n) if n > t_off => t_off = n,
                                _ => break,
                            }
                        }
                    }
                    ID_SIMPLE_TAG => {
                        let mut s_off = ch.data_offset;
                        let mut sg = 0usize;
                        let mut name: Option<String> = None;
                        let mut value: Option<String> = None;
                        while s_off < ch.data_end && sg < 32 {
                            sg += 1;
                            let Some(sc) = read_element(reader, s_off, ch.data_end).await? else {
                                break;
                            };
                            match sc.id {
                                ID_TAG_NAME => {
                                    let b = read_body_capped(reader, &sc, 128).await?;
                                    name = utf8_trim(&b);
                                }
                                ID_TAG_STRING => {
                                    let b = read_body_capped(reader, &sc, 128).await?;
                                    value = utf8_trim(&b);
                                }
                                _ => {}
                            }
                            match sc.next_offset {
                                Some(n) if n > s_off => s_off = n,
                                _ => break,
                            }
                        }
                        if let (Some(n), Some(v)) = (name, value) {
                            if n.eq_ignore_ascii_case("DURATION") {
                                if let Some(ms) = parse_mkv_duration_string(&v) {
                                    durations.push(ms);
                                }
                            }
                        }
                    }
                    _ => {}
                }
                match ch.next_offset {
                    Some(n) if n > inner => inner = n,
                    _ => break,
                }
            }
            for ms in durations {
                if state.tags_durations.len() < 256 {
                    state.tags_durations.push((target_uid, ms));
                }
            }
        }
        match tag.next_offset {
            Some(n) if n > offset => offset = n,
            _ => break,
        }
    }
    Ok(())
}

fn parse_mkv_duration_string(s: &str) -> Option<u64> {
    let parts: Vec<&str> = s.trim().split(':').collect();
    if parts.len() != 3 {
        return None;
    }
    let hours: u128 = parts[0].parse().ok()?;
    let minutes: u128 = parts[1].parse().ok()?;
    let (sec_str, frac_str) = match parts[2].split_once('.') {
        Some((a, b)) => (a, Some(b)),
        None => (parts[2], None),
    };
    let seconds: u128 = sec_str.parse().ok()?;
    let mut frac_ns: u128 = 0;
    if let Some(frac) = frac_str {
        let digits: String = frac.chars().take(9).collect();
        if !digits.chars().all(|c| c.is_ascii_digit()) {
            return None;
        }
        let mut val: u128 = digits.parse().ok()?;
        for _ in digits.len()..9 {
            val *= 10;
        }
        frac_ns = val;
    }
    let total_ns = hours
        .checked_mul(3600)?
        .checked_add(minutes.checked_mul(60)?)?
        .checked_add(seconds)?
        .checked_mul(1_000_000_000)?
        .checked_add(frac_ns)?;
    u64::try_from(total_ns / 1_000_000).ok()
}

async fn parse_cues(
    reader: &mut Reader<'_>,
    elem: &Element,
    state: &mut State,
) -> Result<(), ProbeError> {
    let mut offset = elem.data_offset;
    let mut guard = 0usize;
    let mut max_time = 0u64;
    while offset < elem.data_end && guard < 4096 {
        guard += 1;
        let Some(cue) = read_element(reader, offset, elem.data_end).await? else {
            break;
        };
        if cue.id == ID_CUE_POINT {
            let mut inner = cue.data_offset;
            let mut g = 0usize;
            while inner < cue.data_end && g < 16 {
                g += 1;
                let Some(ch) = read_element(reader, inner, cue.data_end).await? else {
                    break;
                };
                if ch.id == ID_CUE_TIME {
                    let b = read_body_capped(reader, &ch, 8).await?;
                    if let Some(v) = be_uint(&b) {
                        max_time = max_time.max(v);
                    }
                }
                match ch.next_offset {
                    Some(n) if n > inner => inner = n,
                    _ => break,
                }
            }
        }
        match cue.next_offset {
            Some(n) if n > offset => offset = n,
            _ => break,
        }
    }
    if max_time > 0 {
        let ms = (max_time as u128).saturating_mul(state.timestamp_scale as u128) / 1_000_000;
        state.cue_duration_ms = u64::try_from(ms).ok();
    }
    Ok(())
}

struct DisplayEntry {
    rank: u8,
    text: String,
}

async fn parse_chapters(
    reader: &mut Reader<'_>,
    elem: &Element,
) -> Result<Vec<crate::Chapter>, ProbeError> {
    struct Edition {
        is_default: bool,
        chapters: Vec<crate::Chapter>,
    }
    let mut editions: Vec<Edition> = Vec::new();
    let mut offset = elem.data_offset;
    let mut guard = 0usize;
    while offset < elem.data_end && guard < 256 {
        guard += 1;
        let Some(ch) = read_element(reader, offset, elem.data_end).await? else {
            break;
        };
        if ch.id == ID_EDITION_ENTRY {
            let mut edition = Edition {
                is_default: false,
                chapters: Vec::new(),
            };
            let mut inner = ch.data_offset;
            let mut g = 0usize;
            while inner < ch.data_end && g < 256 {
                g += 1;
                let Some(ec) = read_element(reader, inner, ch.data_end).await? else {
                    break;
                };
                match ec.id {
                    ID_EDITION_FLAG_DEFAULT => {
                        let b = read_body_capped(reader, &ec, 8).await?;
                        edition.is_default = be_uint(&b).unwrap_or(0) != 0;
                    }
                    ID_CHAPTER_ATOM => {
                        parse_chapter_atom(reader, &ec, 0, &mut edition.chapters).await?;
                    }
                    _ => {}
                }
                match ec.next_offset {
                    Some(n) if n > inner => inner = n,
                    _ => break,
                }
            }
            editions.push(edition);
        }
        match ch.next_offset {
            Some(n) if n > offset => offset = n,
            _ => break,
        }
    }
    if editions.is_empty() {
        return Ok(Vec::new());
    }
    let idx = editions.iter().position(|e| e.is_default).unwrap_or(0);
    Ok(editions.swap_remove(idx).chapters)
}

async fn parse_chapter_atom(
    reader: &mut Reader<'_>,
    atom: &Element,
    depth: usize,
    out: &mut Vec<crate::Chapter>,
) -> Result<(), ProbeError> {
    if depth > 16 {
        return Ok(());
    }
    let mut time_start: Option<u64> = None;
    let mut displays: Vec<DisplayEntry> = Vec::new();
    let mut children: Vec<Element> = Vec::new();
    let mut offset = atom.data_offset;
    let mut guard = 0usize;
    while offset < atom.data_end && guard < 128 {
        guard += 1;
        let Some(ch) = read_element(reader, offset, atom.data_end).await? else {
            break;
        };
        match ch.id {
            ID_CHAPTER_TIME_START => {
                let b = read_body_capped(reader, &ch, 8).await?;
                time_start = be_uint(&b);
            }
            ID_CHAPTER_DISPLAY => {
                let mut d_off = ch.data_offset;
                let mut dg = 0usize;
                let mut text: Option<String> = None;
                let mut lang: Option<String> = None;
                while d_off < ch.data_end && dg < 32 {
                    dg += 1;
                    let Some(dc) = read_element(reader, d_off, ch.data_end).await? else {
                        break;
                    };
                    match dc.id {
                        ID_CHAP_STRING => {
                            let b = read_body_capped(reader, &dc, 1024).await?;
                            text = utf8_trim(&b);
                        }
                        ID_CHAP_LANGUAGE => {
                            let b = read_body_capped(reader, &dc, 64).await?;
                            lang = utf8_trim(&b);
                        }
                        ID_CHAP_LANGUAGE_BCP47 => {
                            let b = read_body_capped(reader, &dc, 128).await?;
                            if let Some(s) = utf8_trim(&b) {
                                lang = Some(s);
                            }
                        }
                        _ => {}
                    }
                    match dc.next_offset {
                        Some(n) if n > d_off => d_off = n,
                        _ => break,
                    }
                }
                if let Some(text) = text {
                    let norm = lang.as_deref().and_then(normalize_language);
                    let rank = if language_is_chinese(norm.as_deref()) {
                        0
                    } else if language_is_english(norm.as_deref()) || lang.is_none() {
                        1
                    } else {
                        2
                    };
                    displays.push(DisplayEntry { rank, text });
                }
            }
            ID_CHAPTER_ATOM => children.push(ch.clone()),
            _ => {}
        }
        match ch.next_offset {
            Some(n) if n > offset => offset = n,
            _ => break,
        }
    }
    if let Some(ns) = time_start {
        let title = displays
            .into_iter()
            .min_by_key(|d| d.rank)
            .map(|d| d.text)
            .filter(|s| !s.is_empty());
        out.push(crate::Chapter {
            start_ms: ns / 1_000_000,
            title,
        });
    }
    for child in children {
        Box::pin(parse_chapter_atom(reader, &child, depth + 1, out)).await?;
    }
    Ok(())
}

async fn parse_first_cluster(
    reader: &mut Reader<'_>,
    cluster: &Element,
    state: &mut State,
) -> Result<(), ProbeError> {
    let mut offset = cluster.data_offset;
    let mut guard = 0usize;
    while offset < cluster.data_end && guard < 4096 {
        guard += 1;
        if all_targets_found(state) {
            break;
        }
        let Some(ch) = read_element(reader, offset, cluster.data_end).await? else {
            break;
        };
        match ch.id {
            ID_SIMPLE_BLOCK => {
                read_block_at(reader, &ch, &ch, state).await?;
            }
            ID_BLOCK_GROUP => {
                let mut inner = ch.data_offset;
                let mut g = 0usize;
                while inner < ch.data_end && g < 32 {
                    g += 1;
                    let Some(bc) = read_element(reader, inner, ch.data_end).await? else {
                        break;
                    };
                    if bc.id == ID_BLOCK {
                        read_block_at(reader, &bc, &ch, state).await?;
                        break;
                    }
                    match bc.next_offset {
                        Some(n) if n > inner => inner = n,
                        _ => break,
                    }
                }
            }
            _ => {}
        }
        match ch.next_offset {
            Some(n) if n > offset => offset = n,
            _ => break,
        }
    }
    Ok(())
}

/// A Dolby Vision track can carry HDR10+ as well, which only its frames say.
/// Looks at the first frame when the bytes are already here, so that no file
/// costs another read.
fn peek_hdr10_plus(reader: &Reader<'_>, state: &mut State) {
    let Some(cluster) = state.first_cluster.as_ref() else {
        return;
    };
    for &(idx, length_size) in &state.hevc_tracks {
        let Some(track) = state.data.tracks.get_mut(idx) else {
            continue;
        };
        if track.hdr != Some(HdrFormat::DolbyVision) || track.has_hdr10_plus {
            continue;
        }
        let Some(&(number, _)) = state.cluster_tracks.iter().find(|(_, i)| *i == idx) else {
            continue;
        };
        let bytes = reader.cached(cluster.data_offset, 256 * 1024);
        if let Some(frame) = first_frame_of(&bytes, number) {
            let nals = length_prefixed_nals(frame, length_size);
            track.has_hdr10_plus = inspect_hevc_nals(&nals).hdr10plus;
        }
    }
}

/// The start of the first unlaced block of one track in a Cluster's body,
/// which may be cut off anywhere.
fn first_frame_of(mut bytes: &[u8], track_number: u64) -> Option<&[u8]> {
    for _ in 0..4096 {
        let id_len = bytes.first()?.leading_zeros() as usize + 1;
        if id_len > 4 {
            return None;
        }
        let id = bytes
            .get(..id_len)?
            .iter()
            .fold(0u32, |id, b| (id << 8) | u32::from(*b));
        let (size, size_len) = parse_ebml_size(bytes.get(id_len..)?)?;
        let body = bytes.get(id_len + size_len..)?;
        // A BlockGroup is entered, not skipped.
        if id == 0xA0 {
            bytes = body;
            continue;
        }
        let size = usize::try_from(size?).ok()?;
        if id == 0xA3 || id == 0xA1 {
            let block = &body[..size.min(body.len())];
            let (number, len) = parse_track_number(block)?;
            if number == track_number {
                return block.get(len + 3..);
            }
        }
        bytes = body.get(size..)?;
    }
    None
}

fn all_targets_found(state: &State) -> bool {
    let audio_done = state
        .audio_targets
        .iter()
        .all(|(idx, _)| state.frames.contains_key(idx));
    let video_done = match &state.video_target {
        Some((idx, _, _)) => state.frames.contains_key(idx),
        None => true,
    };
    audio_done && video_done
}

async fn read_block_at(
    reader: &mut Reader<'_>,
    block: &Element,
    _parent: &Element,
    state: &mut State,
) -> Result<(), ProbeError> {
    let Some(size) = block.size else {
        return Ok(());
    };
    if size < 4 {
        return Ok(());
    }
    let prefix = read_body_capped(reader, block, 64).await?;
    let Some((track_num, tn_len)) = parse_track_number(&prefix) else {
        return Ok(());
    };
    if tn_len + 3 > prefix.len() {
        return Ok(());
    }
    let flags = prefix[tn_len + 2];
    let header_len = tn_len + 3;
    if header_len as u64 >= size {
        return Ok(());
    }
    let payload_len = size - header_len as u64;
    let Some((idx, is_video)) = state
        .cluster_tracks
        .iter()
        .find(|(tn, _)| *tn == track_num)
        .map(|(_, i)| {
            (
                *i,
                state.data.tracks.get(*i).map(|t| t.kind) == Some(TrackKind::Video),
            )
        })
    else {
        return Ok(());
    };
    if state.frames.contains_key(&idx) {
        return Ok(());
    }
    let wanted = if is_video {
        state.video_target.as_ref().map(|(i, _, _)| *i) == Some(idx)
    } else {
        state.audio_targets.iter().any(|(i, _)| *i == idx)
    };
    if !wanted {
        return Ok(());
    }
    let cap = if is_video {
        16 * 1024usize
    } else {
        64 * 1024usize
    };
    let read_len = payload_len.min(cap as u64) as usize;
    if read_len == 0 {
        return Ok(());
    }
    let payload = reader
        .read_range(block.data_offset + header_len as u64, read_len)
        .await?;
    if payload.is_empty() {
        return Ok(());
    }
    let lacing = (flags & 0x06) >> 1;
    let frame = extract_first_laced_frame(&payload, lacing, payload_len);
    let frame = frame.to_vec();
    if !frame.is_empty() {
        state.frames.insert(idx, frame);
    }
    Ok(())
}

fn parse_track_number(buf: &[u8]) -> Option<(u64, usize)> {
    let first = *buf.first()?;
    if first == 0 {
        return None;
    }
    let zeros = first.leading_zeros() as usize;
    if zeros > 7 {
        return None;
    }
    let len = zeros + 1;
    if buf.len() < len {
        return None;
    }
    let mask = if zeros >= 7 { 0 } else { 0xFFu8 >> (zeros + 1) };
    let mut v = (first & mask) as u64;
    for &b in &buf[1..len] {
        v = (v << 8) | b as u64;
    }
    Some((v, len))
}

fn extract_first_laced_frame(payload: &[u8], lacing: u8, payload_len: u64) -> &[u8] {
    match lacing {
        0 => payload,
        2 => {
            // Fixed-size lacing: 1 byte frame count, all frames equal.
            if payload.is_empty() {
                return &[];
            }
            let frames = payload[0] as usize + 1;
            if frames == 0 {
                return &[];
            }
            let data = &payload[1..];
            let total = payload_len.saturating_sub(1) as usize;
            let each = if data.len() == total {
                total / frames
            } else {
                data.len() / frames
            };
            let len = each.min(data.len());
            &data[..len]
        }
        1 | 3 => {
            if payload.is_empty() {
                return &[];
            }
            let frames = payload[0] as usize + 1;
            if frames <= 1 {
                return &payload[1..];
            }
            if lacing == 1 {
                // Xiph lacing: sizes for frames 0..frames-1, then frame data.
                let mut pos = 1usize;
                for _ in 0..frames - 1 {
                    let mut size = 0usize;
                    loop {
                        if pos >= payload.len() {
                            return &[];
                        }
                        let b = payload[pos];
                        pos += 1;
                        size = size.saturating_add(b as usize);
                        if b != 255 {
                            break;
                        }
                    }
                    let _ = size;
                }
                if pos <= payload.len() {
                    // Recover first frame length by re-reading otherwise we
                    // only need first frame bound; lengths are not all known
                    // separately after the loop, so parse first length again.
                    let mut p = 1usize;
                    let mut first = 0usize;
                    loop {
                        if p >= payload.len() {
                            return &[];
                        }
                        let b = payload[p];
                        p += 1;
                        first = first.saturating_add(b as usize);
                        if b != 255 {
                            break;
                        }
                    }
                    let end = pos.saturating_add(first).min(payload.len());
                    if pos < end {
                        return &payload[pos..end];
                    }
                }
                &[]
            } else {
                // EBML lacing.
                let mut pos = 1usize;
                let (first_size, n) = match parse_ebml_size(&payload[pos..]) {
                    Some((Some(v), n)) => (v as usize, n),
                    _ => return &[],
                };
                pos += n;
                for _ in 1..frames - 1 {
                    let Some((Some(_v), n2)) = parse_ebml_size(&payload[pos..]) else {
                        return &[];
                    };
                    pos += n2;
                }
                let end = pos.saturating_add(first_size).min(payload.len());
                if pos < end {
                    return &payload[pos..end];
                }
                &[]
            }
        }
        _ => payload,
    }
}

fn apply_frame_analysis(state: &mut State) {
    for (idx, codec) in state.audio_targets.clone() {
        let Some(data) = state.frames.get(&idx) else {
            continue;
        };
        let Some(track) = state.data.tracks.get_mut(idx) else {
            continue;
        };
        let info: AudioInfo = analyze_audio(&codec, data, track.channels);
        if track.channels.is_none() {
            track.channels = info.channels;
        }
        if info.atmos {
            track.has_atmos = true;
            track.profile = Some("Atmos".into());
        } else if let Some(p) = info.profile {
            if !p.is_empty() {
                track.profile = Some(p);
            }
        }
    }
    for track in state.data.tracks.iter_mut() {
        if track.kind == TrackKind::Audio && track.channels.is_none() {
            // Matroska's Channel element defaults to 1 when absent.
            track.channels = Some(1);
        }
    }
    if let Some((idx, codec, length_size)) = state.video_target.clone() {
        if let Some(data) = state.frames.get(&idx) {
            if codec == "hevc" {
                let nals = length_prefixed_nals(data, length_size);
                let finfo = inspect_hevc_nals(&nals);
                if let Some(track) = state.data.tracks.get_mut(idx) {
                    if track.hdr != Some(HdrFormat::DolbyVision) && finfo.dv_nal62 {
                        track.hdr = Some(HdrFormat::DolbyVision);
                        track.profile = Some("Dolby Vision".into());
                    }
                    track.has_hdr10_plus |= finfo.hdr10plus;
                    if finfo.hdr10plus && track.hdr != Some(HdrFormat::DolbyVision) {
                        track.hdr = Some(HdrFormat::Hdr10Plus);
                    }
                    if let Some(sps) = finfo.sps {
                        if track.profile.is_none() {
                            track.profile = sps.profile;
                        }
                        if track.width.is_none() {
                            track.width = sps.width;
                        }
                        if track.height.is_none() {
                            track.height = sps.height;
                        }
                        if track.hdr.is_none() {
                            track.hdr = hdr_from_transfer(sps.transfer);
                        }
                    }
                }
            } else if codec == "h264" {
                let nals = length_prefixed_nals(data, 4);
                if let Some(sps) = crate::bitstream::inspect_h264_nals(&nals) {
                    if let Some(track) = state.data.tracks.get_mut(idx) {
                        if track.profile.is_none() {
                            track.profile = sps.profile;
                        }
                        if track.width.is_none() {
                            track.width = sps.width;
                        }
                        if track.height.is_none() {
                            track.height = sps.height;
                        }
                        if track.hdr.is_none() {
                            track.hdr = hdr_from_transfer(sps.transfer);
                        }
                    }
                }
            }
        }
    }
}
