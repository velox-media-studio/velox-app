//! MPEG program stream / VOB parsing.

use std::collections::HashMap;

use velox_model::library::TrackKind;

use crate::codec::analyze_audio;
use crate::reader::Reader;
use crate::{Container, ProbeData, ProbeError, TrackInfo};

const HEAD_LIMIT: u64 = 1024 * 1024;
/// Read from the end first; the rest of `TAIL_LIMIT` only when a stream has no
/// timestamp in it.
const TAIL_FIRST: u64 = 256 * 1024;
const TAIL_LIMIT: u64 = 2 * 1024 * 1024;
const MAX_WRAP_MS: u64 = 12 * 60 * 60 * 1000;

pub(crate) fn detect(head: &[u8]) -> bool {
    head.len() >= 4 && head[0..4] == [0x00, 0x00, 0x01, 0xBA]
}

#[derive(Clone)]
struct PsStream {
    key: u32,
    kind: TrackKind,
    codec: String,
    channels: Option<u32>,
    width: Option<u32>,
    height: Option<u32>,
    sample: Vec<u8>,
    first_pts: Option<u64>,
}

struct PesHeader {
    code: u8,
    pts: Option<u64>,
    payload_start: usize,
    packet_end: Option<usize>,
}

pub(crate) async fn probe(reader: &mut Reader<'_>) -> Result<(Container, ProbeData), ProbeError> {
    let file_len = reader.file_len();
    let head_len = file_len.min(HEAD_LIMIT) as usize;
    let head = reader.read_range(0, head_len).await?;
    if head.len() < 4 || !detect(&head) {
        return Err(ProbeError::Unsupported);
    }
    let mut data = ProbeData::default();
    let mut streams: Vec<PsStream> = Vec::new();
    let mut first_pts: HashMap<u32, u64> = HashMap::new();
    let mut pos = 0usize;
    let mut guard = 0usize;
    while pos + 4 <= head.len() && guard < 50_000 {
        guard += 1;
        if head[pos..pos + 3] != [0x00, 0x00, 0x01] {
            pos += 1;
            continue;
        }
        let code = head[pos + 3];
        match code {
            0xBA => {
                let pack_len = if pos + 14 <= head.len() && (head[pos + 4] & 0xC0) == 0x40 {
                    14 + (head[pos + 13] & 0x07) as usize
                } else {
                    12
                };
                pos = pos.saturating_add(pack_len);
            }
            0xBB | 0xBC | 0xBE | 0xBF => {
                if pos + 6 > head.len() {
                    break;
                }
                let len = u16::from_be_bytes([head[pos + 4], head[pos + 5]]) as usize;
                let next = pos.saturating_add(6).saturating_add(len);
                if next <= pos {
                    break;
                }
                pos = next;
            }
            0xB9 => break,
            0xBD | 0xC0..=0xEF => {
                let Some(pes) = parse_pes_header(&head, pos) else {
                    pos += 4;
                    continue;
                };
                let packet_end = pes.packet_end.unwrap_or(head.len()).min(head.len());
                let payload_start = pes.payload_start.min(head.len());
                if payload_start >= packet_end {
                    pos = packet_end.max(pos + 4);
                    continue;
                }
                let payload = &head[payload_start..packet_end];
                let (key, kind, codec, channels) = classify_pes(pes.code, payload);
                if kind.is_some() {
                    if let Some(pts) = pes.pts {
                        first_pts.entry(key).or_insert(pts);
                    }
                }
                if let Some(kind) = kind {
                    let entry = if let Some(idx) = streams.iter().position(|s| s.key == key) {
                        &mut streams[idx]
                    } else {
                        streams.push(PsStream {
                            key,
                            kind,
                            codec: codec.clone(),
                            channels,
                            width: None,
                            height: None,
                            sample: Vec::new(),
                            first_pts: pes.pts,
                        });
                        streams.last_mut().unwrap()
                    };
                    if entry.first_pts.is_none() {
                        entry.first_pts = pes.pts;
                    }
                    if entry.channels.is_none() {
                        entry.channels = channels;
                    }
                    let sample_data = match (pes.code, kind) {
                        (0xBD, TrackKind::Audio) if key & 0xff00_0000 == 0xBD00_0000 => {
                            let sid = (key & 0xff) as u8;
                            if (0xA0..=0xA7).contains(&sid) {
                                &payload[..0]
                            } else if payload.len() > 4 {
                                &payload[4..]
                            } else {
                                &payload[..0]
                            }
                        }
                        (0xBD, _) => &payload[..0],
                        _ => payload,
                    };
                    if entry.sample.len() < 64 * 1024 && !sample_data.is_empty() {
                        let take = (64 * 1024 - entry.sample.len()).min(sample_data.len());
                        entry.sample.extend_from_slice(&sample_data[..take]);
                    }
                }
                let next = packet_end.max(pos + 4);
                if next <= pos {
                    break;
                }
                pos = next;
            }
            _ => pos += 4,
        }
    }

    // Resolve codec details from collected elementary stream headers.
    for s in streams.iter_mut() {
        match s.kind {
            TrackKind::Video if s.codec == "unknown" || s.width.is_none() => {
                if let Some((codec, w, h)) = parse_mpeg_video_header(&s.sample) {
                    s.codec = codec;
                    s.width = w;
                    s.height = h;
                }
            }
            TrackKind::Audio if s.codec == "ac3" || s.codec == "dts" => {
                if s.channels.is_none() && !s.sample.is_empty() {
                    let info = analyze_audio(&s.codec, &s.sample, None);
                    s.channels = info.channels;
                }
            }
            TrackKind::Audio
                if s.codec == "unknown" || (s.codec == "mp2" && s.channels.is_none()) =>
            {
                if let Some((codec, channels)) = parse_mpeg_audio_header(&s.sample) {
                    s.codec = codec;
                    if s.channels.is_none() {
                        s.channels = channels;
                    }
                }
            }
            _ => {}
        }
    }

    for s in streams {
        let mut info = TrackInfo::new(s.kind);
        info.codec = Some(s.codec);
        info.channels = s.channels;
        info.width = s.width;
        info.height = s.height;
        if info.kind == TrackKind::Video {
            info.frame_rate_milli = sequence_frame_rate_milli(&s.sample);
        }
        data.tracks.push(info);
    }

    // Duration from first/last PTS on each stream (head and tail windows),
    // with the same 12h wrap and bitrate sanity rules as transport streams.
    if !first_pts.is_empty() {
        let mut last_pts = scan_tail_last_pts(reader, file_len, TAIL_FIRST).await?;
        if !first_pts.keys().all(|key| last_pts.contains_key(key)) {
            last_pts = scan_tail_last_pts(reader, file_len, TAIL_LIMIT).await?;
        }
        let mut best: u64 = 0;
        for (key, &first) in &first_pts {
            let Some(&last) = last_pts.get(key) else {
                continue;
            };
            let wrapped = last < first;
            let diff = if !wrapped {
                last - first
            } else {
                (1u64 << 33) - first + last
            };
            let ms = (diff as u128 * 1000 / 90_000).min(u64::MAX as u128) as u64;
            if wrapped && ms > MAX_WRAP_MS {
                continue;
            }
            best = best.max(ms);
        }
        if best > 0 {
            let bitrate = (file_len as u128).saturating_mul(8).saturating_mul(1000) / best as u128;
            if (20_000..=400_000_000).contains(&bitrate) {
                data.duration_ms = Some(best);
            }
        }
    }
    Ok((Container::MpegPs, data))
}

async fn scan_tail_last_pts(
    reader: &mut Reader<'_>,
    file_len: u64,
    window: u64,
) -> Result<HashMap<u32, u64>, ProbeError> {
    let mut out = HashMap::new();
    let tail_len = file_len.min(window) as usize;
    if tail_len < 6 {
        return Ok(out);
    }
    let tail_start = file_len - tail_len as u64;
    let buf = reader.read_range(tail_start, tail_len).await?;
    let mut i = 0usize;
    let mut guard = 0usize;
    while i + 4 <= buf.len() && guard < 200_000 {
        guard += 1;
        let Some(rel) = buf[i..].windows(3).position(|w| w == [0, 0, 1]) else {
            break;
        };
        let p = i + rel;
        if p + 4 > buf.len() {
            break;
        }
        let code = buf[p + 3];
        if code == 0xBD || (0xC0..=0xEF).contains(&code) {
            if let Some(pes) = parse_pes_header(&buf, p) {
                if pes.payload_start < buf.len() {
                    let (key, kind, _, _) = classify_pes(code, &buf[pes.payload_start..]);
                    if kind.is_some() {
                        if let Some(pts) = pes.pts {
                            out.insert(key, pts);
                        }
                    }
                }
            }
        }
        i = p + 3;
    }
    Ok(out)
}

fn parse_pts_field(data: &[u8], at: usize) -> Option<u64> {
    if at + 5 > data.len() {
        return None;
    }
    let b = &data[at..at + 5];
    if !matches!(b[0] >> 4, 0x2 | 0x3) {
        return None;
    }
    if b[0] & 1 == 0 || b[2] & 1 == 0 || b[4] & 1 == 0 {
        return None;
    }
    let pts = (((b[0] >> 1) & 0x07) as u64) << 30
        | (b[1] as u64) << 22
        | (((b[2] >> 1) & 0x7f) as u64) << 15
        | (b[3] as u64) << 7
        | ((b[4] >> 1) & 0x7f) as u64;
    Some(pts)
}

fn parse_pes_header(buf: &[u8], pos: usize) -> Option<PesHeader> {
    if pos + 6 > buf.len() || buf[pos..pos + 3] != [0, 0, 1] {
        return None;
    }
    let code = buf[pos + 3];
    if !(code == 0xBD || (0xC0..=0xEF).contains(&code)) {
        return None;
    }
    let plen = u16::from_be_bytes([buf[pos + 4], buf[pos + 5]]) as usize;
    let after = pos + 6;
    let b6 = *buf.get(after)?;
    let (pts, payload_start) = if b6 & 0xC0 == 0x80 {
        if after + 3 > buf.len() {
            return None;
        }
        let flags2 = buf[after + 1];
        let hlen = buf[after + 2] as usize;
        let flags = (flags2 >> 6) & 0x03;
        let pts = if flags >= 2 {
            Some(parse_pts_field(buf, after + 3)?)
        } else {
            None
        };
        let payload = after.checked_add(3 + hlen)?;
        if payload > buf.len() {
            return None;
        }
        (pts, payload)
    } else if matches!(b6 >> 4, 0x2 | 0x3) {
        let pts = Some(parse_pts_field(buf, after)?);
        let extra = if b6 >> 4 == 0x3 {
            if after + 10 > buf.len() {
                return None;
            }
            10
        } else {
            5
        };
        (pts, after + extra)
    } else {
        (None, after)
    };
    let packet_end = if plen > 0 {
        pos.checked_add(6 + plen)
    } else {
        None
    };
    Some(PesHeader {
        code,
        pts,
        payload_start,
        packet_end,
    })
}

fn classify_pes(code: u8, payload: &[u8]) -> (u32, Option<TrackKind>, String, Option<u32>) {
    if code == 0xBD {
        let Some(&sid) = payload.first() else {
            return (0, None, String::new(), None);
        };
        let key = 0xBD00_0000 | sid as u32;
        match sid {
            0x80..=0x87 => (key, Some(TrackKind::Audio), "ac3".into(), None),
            0x88..=0x8F => (key, Some(TrackKind::Audio), "dts".into(), None),
            0xA0..=0xA7 => {
                let ch = payload.get(4).map(|info| (info & 0x07) as u32 + 1);
                (key, Some(TrackKind::Audio), "pcm_dvd".into(), ch)
            }
            0x20..=0x3F => (key, Some(TrackKind::Subtitle), "dvd_subtitle".into(), None),
            _ => (key, None, String::new(), None),
        }
    } else if (0xE0..=0xEF).contains(&code) {
        (code as u32, Some(TrackKind::Video), "unknown".into(), None)
    } else if (0xC0..=0xDF).contains(&code) {
        (code as u32, Some(TrackKind::Audio), "mp2".into(), None)
    } else {
        (code as u32, None, String::new(), None)
    }
}

/// The frame rate an MPEG-1 or MPEG-2 sequence header states.
pub(crate) fn sequence_frame_rate_milli(buf: &[u8]) -> Option<u32> {
    let seq = find_start_code(buf, 0xB3)?;
    let base: u32 = match buf.get(seq.checked_add(7)?)? & 0x0f {
        1 => 23_976,
        2 => 24_000,
        3 => 25_000,
        4 => 29_970,
        5 => 30_000,
        6 => 50_000,
        7 => 59_940,
        8 => 60_000,
        _ => return None,
    };
    // MPEG-2 scales the code by a fraction in its sequence extension.
    let extension = buf
        .get(seq..)
        .and_then(|rest| find_start_code(rest, 0xB5))
        .and_then(|at| buf.get(seq + at + 4..seq + at + 10))
        .filter(|body| body[0] >> 4 == 1);
    Some(match extension {
        Some(body) => {
            let n = u32::from((body[5] >> 5) & 0x03);
            let d = u32::from(body[5] & 0x1f);
            base * (n + 1) / (d + 1)
        }
        None => base,
    })
}

fn parse_mpeg_video_header(buf: &[u8]) -> Option<(String, Option<u32>, Option<u32>)> {
    let seq = find_start_code(buf, 0xB3)?;
    let header = buf.get(seq..seq.checked_add(7)?)?;
    let b0 = header[4];
    let b1 = header[5];
    let b2 = header[6];
    let mut width = ((b0 as u32) << 4) | ((b1 as u32) >> 4);
    let mut height = (((b1 & 0x0f) as u32) << 8) | b2 as u32;
    let ext = find_start_code(buf, 0xB5);
    let mut mpeg2 = false;
    if let Some(ext) = ext {
        if ext + 8 <= buf.len() {
            let mut br = crate::bitstream::BitReader::new(&buf[ext + 4..]);
            if br.read_bits(4) == Some(1) {
                mpeg2 = true;
                let _profile_and_level = br.read_bits(8);
                let _progressive = br.read_bits(1);
                let _chroma = br.read_bits(2);
                if let (Some(h), Some(v)) = (br.read_bits(2), br.read_bits(2)) {
                    width |= h << 12;
                    height |= v << 12;
                }
            }
        }
    }
    let codec = if mpeg2 { "mpeg2video" } else { "mpeg1video" }.to_string();
    Some((codec, Some(width), Some(height)))
}

fn find_start_code(buf: &[u8], code: u8) -> Option<usize> {
    if buf.len() < 4 {
        return None;
    }
    buf.windows(4)
        .position(|w| w[0] == 0 && w[1] == 0 && w[2] == 1 && w[3] == code)
}

fn parse_mpeg_audio_header(buf: &[u8]) -> Option<(String, Option<u32>)> {
    let limit = buf.len().min(2048);
    let start = buf[..limit]
        .windows(2)
        .position(|w| w[0] == 0xFF && (w[1] & 0xE0) == 0xE0)?;
    if start + 4 > buf.len() {
        return None;
    }
    let b1 = buf[start + 1];
    let b2 = buf[start + 2];
    let b3 = buf[start + 3];
    let layer_bits = (b1 >> 1) & 0x03;
    let codec = match layer_bits {
        1 => "mp3",
        2 => "mp2",
        3 => "mp1",
        _ => return None,
    };
    let mode = (b3 >> 6) & 0x03;
    let channels = if mode == 3 { 1 } else { 2 };
    let _ = b2;
    Some((codec.into(), Some(channels)))
}
