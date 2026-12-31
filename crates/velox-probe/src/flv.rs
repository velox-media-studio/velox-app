//! FLV header and tag parsing (including onMetaData fallback to last tag time).

use velox_model::library::TrackKind;

use crate::bitstream::parse_avcc;
use crate::codec::parse_audio_specific_config;
use crate::reader::Reader;
use crate::{Container, ProbeData, ProbeError, TrackInfo};

const HEAD_SCAN_LIMIT: u64 = 512 * 1024;
const TAIL_WINDOW: u64 = 128 * 1024;
const TAIL_WINDOW_EXPANDED: u64 = 256 * 1024;

pub(crate) fn detect(head: &[u8]) -> bool {
    head.len() >= 9 && &head[0..3] == b"FLV" && head[3] == 1
}

#[derive(Default)]
struct Meta {
    duration: Option<f64>,
    width: Option<u32>,
    height: Option<u32>,
    video_codec_id: Option<u32>,
    audio_codec_id: Option<u32>,
    stereo: Option<bool>,
    language: Option<String>,
    frame_rate_milli: Option<u32>,
}

#[derive(Default, Clone)]
struct AudioTagInfo {
    codec: String,
    channels: Option<u32>,
}

#[derive(Default, Clone)]
struct VideoTagInfo {
    codec: String,
    width: Option<u32>,
    height: Option<u32>,
    profile: Option<String>,
}

pub(crate) async fn probe(reader: &mut Reader<'_>) -> Result<(Container, ProbeData), ProbeError> {
    let head = reader.read_range(0, 13).await?;
    if head.len() < 9 || !detect(&head) {
        return Err(ProbeError::Unsupported);
    }
    let data_offset = u32::from_be_bytes([head[5], head[6], head[7], head[8]]) as u64;
    if data_offset < 9 || data_offset > reader.file_len() {
        return Err(ProbeError::Malformed("invalid FLV data offset".into()));
    }
    let file_len = reader.file_len();
    let mut data = ProbeData::default();
    let first_after_offset = if data_offset + 4 <= file_len {
        // Standard FLV: DataOffset points at PreviousTagSize0.
        let probe = reader.read_range(data_offset, 4).await?;
        if probe.len() == 4 && u32::from_be_bytes([probe[0], probe[1], probe[2], probe[3]]) == 0 {
            data_offset + 4
        } else {
            data_offset
        }
    } else {
        data_offset
    };

    let mut meta_seen = false;
    let mut meta = Meta::default();
    let mut audio: Option<AudioTagInfo> = None;
    let mut video: Option<VideoTagInfo> = None;
    let mut first_order: Vec<TrackKind> = Vec::new();
    let mut offset = first_after_offset;
    let mut guard = 0usize;
    let flags = head[4];
    let want_audio = flags & 0x04 != 0;
    let want_video = flags & 0x01 != 0;
    let scan_end = (first_after_offset + HEAD_SCAN_LIMIT).min(file_len);

    while offset + 11 <= file_len && offset < scan_end && guard < 4096 {
        guard += 1;
        let hdr = reader.read_range(offset, 11).await?;
        if hdr.len() < 11 {
            data.partial = true;
            break;
        }
        let tag_type = hdr[0];
        let data_size = ((hdr[1] as u64) << 16) | ((hdr[2] as u64) << 8) | hdr[3] as u64;
        let payload_start = offset + 11;
        let Some(payload_end) = payload_start.checked_add(data_size) else {
            data.partial = true;
            break;
        };
        if payload_end > file_len {
            data.partial = true;
            break;
        }
        match tag_type {
            18 => {
                let want = data_size.min(64 * 1024) as usize;
                let payload = reader.read_range(payload_start, want).await?;
                parse_script_tag(&payload, &mut meta);
                meta_seen = true;
            }
            8 if audio.is_none() => {
                if !first_order.contains(&TrackKind::Audio) {
                    first_order.push(TrackKind::Audio);
                }
                let want = data_size.min(16 * 1024) as usize;
                let payload = reader.read_range(payload_start, want).await?;
                audio = parse_audio_tag(&payload);
            }
            9 if video.is_none() => {
                if !first_order.contains(&TrackKind::Video) {
                    first_order.push(TrackKind::Video);
                }
                let want = data_size.min(64 * 1024) as usize;
                let payload = reader.read_range(payload_start, want).await?;
                video = parse_video_tag(&payload);
            }
            _ => {}
        }
        let next = payload_end + 4;
        if next <= offset {
            break;
        }
        offset = next;
        let have_audio = audio.is_some() || !want_audio;
        let have_video = video.is_some() || !want_video;
        if have_audio && have_video && (meta_seen || guard >= 8) {
            break;
        }
    }

    if audio.is_none() {
        if let Some(cid) = meta.audio_codec_id {
            audio = Some(AudioTagInfo {
                codec: map_audio_codec(cid),
                channels: if meta.stereo == Some(true) {
                    Some(2)
                } else if meta.stereo == Some(false) {
                    Some(1)
                } else {
                    None
                },
            });
        }
    }
    if video.is_none() {
        if let Some(cid) = meta.video_codec_id {
            video = Some(VideoTagInfo {
                codec: map_video_codec(cid),
                width: meta.width,
                height: meta.height,
                profile: None,
            });
        }
    }

    // Build tracks in first media-tag appearance order.
    let mut kind_order = first_order;
    if kind_order.is_empty() {
        if video.is_some() {
            kind_order.push(TrackKind::Video);
        }
        if audio.is_some() {
            kind_order.push(TrackKind::Audio);
        }
    }
    for kind in kind_order {
        match kind {
            TrackKind::Audio => {
                if let Some(a) = audio.clone() {
                    let mut info = TrackInfo::new(TrackKind::Audio);
                    info.codec = Some(a.codec);
                    info.channels = a.channels.or_else(|| {
                        if meta.stereo == Some(true) {
                            Some(2)
                        } else if meta.stereo == Some(false) {
                            Some(1)
                        } else {
                            None
                        }
                    });
                    info.language = meta.language.clone();
                    data.tracks.push(info);
                }
            }
            TrackKind::Video => {
                if let Some(v) = video.clone() {
                    let mut info = TrackInfo::new(TrackKind::Video);
                    info.codec = Some(v.codec);
                    info.profile = v.profile;
                    info.width = v.width.or(meta.width);
                    info.height = v.height.or(meta.height);
                    info.frame_rate_milli = meta.frame_rate_milli;
                    data.tracks.push(info);
                }
            }
            TrackKind::Subtitle => {}
        }
    }

    // Duration: onMetaData duration (seconds) when positive, otherwise the
    // timestamp of the last media tag.
    let meta_ms = meta
        .duration
        .filter(|d| d.is_finite() && *d > 0.0)
        .map(|d| (d * 1000.0).round().max(0.0).min(u64::MAX as f64) as u64);
    let duration = match meta_ms {
        Some(ms) if ms > 0 => Some(ms),
        _ => last_media_timestamp(reader, first_after_offset, file_len).await?,
    };
    data.duration_ms = duration;
    Ok((Container::Flv, data))
}

async fn last_media_timestamp(
    reader: &mut Reader<'_>,
    first_tag: u64,
    file_len: u64,
) -> Result<Option<u64>, ProbeError> {
    if file_len <= first_tag + 4 {
        return Ok(None);
    }
    let mut window = TAIL_WINDOW;
    loop {
        let start = file_len.saturating_sub(window).max(first_tag);
        let len = file_len.saturating_sub(start) as usize;
        let buf = reader.read_range(start, len).await?;
        if buf.len() < 15 {
            return Ok(None);
        }
        let mut pos = file_len;
        let mut guard = 0usize;
        while guard < 512 {
            guard += 1;
            if pos < start + 15 || pos - 4 - start > buf.len() as u64 {
                break;
            }
            let prev_off = (pos - 4 - start) as usize;
            if prev_off + 4 > buf.len() {
                break;
            }
            let prev = u32::from_be_bytes([
                buf[prev_off],
                buf[prev_off + 1],
                buf[prev_off + 2],
                buf[prev_off + 3],
            ]) as u64;
            if prev < 11 || prev > file_len {
                break;
            }
            let Some(tag_start) = pos.checked_sub(4 + prev) else {
                break;
            };
            if tag_start < start {
                break;
            }
            let idx = (tag_start - start) as usize;
            if idx + 11 > buf.len() {
                break;
            }
            let tag_type = buf[idx];
            let data_size =
                ((buf[idx + 1] as u64) << 16) | ((buf[idx + 2] as u64) << 8) | buf[idx + 3] as u64;
            let ts = ((buf[idx + 4] as u64) << 16)
                | ((buf[idx + 5] as u64) << 8)
                | buf[idx + 6] as u64
                | ((buf[idx + 7] as u64) << 24);
            if prev != 11 + data_size {
                // Corrupt chain; try the tag header anyway only if it is a
                // media tag, otherwise stop.
                if tag_type != 8 && tag_type != 9 {
                    break;
                }
            }
            if tag_type == 8 || tag_type == 9 {
                return Ok(Some(ts));
            }
            pos = tag_start;
            if tag_start <= start + 4 {
                break;
            }
        }
        if window >= TAIL_WINDOW_EXPANDED || start == first_tag {
            return Ok(None);
        }
        window = TAIL_WINDOW_EXPANDED;
    }
}

fn parse_audio_tag(payload: &[u8]) -> Option<AudioTagInfo> {
    let first = *payload.first()?;
    let format = (first >> 4) & 0x0f;
    let sound_type = first & 0x01;
    let mut channels = Some(if sound_type == 1 { 2 } else { 1 });
    let mut codec = map_audio_codec(format as u32);
    if format == 10 && payload.len() >= 3 {
        let aac_type = payload[1];
        if aac_type == 0 {
            if let Some(ch) = parse_audio_specific_config(&payload[2..]) {
                channels = Some(ch);
            }
        }
        codec = "aac".into();
    }
    Some(AudioTagInfo { codec, channels })
}

fn parse_video_tag(payload: &[u8]) -> Option<VideoTagInfo> {
    let first = *payload.first()?;
    let codec_id = first & 0x0f;
    let mut info = VideoTagInfo {
        codec: map_video_codec(codec_id as u32),
        ..Default::default()
    };
    if codec_id == 7 && payload.len() >= 5 {
        let packet_type = payload[1];
        if packet_type == 0 && payload.len() > 5 {
            let avcc = &payload[5..];
            if let Some(sps) = parse_avcc(avcc) {
                info.width = sps.width;
                info.height = sps.height;
                info.profile = sps.profile;
            }
        }
    }
    Some(info)
}

fn parse_script_tag(payload: &[u8], meta: &mut Meta) {
    if payload.len() < 3 || payload[0] != 0x02 {
        return;
    }
    let name_len = u16::from_be_bytes([payload[1], payload[2]]) as usize;
    if 3 + name_len > payload.len() {
        return;
    }
    let name = &payload[3..3 + name_len];
    if name != b"onMetaData" {
        return;
    }
    let mut pos = 3 + name_len;
    if pos >= payload.len() {
        return;
    }
    let marker = payload[pos];
    pos += 1;
    match marker {
        0x08 => {
            if pos + 4 > payload.len() {
                return;
            }
            pos += 4;
            parse_amf_object(payload, &mut pos, meta, 0);
        }
        0x03 => {
            parse_amf_object(payload, &mut pos, meta, 0);
        }
        _ => {}
    }
}

fn parse_amf_object(data: &[u8], pos: &mut usize, meta: &mut Meta, depth: usize) {
    if depth > 4 {
        return;
    }
    let mut guard = 0usize;
    while *pos + 2 <= data.len() && guard < 256 {
        guard += 1;
        if data[*pos] == 0 && data[*pos + 1] == 0 && data.get(*pos + 2) == Some(&0x09) {
            *pos += 3;
            return;
        }
        let key_len = u16::from_be_bytes([data[*pos], data[*pos + 1]]) as usize;
        *pos += 2;
        if *pos + key_len > data.len() {
            return;
        }
        let key = String::from_utf8_lossy(&data[*pos..*pos + key_len]).to_string();
        *pos += key_len;
        if *pos >= data.len() {
            return;
        }
        let marker = data[*pos];
        *pos += 1;
        match marker {
            0x00 => {
                if *pos + 8 > data.len() {
                    return;
                }
                let v = f64::from_be_bytes([
                    data[*pos],
                    data[*pos + 1],
                    data[*pos + 2],
                    data[*pos + 3],
                    data[*pos + 4],
                    data[*pos + 5],
                    data[*pos + 6],
                    data[*pos + 7],
                ]);
                *pos += 8;
                apply_meta_number(meta, &key, v);
            }
            0x01 => {
                if *pos >= data.len() {
                    return;
                }
                let v = data[*pos] != 0;
                *pos += 1;
                if key.eq_ignore_ascii_case("stereo") {
                    meta.stereo = Some(v);
                }
            }
            0x02 => {
                if *pos + 2 > data.len() {
                    return;
                }
                let len = u16::from_be_bytes([data[*pos], data[*pos + 1]]) as usize;
                *pos += 2;
                if *pos + len > data.len() {
                    return;
                }
                let s = String::from_utf8_lossy(&data[*pos..*pos + len]).to_string();
                *pos += len;
                if key.eq_ignore_ascii_case("language") {
                    meta.language = normalize_language(&s);
                }
            }
            0x03 => {
                parse_amf_object(data, pos, meta, depth + 1);
            }
            0x05 | 0x06 => {}
            0x08 => {
                if *pos + 4 > data.len() {
                    return;
                }
                *pos += 4;
                parse_amf_object(data, pos, meta, depth + 1);
            }
            0x0a => {
                if *pos + 4 > data.len() {
                    return;
                }
                let count = u32::from_be_bytes([
                    data[*pos],
                    data[*pos + 1],
                    data[*pos + 2],
                    data[*pos + 3],
                ]) as usize;
                *pos += 4;
                for _ in 0..count.min(256) {
                    skip_amf_value(data, pos, depth + 1);
                }
            }
            0x0b => {
                if *pos + 10 > data.len() {
                    return;
                }
                *pos += 10;
            }
            0x0c => {
                if *pos + 4 > data.len() {
                    return;
                }
                let len = u32::from_be_bytes([
                    data[*pos],
                    data[*pos + 1],
                    data[*pos + 2],
                    data[*pos + 3],
                ]) as usize;
                *pos += 4;
                if *pos + len > data.len() {
                    return;
                }
                *pos += len;
            }
            _ => return,
        }
    }
}

fn apply_meta_number(meta: &mut Meta, key: &str, v: f64) {
    match key.to_ascii_lowercase().as_str() {
        "duration" => meta.duration = Some(v),
        "width" if v > 0.0 => meta.width = Some(v as u32),
        "height" if v > 0.0 => meta.height = Some(v as u32),
        "framerate" if v > 0.0 => meta.frame_rate_milli = Some((v * 1000.0).round() as u32),
        "videocodecid" if v >= 0.0 => meta.video_codec_id = Some(v as u32),
        "audiocodecid" if v >= 0.0 => meta.audio_codec_id = Some(v as u32),
        _ => {}
    }
}

fn skip_amf_value(data: &[u8], pos: &mut usize, depth: usize) {
    if depth > 6 || *pos >= data.len() {
        return;
    }
    let marker = data[*pos];
    *pos += 1;
    match marker {
        0x00 => *pos = (*pos + 8).min(data.len()),
        0x01 => *pos = (*pos + 1).min(data.len()),
        0x02 => {
            if *pos + 2 <= data.len() {
                let len = u16::from_be_bytes([data[*pos], data[*pos + 1]]) as usize;
                *pos = (*pos + 2 + len).min(data.len());
            }
        }
        0x03 => {
            let mut dummy = Meta::default();
            parse_amf_object(data, pos, &mut dummy, depth + 1);
        }
        0x05 | 0x06 => {}
        0x08 => {
            if *pos + 4 <= data.len() {
                *pos += 4;
                let mut dummy = Meta::default();
                parse_amf_object(data, pos, &mut dummy, depth + 1);
            }
        }
        0x0a => {
            if *pos + 4 <= data.len() {
                let count = u32::from_be_bytes([
                    data[*pos],
                    data[*pos + 1],
                    data[*pos + 2],
                    data[*pos + 3],
                ]) as usize;
                *pos += 4;
                for _ in 0..count.min(256) {
                    skip_amf_value(data, pos, depth + 1);
                }
            }
        }
        0x0b => *pos = (*pos + 10).min(data.len()),
        _ => {}
    }
}

fn map_audio_codec(id: u32) -> String {
    match id {
        0 => "pcm_s16le".into(),
        1 => "adpcm_ms".into(),
        2 => "mp3".into(),
        3 => "pcm_s16le".into(),
        4..=6 => "nellymoser".into(),
        7 => "pcm_alaw".into(),
        8 => "pcm_mulaw".into(),
        10 => "aac".into(),
        11 => "speex".into(),
        14 => "mp3".into(),
        _ => format!("flv_audio_{id}"),
    }
}

fn map_video_codec(id: u32) -> String {
    match id {
        1 => "mjpeg".into(),
        2 => "flv1".into(),
        3 => "flashsv".into(),
        4 => "vp6f".into(),
        5 => "vp6a".into(),
        6 => "flashsv2".into(),
        7 => "h264".into(),
        12 => "hevc".into(),
        _ => format!("flv_video_{id}"),
    }
}

fn normalize_language(raw: &str) -> Option<String> {
    crate::language::normalize_language(raw)
}
