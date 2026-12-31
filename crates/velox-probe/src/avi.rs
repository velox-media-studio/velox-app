use velox_model::library::TrackKind;

use crate::codec::{map_avi_audio_codec, map_avi_video_codec};
use crate::reader::Reader;
use crate::{Container, ProbeData, ProbeError, TrackInfo};

struct ChunkHeader {
    fourcc: [u8; 4],
    data_offset: u64,
    declared_size: u64,
    data_end: u64,
    next_offset: u64,
}

struct StreamTemp {
    kind: [u8; 4],
    handler: [u8; 4],
    scale: u32,
    rate: u32,
    length: u32,
    language: u16,
    name: Option<String>,
    format: Vec<u8>,
}

#[derive(Default)]
struct AviInfo {
    micro_sec_per_frame: u32,
    total_frames: u32,
    width: u32,
    height: u32,
}

pub(crate) async fn probe(reader: &mut Reader<'_>) -> Result<(Container, ProbeData), ProbeError> {
    let head = reader.read_range(0, 12).await?;
    if head.len() < 12 || &head[0..4] != b"RIFF" || &head[8..12] != b"AVI " {
        return Err(ProbeError::Unsupported);
    }
    let file_len = reader.file_len();
    let riff_size = u32::from_le_bytes([head[4], head[5], head[6], head[7]]) as u64;
    let mut data = ProbeData::default();
    let riff_end = 8u64.saturating_add(riff_size);
    if riff_end > file_len {
        data.partial = true;
    }
    let end = riff_end.min(file_len);
    let mut streams: Vec<StreamTemp> = Vec::new();
    let mut avi_info = AviInfo::default();
    let mut offset = 12u64;
    let mut guard = 0usize;
    while offset + 8 <= end && guard < 4096 {
        guard += 1;
        let Some(chunk) = read_chunk(reader, offset, end).await? else {
            data.partial = true;
            break;
        };
        if &chunk.fourcc == b"LIST" && chunk.declared_size >= 4 {
            let list_type = reader.read_range(chunk.data_offset, 4).await?;
            if list_type.len() == 4 && &list_type[..] == b"hdrl" {
                parse_hdrl(
                    reader,
                    chunk.data_offset + 4,
                    chunk.data_end,
                    &mut streams,
                    &mut avi_info,
                    &mut data,
                )
                .await?;
            }
        }
        if chunk.next_offset <= offset {
            break;
        }
        offset = chunk.next_offset;
    }

    let video_count = streams.iter().filter(|s| &s.kind == b"vids").count();
    let mut duration_ms: Option<u64> = None;
    if avi_info.micro_sec_per_frame > 0 && avi_info.total_frames > 0 {
        let us = avi_info.micro_sec_per_frame as u128 * avi_info.total_frames as u128;
        duration_ms = Some(u64::try_from(us / 1000).unwrap_or(u64::MAX));
    }

    for s in streams {
        let Some(kind) = kind_for(&s.kind) else {
            continue;
        };
        let mut track = TrackInfo::new(kind);
        track.language = avi_language(s.language);
        track.title = s
            .name
            .as_deref()
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .map(|t| t.to_string());
        track.is_default = false;
        track.is_forced = false;

        let stream_duration = if s.rate > 0 && s.scale > 0 && s.length > 0 {
            let ms = (s.length as u128)
                .saturating_mul(s.scale as u128)
                .saturating_mul(1000)
                / (s.rate as u128);
            Some(u64::try_from(ms).unwrap_or(u64::MAX))
        } else {
            None
        };
        if let Some(ms) = stream_duration {
            duration_ms = Some(duration_ms.map_or(ms, |cur| cur.max(ms)));
        }

        match kind {
            TrackKind::Video => {
                if s.format.len() >= 40 {
                    let width =
                        i32::from_le_bytes([s.format[4], s.format[5], s.format[6], s.format[7]]);
                    let height =
                        i32::from_le_bytes([s.format[8], s.format[9], s.format[10], s.format[11]]);
                    track.width = Some(width.unsigned_abs());
                    if s.scale > 0 {
                        let milli = u64::from(s.rate) * 1000 / u64::from(s.scale);
                        track.frame_rate_milli = u32::try_from(milli).ok();
                    }
                    track.height = Some(height.unsigned_abs());
                    let compression = [s.format[16], s.format[17], s.format[18], s.format[19]];
                    let handler = [s.handler[0], s.handler[1], s.handler[2], s.handler[3]];
                    let fcc = if compression.iter().all(|&b| b == 0) {
                        handler
                    } else {
                        compression
                    };
                    track.codec = Some(map_avi_video_codec(&fcc));
                } else {
                    track.width = if avi_info.width > 0 {
                        Some(avi_info.width)
                    } else {
                        None
                    };
                    track.height = if avi_info.height > 0 {
                        Some(avi_info.height)
                    } else {
                        None
                    };
                    track.codec = Some(map_avi_video_codec(&[
                        s.handler[0],
                        s.handler[1],
                        s.handler[2],
                        s.handler[3],
                    ]));
                }
                let title_lower = track.title.as_deref().unwrap_or("").to_ascii_lowercase();
                if track.codec.as_deref() == Some("mjpeg")
                    && (title_lower.contains("cover")
                        || title_lower.contains("poster")
                        || title_lower.contains("thumb")
                        || (video_count > 1 && track.width.unwrap_or(16) <= 512))
                {
                    track.is_cover = true;
                }
            }
            TrackKind::Audio => {
                if s.format.len() >= 16 {
                    let mut tag = u16::from_le_bytes([s.format[0], s.format[1]]);
                    let channels = u16::from_le_bytes([s.format[2], s.format[3]]);
                    let bits = u16::from_le_bytes([s.format[14], s.format[15]]);
                    if tag == 0xFFFE && s.format.len() >= 26 {
                        tag = u16::from_le_bytes([s.format[24], s.format[25]]);
                    }
                    track.channels = if channels > 0 {
                        Some(channels as u32)
                    } else {
                        None
                    };
                    track.codec = Some(map_avi_audio_codec(tag, bits));
                } else {
                    let fcc = s.handler;
                    track.codec = Some(map_avi_video_codec(&fcc));
                }
            }
            TrackKind::Subtitle => {
                let fcc = [s.handler[0], s.handler[1], s.handler[2], s.handler[3]];
                let raw = String::from_utf8_lossy(&fcc)
                    .trim_matches('\0')
                    .trim()
                    .to_string();
                track.codec = Some(if raw.is_empty() {
                    "unknown".into()
                } else {
                    raw
                });
            }
        }
        data.tracks.push(track);
    }

    // Skip a cover video stream if another real video track exists.
    if let Some(cover_idx) = data
        .tracks
        .iter()
        .position(|t| t.kind == TrackKind::Video && t.is_cover)
    {
        let other_video = data
            .tracks
            .iter()
            .enumerate()
            .any(|(i, t)| i != cover_idx && t.kind == TrackKind::Video && !t.is_cover);
        if other_video {
            // Keep the track entry (some callers list all streams) but never
            // select it as the main video; `is_cover` handles that.
        }
    }

    data.duration_ms = duration_ms;
    Ok((Container::Avi, data))
}

fn kind_for(fcc: &[u8; 4]) -> Option<TrackKind> {
    match fcc {
        b"vids" => Some(TrackKind::Video),
        b"auds" => Some(TrackKind::Audio),
        b"txts" | b"subs" => Some(TrackKind::Subtitle),
        _ => None,
    }
}

fn avi_language(lang: u16) -> Option<String> {
    if lang == 0 {
        return None;
    }
    let primary = lang & 0x03ff;
    let code = match primary {
        0x09 => "en",
        0x04 => "zh",
        0x11 => "ja",
        0x12 => "ko",
        0x0a => "es",
        0x0c => "fr",
        0x07 => "de",
        0x13 => "hi",
        0x16 => "pt",
        0x19 => "ru",
        0x22 => "uk",
        _ => return None,
    };
    Some(code.to_string())
}

async fn parse_hdrl(
    reader: &mut Reader<'_>,
    start: u64,
    end: u64,
    streams: &mut Vec<StreamTemp>,
    avi_info: &mut AviInfo,
    data: &mut ProbeData,
) -> Result<(), ProbeError> {
    let mut offset = start;
    let mut guard = 0usize;
    while offset + 8 <= end && guard < 4096 {
        guard += 1;
        let Some(chunk) = read_chunk(reader, offset, end).await? else {
            data.partial = true;
            break;
        };
        match &chunk.fourcc {
            b"avih" => {
                let body = reader
                    .read_range(
                        chunk.data_offset,
                        chunk.data_end.saturating_sub(chunk.data_offset).min(56) as usize,
                    )
                    .await?;
                if body.len() >= 40 {
                    avi_info.micro_sec_per_frame =
                        u32::from_le_bytes([body[0], body[1], body[2], body[3]]);
                    avi_info.total_frames =
                        u32::from_le_bytes([body[16], body[17], body[18], body[19]]);
                    avi_info.width = u32::from_le_bytes([body[32], body[33], body[34], body[35]]);
                    avi_info.height = u32::from_le_bytes([body[36], body[37], body[38], body[39]]);
                }
            }
            b"LIST" => {
                let list_type = reader.read_range(chunk.data_offset, 4).await?;
                if list_type.len() == 4 && &list_type[..] == b"strl" {
                    if let Some(st) =
                        parse_strl(reader, chunk.data_offset + 4, chunk.data_end, data).await?
                    {
                        streams.push(st);
                    }
                }
            }
            _ => {}
        }
        if chunk.next_offset <= offset {
            break;
        }
        offset = chunk.next_offset;
    }
    Ok(())
}

async fn parse_strl(
    reader: &mut Reader<'_>,
    start: u64,
    end: u64,
    data: &mut ProbeData,
) -> Result<Option<StreamTemp>, ProbeError> {
    let mut temp: Option<StreamTemp> = None;
    let mut offset = start;
    let mut guard = 0usize;
    while offset + 8 <= end && guard < 4096 {
        guard += 1;
        let Some(chunk) = read_chunk(reader, offset, end).await? else {
            data.partial = true;
            break;
        };
        match &chunk.fourcc {
            b"strh" => {
                let body = reader
                    .read_range(
                        chunk.data_offset,
                        chunk.data_end.saturating_sub(chunk.data_offset).min(64) as usize,
                    )
                    .await?;
                if body.len() >= 36 {
                    let mut kind = [0u8; 4];
                    let mut handler = [0u8; 4];
                    kind.copy_from_slice(&body[0..4]);
                    handler.copy_from_slice(&body[4..8]);
                    let language = u16::from_le_bytes([body[14], body[15]]);
                    let scale = u32::from_le_bytes([body[20], body[21], body[22], body[23]]);
                    let rate = u32::from_le_bytes([body[24], body[25], body[26], body[27]]);
                    let length = u32::from_le_bytes([body[32], body[33], body[34], body[35]]);
                    temp = Some(StreamTemp {
                        kind,
                        handler,
                        scale,
                        rate,
                        length,
                        language,
                        name: None,
                        format: Vec::new(),
                    });
                }
            }
            b"strf" => {
                if let Some(t) = temp.as_mut() {
                    let want = chunk.data_end.saturating_sub(chunk.data_offset).min(4096) as usize;
                    t.format = reader.read_range(chunk.data_offset, want).await?;
                }
            }
            b"strn" => {
                if let Some(t) = temp.as_mut() {
                    let want = chunk.data_end.saturating_sub(chunk.data_offset).min(1024) as usize;
                    let bytes = reader.read_range(chunk.data_offset, want).await?;
                    let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
                    if let Ok(s) = std::str::from_utf8(&bytes[..end]) {
                        let s = s.trim();
                        if !s.is_empty() {
                            t.name = Some(s.to_string());
                        }
                    }
                }
            }
            _ => {}
        }
        if chunk.next_offset <= offset {
            break;
        }
        offset = chunk.next_offset;
    }
    Ok(temp)
}

async fn read_chunk(
    reader: &mut Reader<'_>,
    offset: u64,
    parent_end: u64,
) -> Result<Option<ChunkHeader>, ProbeError> {
    if offset + 8 > parent_end || offset + 8 > reader.file_len() {
        return Ok(None);
    }
    let hdr = reader.read_range(offset, 8).await?;
    if hdr.len() < 8 {
        return Ok(None);
    }
    let fourcc = [hdr[0], hdr[1], hdr[2], hdr[3]];
    let size = u32::from_le_bytes([hdr[4], hdr[5], hdr[6], hdr[7]]) as u64;
    let data_offset = offset + 8;
    let declared_end = data_offset.saturating_add(size);
    let data_end = declared_end.min(parent_end).min(reader.file_len());
    let padded = size + (size & 1);
    let mut next_offset = data_offset.saturating_add(padded);
    if next_offset <= offset {
        next_offset = offset + 8;
    }
    Ok(Some(ChunkHeader {
        fourcc,
        data_offset,
        declared_size: size,
        data_end,
        next_offset,
    }))
}
