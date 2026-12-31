//! RealMedia (rm/rmvb) header parsing.

use velox_model::library::TrackKind;

use crate::reader::Reader;
use crate::{Container, ProbeData, ProbeError, TrackInfo};

pub(crate) fn detect(head: &[u8]) -> bool {
    head.len() >= 4 && (&head[0..4] == b".RMF" || &head[0..4] == b".RMP")
}

pub(crate) async fn probe(reader: &mut Reader<'_>) -> Result<(Container, ProbeData), ProbeError> {
    let file_len = reader.file_len();
    let head = reader.read_range(0, 12).await?;
    if head.len() < 12 || !detect(&head) {
        return Err(ProbeError::Unsupported);
    }
    let mut data = ProbeData::default();
    let mut duration_ms: Option<u64> = None;
    let mut stream_durations: Vec<u64> = Vec::new();
    let mut offset = 0u64;
    let mut guard = 0usize;
    while offset + 8 <= file_len && guard < 1024 {
        guard += 1;
        let hdr = reader.read_range(offset, 8).await?;
        if hdr.len() < 8 {
            data.partial = true;
            break;
        }
        let fourcc = [hdr[0], hdr[1], hdr[2], hdr[3]];
        let size = u32::from_be_bytes([hdr[4], hdr[5], hdr[6], hdr[7]]) as u64;
        if &fourcc == b"DATA" {
            break;
        }
        if size < 8 {
            data.partial = true;
            break;
        }
        let payload_start = offset + 8;
        let declared_end = offset.saturating_add(size);
        if declared_end > file_len {
            data.partial = true;
        }
        let payload_end = declared_end.min(file_len);
        let payload_len = payload_end.saturating_sub(payload_start);
        match &fourcc {
            b".RMF" | b".RMP" => {}
            b"PROP" => {
                let body = reader
                    .read_range(payload_start, payload_len.min(64) as usize)
                    .await?;
                if body.len() >= 42 {
                    let dur = u32::from_be_bytes([body[22], body[23], body[24], body[25]]) as u64;
                    if dur > 0 {
                        duration_ms = Some(dur);
                    }
                }
            }
            b"MDPR" => {
                let body = reader
                    .read_range(payload_start, payload_len.min(64 * 1024) as usize)
                    .await?;
                if let Some((track, stream_dur)) = parse_mdpr(&body) {
                    if stream_dur > 0 {
                        stream_durations.push(stream_dur);
                    }
                    data.tracks.push(track);
                }
            }
            _ => {}
        }
        if declared_end <= offset {
            data.partial = true;
            break;
        }
        offset = declared_end;
    }
    if duration_ms.is_none() {
        if let Some(max) = stream_durations.into_iter().max() {
            if max > 0 {
                duration_ms = Some(max);
            }
        }
    }
    data.duration_ms = duration_ms;
    Ok((Container::RealMedia, data))
}

fn parse_mdpr(body: &[u8]) -> Option<(TrackInfo, u64)> {
    if body.len() < 32 {
        return None;
    }
    // 2-byte chunk version, then stream properties.
    let stream_dur = u32::from_be_bytes([body[28], body[29], body[30], body[31]]) as u64;
    let mut p = 32usize;
    let name_len = *body.get(p)? as usize;
    p += 1;
    let name_bytes = body.get(p..p + name_len)?;
    let name = String::from_utf8_lossy(name_bytes)
        .trim_matches('\0')
        .trim()
        .to_string();
    p += name_len;
    let mime_len = *body.get(p)? as usize;
    p += 1;
    let mime_bytes = body.get(p..p + mime_len)?;
    let mime = String::from_utf8_lossy(mime_bytes).to_ascii_lowercase();
    p += mime_len;
    if p + 4 > body.len() {
        return None;
    }
    let type_len = u32::from_be_bytes([body[p], body[p + 1], body[p + 2], body[p + 3]]) as usize;
    p += 4;
    let td_end = p.saturating_add(type_len).min(body.len());
    let td = &body[p..td_end];

    let is_video =
        mime.starts_with("video/") || (mime.is_empty() && td.len() >= 8 && &td[4..8] == b"VIDO");
    let is_audio = mime.starts_with("audio/")
        || (mime.is_empty() && td.len() >= 4 && td[0..4] == [0x2e, 0x72, 0x61, 0xfd]);
    if is_video {
        let mut info = TrackInfo::new(TrackKind::Video);
        if td.len() >= 16 && &td[4..8] == b"VIDO" {
            let fcc = [td[8], td[9], td[10], td[11]];
            info.codec = Some(map_video_fourcc(&fcc));
            let w = u16::from_be_bytes([td[12], td[13]]) as u32;
            let h = u16::from_be_bytes([td[14], td[15]]) as u32;
            if w > 0 && h > 0 {
                info.width = Some(w);
                info.height = Some(h);
            }
            // Frames per second as 16.16 fixed point.
            if let Some(&[a, b, c, d]) = td.get(22..26) {
                let fps = u64::from(u32::from_be_bytes([a, b, c, d]));
                if fps > 0 {
                    info.frame_rate_milli = u32::try_from(fps * 1000 / 65536).ok();
                }
            }
        } else if td.len() >= 4 {
            let fcc = [td[0], td[1], td[2], td[3]];
            info.codec = Some(map_video_fourcc(&fcc));
        } else {
            info.codec = Some("unknown".into());
        }
        let _ = name;
        Some((info, stream_dur))
    } else if is_audio {
        let mut info = TrackInfo::new(TrackKind::Audio);
        let (codec, channels) = parse_real_audio(td);
        info.codec = Some(codec);
        info.channels = channels;
        let _ = name;
        Some((info, stream_dur))
    } else {
        None
    }
}

fn read_u16_be(data: &[u8], at: usize) -> Option<u16> {
    let bytes = data.get(at..at.checked_add(2)?)?;
    Some(u16::from_be_bytes([bytes[0], bytes[1]]))
}

fn parse_real_audio_channels(td: &[u8], at: usize) -> Option<u32> {
    let channels = u32::from(read_u16_be(td, at)?);
    (1..=8).contains(&channels).then_some(channels)
}

fn parse_real_audio(td: &[u8]) -> (String, Option<u32>) {
    if td.get(0..4) != Some(b".ra\xfd") {
        return ("unknown".into(), None);
    }
    let Some(version) = read_u16_be(td, 4) else {
        return ("unknown".into(), None);
    };
    let mut channels = None;
    let mut fourcc: Option<[u8; 4]> = None;
    match version {
        3 => return ("ra_144".into(), Some(1)),
        4 => {
            channels = parse_real_audio_channels(td, 54);
            // Version 4 ends with two length-prefixed strings: interleaver
            // name (for example "Int0") and the fourcc codec name.
            let mut p = 56usize;
            if let Some(&il_len) = td.get(p) {
                p = p.saturating_add(1 + il_len as usize);
                if let Some(&fc_len) = td.get(p) {
                    p = p.saturating_add(1);
                    if fc_len >= 4 {
                        if let Some(slice) = td.get(p..p + 4) {
                            fourcc = Some([slice[0], slice[1], slice[2], slice[3]]);
                        }
                    }
                }
            }
        }
        5 => {
            // Version 5 inserts three u16 fields at 48..54 and stores the
            // interleaver and fourcc as fixed four-byte fields at 62..70.
            channels = parse_real_audio_channels(td, 60);
            if let Some(slice) = td.get(66..70) {
                fourcc = Some([slice[0], slice[1], slice[2], slice[3]]);
            }
        }
        _ => {}
    }
    if fourcc.is_none() {
        for token in [
            b"dnet", b"cook", b"sipr", b"raac", b"racp", b"atrc", b"ralf", b"28_8", b"lpcJ",
        ] {
            if td.windows(4).any(|w| w == token) {
                fourcc = Some([token[0], token[1], token[2], token[3]]);
                break;
            }
        }
    }
    let codec = match fourcc {
        Some(f) => map_audio_fourcc(&f),
        None => "unknown".into(),
    };
    (codec, channels)
}

fn map_video_fourcc(fcc: &[u8; 4]) -> String {
    let s = String::from_utf8_lossy(fcc).to_ascii_lowercase();
    match s.as_str() {
        "rv10" | "rv13" | "rv20" | "rv30" | "rv40" | "rv60" | "rvtr" | "rvt2" => s,
        _ => {
            let raw = String::from_utf8_lossy(fcc)
                .trim_matches('\0')
                .trim()
                .to_string();
            if raw.is_empty() {
                "unknown".into()
            } else {
                raw
            }
        }
    }
}

fn map_audio_fourcc(fcc: &[u8; 4]) -> String {
    let s = String::from_utf8_lossy(fcc).to_ascii_lowercase();
    match s.as_str() {
        "dnet" | "ac3 " | "ac-3" => "ac3".into(),
        "raac" | "racp" => "aac".into(),
        "cook" => "cook".into(),
        "sipr" => "sipr".into(),
        "atrc" => "atrc".into(),
        "ralf" => "ralf".into(),
        "lpcj" => "lpcJ".into(),
        _ => {
            let raw = String::from_utf8_lossy(fcc)
                .trim_matches('\0')
                .trim()
                .to_string();
            if raw.is_empty() {
                "unknown".into()
            } else {
                raw
            }
        }
    }
}
