//! ASF/WMV header parsing.

use velox_model::library::TrackKind;

use crate::codec::map_avi_audio_codec;
use crate::reader::Reader;
use crate::{Container, ProbeData, ProbeError, TrackInfo};

const HEADER_GUID: [u8; 16] = [
    0x30, 0x26, 0xB2, 0x75, 0x8E, 0x66, 0xCF, 0x11, 0xA6, 0xD9, 0x00, 0xAA, 0x00, 0x62, 0xCE, 0x6C,
];
const FILE_PROPERTIES_GUID: [u8; 16] = [
    0xA1, 0xDC, 0xAB, 0x8C, 0x47, 0xA9, 0xCF, 0x11, 0x8E, 0xE4, 0x00, 0xC0, 0x0C, 0x20, 0x53, 0x65,
];
const STREAM_PROPERTIES_GUID: [u8; 16] = [
    0x91, 0x07, 0xDC, 0xB7, 0xB7, 0xA9, 0xCF, 0x11, 0x8E, 0xE6, 0x00, 0xC0, 0x0C, 0x20, 0x53, 0x65,
];
const VIDEO_MEDIA_GUID: [u8; 16] = [
    0xC0, 0xEF, 0x19, 0xBC, 0x4D, 0x5B, 0xCF, 0x11, 0xA8, 0xFD, 0x00, 0x80, 0x5F, 0x5C, 0x44, 0x2B,
];
const AUDIO_MEDIA_GUID: [u8; 16] = [
    0x40, 0x9E, 0x69, 0xF8, 0x4D, 0x5B, 0xCF, 0x11, 0xA8, 0xFD, 0x00, 0x80, 0x5F, 0x5C, 0x44, 0x2B,
];

pub(crate) fn detect(head: &[u8]) -> bool {
    head.len() >= 16 && head[..16] == HEADER_GUID
}

pub(crate) async fn probe(reader: &mut Reader<'_>) -> Result<(Container, ProbeData), ProbeError> {
    let head = reader.read_range(0, 30).await?;
    if head.len() < 30 || head[..16] != HEADER_GUID {
        return Err(ProbeError::Unsupported);
    }
    let file_len = reader.file_len();
    let header_size = u64::from_le_bytes([
        head[16], head[17], head[18], head[19], head[20], head[21], head[22], head[23],
    ]);
    let object_count = u32::from_le_bytes([head[24], head[25], head[26], head[27]]) as usize;
    let header_end = header_size.min(file_len);
    let mut data = ProbeData::default();
    if header_size > file_len || header_size < 30 {
        data.partial = true;
    }
    let mut duration_ms: Option<u64> = None;
    let mut offset = 30u64;
    let mut guard = 0usize;
    let max_objects = object_count.min(512);
    for _ in 0..max_objects {
        guard += 1;
        if guard > 512 || offset + 24 > header_end || offset + 24 > file_len {
            data.partial = true;
            break;
        }
        let obj_hdr = reader.read_range(offset, 24).await?;
        if obj_hdr.len() < 24 {
            data.partial = true;
            break;
        }
        let mut guid = [0u8; 16];
        guid.copy_from_slice(&obj_hdr[0..16]);
        let size = u64::from_le_bytes([
            obj_hdr[16],
            obj_hdr[17],
            obj_hdr[18],
            obj_hdr[19],
            obj_hdr[20],
            obj_hdr[21],
            obj_hdr[22],
            obj_hdr[23],
        ]);
        if size < 24 {
            data.partial = true;
            break;
        }
        let payload_len = size - 24;
        let payload_start = offset + 24;
        let payload_end = payload_start
            .checked_add(payload_len)
            .map(|e| e.min(file_len))
            .unwrap_or(file_len);
        let declared_end = payload_start.saturating_add(payload_len);
        if declared_end > file_len {
            data.partial = true;
        }
        match guid {
            FILE_PROPERTIES_GUID => {
                let body = reader
                    .read_range(
                        payload_start,
                        payload_end.saturating_sub(payload_start).min(80) as usize,
                    )
                    .await?;
                if body.len() >= 64 {
                    let play_duration = u64::from_le_bytes([
                        body[40], body[41], body[42], body[43], body[44], body[45], body[46],
                        body[47],
                    ]);
                    let send_duration = u64::from_le_bytes([
                        body[48], body[49], body[50], body[51], body[52], body[53], body[54],
                        body[55],
                    ]);
                    let preroll_ms = u64::from_le_bytes([
                        body[56], body[57], body[58], body[59], body[60], body[61], body[62],
                        body[63],
                    ]);
                    let play_ms = play_duration / 10_000;
                    if play_ms >= preroll_ms && play_ms > 0 {
                        duration_ms = Some(play_ms - preroll_ms);
                    } else if send_duration > 0 {
                        duration_ms = Some(send_duration / 10_000);
                    }
                }
            }
            STREAM_PROPERTIES_GUID => {
                let want = payload_end.saturating_sub(payload_start).min(64 * 1024) as usize;
                let body = reader.read_range(payload_start, want).await?;
                if let Some(track) = parse_stream_properties(&body, file_len) {
                    data.tracks.push(track);
                }
            }
            _ => {}
        }
        match offset.checked_add(size) {
            Some(next) if next > offset => offset = next,
            _ => {
                data.partial = true;
                break;
            }
        }
    }
    data.duration_ms = duration_ms;
    Ok((Container::Asf, data))
}

fn parse_stream_properties(body: &[u8], _file_len: u64) -> Option<TrackInfo> {
    if body.len() < 54 {
        return None;
    }
    let stream_type = &body[0..16];
    let type_len = u32::from_le_bytes([body[40], body[41], body[42], body[43]]) as usize;
    let flags = u16::from_le_bytes([body[48], body[49]]);
    let _stream_number = flags & 0x7f;
    let type_start = 54usize;
    let type_end = type_start.saturating_add(type_len).min(body.len());
    let td = &body[type_start..type_end];
    if stream_type == VIDEO_MEDIA_GUID.as_slice() {
        let mut info = TrackInfo::new(TrackKind::Video);
        let mut width = None;
        let mut height = None;
        let mut codec = None;
        if td.len() >= 11 {
            let enc_w = u32::from_le_bytes([td[0], td[1], td[2], td[3]]);
            let enc_h = u32::from_le_bytes([td[4], td[5], td[6], td[7]]);
            let fmt_size = u16::from_le_bytes([td[9], td[10]]) as usize;
            let fmt_end = 11usize.saturating_add(fmt_size).min(td.len());
            let fmt = &td[11..fmt_end];
            width = (enc_w > 0).then_some(enc_w);
            height = (enc_h > 0).then_some(enc_h);
            if width.is_none() && fmt.len() >= 12 {
                let w = i32::from_le_bytes([fmt[4], fmt[5], fmt[6], fmt[7]]);
                let h = i32::from_le_bytes([fmt[8], fmt[9], fmt[10], fmt[11]]);
                if w != 0 && h != 0 {
                    width = Some(w.unsigned_abs());
                    height = Some(h.unsigned_abs());
                }
            }
            if fmt.len() >= 20 {
                let fcc = [fmt[16], fmt[17], fmt[18], fmt[19]];
                codec = Some(map_asf_video_fourcc(&fcc));
            }
        }
        info.width = width;
        info.height = height;
        info.codec = codec;
        Some(info)
    } else if stream_type == AUDIO_MEDIA_GUID.as_slice() {
        let mut info = TrackInfo::new(TrackKind::Audio);
        if td.len() >= 16 {
            let mut tag = u16::from_le_bytes([td[0], td[1]]);
            let channels = u16::from_le_bytes([td[2], td[3]]);
            let bits = u16::from_le_bytes([td[14], td[15]]);
            if tag == 0xFFFE && td.len() >= 40 {
                tag = u16::from_le_bytes([td[24], td[25]]);
            }
            info.codec = Some(map_avi_audio_codec(tag, bits));
            info.channels = (channels > 0).then_some(channels as u32);
        }
        Some(info)
    } else {
        None
    }
}

fn map_asf_video_fourcc(fcc: &[u8; 4]) -> String {
    let s = String::from_utf8_lossy(fcc);
    let upper = s.to_ascii_uppercase();
    match upper.as_str() {
        "WMV1" => "wmv1".into(),
        "WMV2" => "wmv2".into(),
        "WMV3" => "wmv3".into(),
        "WMVA" => "vc1".into(),
        "WVC1" => "vc1".into(),
        "MP43" => "msmpeg4v3".into(),
        "MP42" => "msmpeg4v2".into(),
        "MPG4" | "M4S2" | "MP4S" => "mpeg4".into(),
        "MJPG" => "mjpeg".into(),
        _ => s.trim_matches('\0').trim().to_string(),
    }
}
