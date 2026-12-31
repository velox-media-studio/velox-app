use std::collections::{HashMap, HashSet};

use velox_model::library::TrackKind;
use velox_model::HdrFormat;

use crate::bitstream::{annexb_nals, inspect_hevc_nals, spi_h264_sps_from_nals, VideoSps};
use crate::codec::{analyze_audio, dv_profile_string, map_mp4_dv_config, AudioInfo};
use crate::language::normalize_language;
use crate::reader::{Reader, PAGE_SIZE};
use crate::{Container, ProbeData, ProbeError, TrackInfo};

const TS_PACKET_LEN: usize = 188;
const HEAD_LIMIT: u64 = 1024 * 1024;
const TAIL_LIMIT: u64 = 2 * 1024 * 1024;
const FRAME_BUF_CAP: usize = 16 * 1024;

#[derive(Clone)]
struct TsStream {
    pid: u16,
    stream_type: u8,
    kind: Option<TrackKind>,
    codec: String,
    language: Option<String>,
    profile: Option<String>,
    channels: Option<u32>,
    dv_present: bool,
    dv_config: Option<(u8, u8)>,
    pes_stream_id: Option<u8>,
    buffer: Vec<u8>,
}

struct TsState {
    packet_size: u64,
    sync_base: u64,
    pmt_pids: HashSet<u16>,
    ps: HashMap<u16, Vec<u8>>,
    pmt_parsed: bool,
    streams: Vec<TsStream>,
    track_pids: HashSet<u16>,
    first_pts: HashMap<u16, u64>,
    pes_started: HashSet<u16>,
    partial: bool,
    pat_seen: bool,
}

impl TsState {
    fn new(packet_size: u64, sync_base: u64) -> Self {
        Self {
            packet_size,
            sync_base,
            pmt_pids: HashSet::new(),
            ps: HashMap::new(),
            pmt_parsed: false,
            streams: Vec::new(),
            track_pids: HashSet::new(),
            first_pts: HashMap::new(),
            pes_started: HashSet::new(),
            partial: false,
            pat_seen: false,
        }
    }
}

pub(crate) fn detect(data: &[u8]) -> Option<(u64, u64)> {
    let limit = data.len().min(4096);
    for start in 0..limit {
        if data[start] != 0x47 {
            continue;
        }
        for stride in [188usize, 192usize] {
            let mut ok = true;
            for i in 0..4usize {
                let pos = start + i * stride;
                if pos >= limit || data[pos] != 0x47 {
                    ok = false;
                    break;
                }
            }
            if ok {
                return Some((start as u64, stride as u64));
            }
        }
    }
    None
}

fn packet_count(file_len: u64, sync_base: u64, packet_size: u64) -> u64 {
    if file_len < sync_base.saturating_add(TS_PACKET_LEN as u64) {
        return 0;
    }
    (file_len - sync_base - TS_PACKET_LEN as u64) / packet_size + 1
}

pub(crate) async fn probe(
    reader: &mut Reader<'_>,
    sync_base: u64,
    packet_size: u64,
) -> Result<(Container, ProbeData), ProbeError> {
    let file_len = reader.file_len();
    let mut state = TsState::new(packet_size, sync_base);
    let total_packets = packet_count(file_len, sync_base, packet_size);

    // Head scan: PSI plus first PES payload/PTS for each elementary stream.
    let head_limit_packets = (HEAD_LIMIT / packet_size).min(total_packets);
    let mut k = 0u64;
    let mut guard = 0usize;
    while k < head_limit_packets && guard < 50_000 {
        guard += 1;
        let sync_pos = sync_base.saturating_add(k.saturating_mul(packet_size));
        if !scan_packet(reader, sync_pos, &mut state, true, true).await? {
            state.partial = true;
            break;
        }
        k += 1;
        if state.pmt_parsed && all_buffers_ready(&state) {
            break;
        }
    }

    // Resolve stream list.
    let mut probe_data = ProbeData {
        partial: state.partial,
        ..Default::default()
    };
    if !state.pmt_parsed || state.streams.is_empty() {
        probe_data.partial = true;
        // Still try a little progress if PAT/PMT was truncated.
        return Ok((Container::MpegTs, probe_data));
    }

    // Resolve private streams (stream_type 0x06) from PES stream_id/payload.
    for s in state.streams.iter_mut() {
        resolve_private_stream(s);
    }
    // Analyze first frame payloads for codec details.
    for s in state.streams.clone() {
        let Some(kind) = s.kind else {
            continue;
        };
        let mut info = TrackInfo::new(kind);
        info.language = s.language.clone();
        info.codec = Some(s.codec.clone());
        info.profile = s.profile.clone();
        info.channels = s.channels;
        info.is_default = false;
        info.is_forced = false;
        if s.dv_present {
            info.hdr = Some(HdrFormat::DolbyVision);
            if let Some((p, c)) = s.dv_config {
                info.profile = Some(dv_profile_string(p, c));
            } else if info.profile.is_none() {
                info.profile = Some("Dolby Vision".into());
            }
        }
        let payload = state
            .streams
            .iter()
            .find(|x| x.pid == s.pid)
            .map(|x| x.buffer.clone())
            .unwrap_or_default();
        if !payload.is_empty() {
            match kind {
                TrackKind::Video => {
                    let nals = annexb_nals(&payload);
                    info.frame_rate_milli = crate::mpegps::sequence_frame_rate_milli(&payload);
                    match s.codec.as_str() {
                        "h264" => {
                            if let Some(sps) = spi_h264_sps_from_nals(&nals) {
                                apply_sps(&mut info, sps);
                            }
                        }
                        "hevc" => {
                            let finfo = inspect_hevc_nals(&nals);
                            if let Some(sps) = finfo.sps {
                                apply_sps(&mut info, sps);
                            }
                            info.has_hdr10_plus |= finfo.hdr10plus;
                            if finfo.hdr10plus && info.hdr != Some(HdrFormat::DolbyVision) {
                                info.hdr = Some(HdrFormat::Hdr10Plus);
                            }
                            if finfo.dv_nal62 {
                                info.hdr = Some(HdrFormat::DolbyVision);
                                if info.profile.is_none()
                                    || info.profile.as_deref() == Some("Main 10")
                                {
                                    info.profile = Some("Dolby Vision".into());
                                }
                            }
                        }
                        _ => {}
                    }
                }
                TrackKind::Audio => {
                    let before = info.channels;
                    let ainfo: AudioInfo = analyze_audio(&s.codec, &payload, before);
                    if info.channels.is_none() {
                        info.channels = ainfo.channels;
                    }
                    if ainfo.atmos {
                        info.has_atmos = true;
                        info.profile = Some("Atmos".into());
                    } else if let Some(p) = ainfo.profile {
                        if !p.is_empty() {
                            info.profile = Some(p);
                        }
                    }
                    if s.profile.is_some() && info.profile.is_none() {
                        info.profile = s.profile.clone();
                    }
                }
                TrackKind::Subtitle => {}
            }
        }
        probe_data.tracks.push(info);
    }

    // Duration: subtract the earliest and latest PTS on each stream, handling
    // the 33-bit PTS wrap per stream, and take the longest valid stream span.
    let target_pids: Vec<u16> = state
        .streams
        .iter()
        .filter(|s| matches!(s.kind, Some(TrackKind::Video | TrackKind::Audio)))
        .map(|s| s.pid)
        .filter(|pid| state.first_pts.contains_key(pid))
        .collect();
    if !target_pids.is_empty() {
        let last_map = find_last_pts_map(reader, &state, &target_pids, total_packets).await?;
        let mut best: u64 = 0;
        for pid in &target_pids {
            if let (Some(first), Some(last)) = (
                state.first_pts.get(pid).copied(),
                last_map.get(pid).copied(),
            ) {
                let wrapped = last < first;
                let diff = if !wrapped {
                    last - first
                } else {
                    (1u64 << 33) - first + last
                };
                let ms = (diff as u128 * 1000 / 90_000).min(u64::MAX as u128) as u64;
                if wrapped && ms > 12 * 60 * 60 * 1000 {
                    // More than 12 hours of "wrap" is treated as a timestamp
                    // reset/splice, not a genuine 33-bit wrap.
                    continue;
                }
                best = best.max(ms);
            }
        }
        if best > 0 {
            let bits = (file_len as u128).saturating_mul(8);
            let bitrate = bits.saturating_mul(1000) / best as u128;
            if (20_000..=400_000_000).contains(&bitrate) {
                probe_data.duration_ms = Some(best);
            }
        }
    }

    Ok((Container::MpegTs, probe_data))
}

fn apply_sps(info: &mut TrackInfo, sps: VideoSps) {
    if sps.profile.is_some() {
        info.profile = sps.profile;
    }
    if info.width.is_none() {
        info.width = sps.width;
    }
    if info.height.is_none() {
        info.height = sps.height;
    }
    if info.hdr.is_none() {
        info.hdr = hdr_from_transfer(sps.transfer);
    }
    info.frame_rate_milli = info.frame_rate_milli.or(sps.frame_rate_milli);
}

fn hdr_from_transfer(t: Option<u8>) -> Option<HdrFormat> {
    match t {
        Some(16) => Some(HdrFormat::Hdr10),
        Some(18) => Some(HdrFormat::Hlg),
        Some(1 | 4 | 5 | 6 | 7 | 11 | 12 | 13 | 14 | 15) => Some(HdrFormat::Sdr),
        _ => None,
    }
}

fn all_buffers_ready(state: &TsState) -> bool {
    if state.streams.is_empty() {
        return false;
    }
    for s in &state.streams {
        if !matches!(s.kind, Some(TrackKind::Subtitle)) && s.buffer.len() < FRAME_BUF_CAP {
            return false;
        }
    }
    true
}

async fn scan_packet(
    reader: &mut Reader<'_>,
    sync_pos: u64,
    state: &mut TsState,
    collect_payload: bool,
    parse_psi: bool,
) -> Result<bool, ProbeError> {
    let pkt = reader.read_range(sync_pos, TS_PACKET_LEN).await?;
    if pkt.len() < TS_PACKET_LEN {
        return Ok(false);
    }
    if pkt[0] != 0x47 {
        return Ok(true);
    }
    if let Some((pid, pts)) = parse_packet_pts(&pkt, None) {
        state.first_pts.entry(pid).or_insert(pts);
    }
    if parse_psi {
        parse_transport_packet(&pkt, state, collect_payload);
    }
    Ok(true)
}

fn parse_packet_pts(pkt: &[u8], _layout: Option<(u64, u64)>) -> Option<(u16, u64)> {
    if pkt.len() < 4 || pkt[0] != 0x47 {
        return None;
    }
    let pusi = pkt[1] & 0x40 != 0;
    let pid = (((pkt[1] & 0x1f) as u16) << 8) | pkt[2] as u16;
    let afc = (pkt[3] >> 4) & 0x3;
    if afc != 1 && afc != 3 {
        return None;
    }
    let mut p = 4usize;
    if afc == 3 {
        if p >= pkt.len() {
            return None;
        }
        let afl = pkt[p] as usize;
        p += 1 + afl;
    }
    if p >= pkt.len() {
        return None;
    }
    if !pusi {
        return None;
    }
    let payload = &pkt[p..];
    if payload.len() < 14 || payload[0..3] != [0, 0, 1] {
        return None;
    }
    let flags = payload[7];
    if (flags >> 6) & 3 == 0 {
        return None;
    }
    parse_pts(&payload[9..14]).map(|pts| (pid, pts))
}

fn parse_pts(b: &[u8]) -> Option<u64> {
    if b.len() < 5 {
        return None;
    }
    let pts = (((b[0] >> 1) & 0x07) as u64) << 30
        | (b[1] as u64) << 22
        | (((b[2] >> 1) & 0x7f) as u64) << 15
        | (b[3] as u64) << 7
        | ((b[4] >> 1) & 0x7f) as u64;
    Some(pts)
}

fn parse_transport_packet(pkt: &[u8], state: &mut TsState, collect_payload: bool) {
    let pusi = pkt[1] & 0x40 != 0;
    let pid = (((pkt[1] & 0x1f) as u16) << 8) | pkt[2] as u16;
    let afc = (pkt[3] >> 4) & 0x3;
    let mut p = 4usize;
    if afc == 2 || afc == 3 {
        if p >= pkt.len() {
            return;
        }
        let afl = pkt[p] as usize;
        p = p.saturating_add(1 + afl);
    }
    if (afc != 1 && afc != 3) || p >= pkt.len() {
        return;
    }
    let payload = &pkt[p..];
    let is_psi_pid = pid == 0 || state.pmt_pids.contains(&pid);
    let maybe_pmt = pusi && !payload.is_empty() && {
        let ptr = payload[0] as usize;
        let start = 1 + ptr;
        start + 1 < payload.len() && payload[start] == 0x02
    };
    if is_psi_pid || (!state.pmt_parsed && maybe_pmt) {
        if pusi {
            let ptr = payload[0] as usize;
            let start = 1 + ptr;
            if start <= payload.len() {
                state.ps.insert(pid, payload[start..].to_vec());
            }
        } else if let Some(buf) = state.ps.get_mut(&pid) {
            if buf.len() < 4096 {
                buf.extend_from_slice(payload);
            }
        }
        let sections = state.ps.get(&pid).cloned().unwrap_or_default();
        let mut consumed = 0usize;
        while consumed + 3 <= sections.len() {
            if sections[consumed] == 0xFF {
                break;
            }
            let total = 3
                + ((((sections[consumed + 1] & 0x0f) as usize) << 8)
                    | sections[consumed + 2] as usize);
            if total > 4096 || consumed + total > sections.len() {
                break;
            }
            let section = &sections[consumed..consumed + total];
            if pid == 0 && section[0] == 0x00 {
                parse_pat(section, state);
            } else if section[0] == 0x02 && (state.pmt_pids.contains(&pid) || !state.pmt_parsed) {
                parse_pmt(section, state);
            }
            consumed += total;
            if sections[consumed - 1] == 0xFF {
                break;
            }
        }
        if consumed > 0 {
            if let Some(buf) = state.ps.get_mut(&pid) {
                buf.drain(0..consumed.min(buf.len()));
            }
        }
        return;
    }

    if state.track_pids.contains(&pid) {
        if pusi {
            if payload.len() < 9 || payload[0..3] != [0, 0, 1] {
                return;
            }
            state.pes_started.insert(pid);
            let hdr_len = payload[8] as usize;
            let data_start = 9usize.saturating_add(hdr_len);
            if data_start > payload.len() {
                return;
            }
            if let Some(stream) = state.streams.iter_mut().find(|s| s.pid == pid) {
                if stream.pes_stream_id.is_none() {
                    stream.pes_stream_id = Some(payload[3]);
                }
                if stream.buffer.len() < FRAME_BUF_CAP {
                    let take =
                        (FRAME_BUF_CAP - stream.buffer.len()).min(payload.len() - data_start);
                    stream
                        .buffer
                        .extend_from_slice(&payload[data_start..data_start + take]);
                }
            }
        } else if collect_payload && state.pes_started.contains(&pid) {
            if let Some(stream) = state.streams.iter_mut().find(|s| s.pid == pid) {
                if stream.buffer.len() < FRAME_BUF_CAP {
                    let take = (FRAME_BUF_CAP - stream.buffer.len()).min(payload.len());
                    stream.buffer.extend_from_slice(&payload[..take]);
                }
            }
        }
    }
}

fn parse_pat(section: &[u8], state: &mut TsState) {
    if section.len() < 12 {
        return;
    }
    state.pat_seen = true;
    let total_minus_crc = section.len().saturating_sub(4);
    let mut p = 8usize;
    while p + 4 <= total_minus_crc {
        let program = u16::from_be_bytes([section[p], section[p + 1]]);
        let pid = ((section[p + 2] as u16 & 0x1f) << 8) | section[p + 3] as u16;
        if program != 0 {
            state.pmt_pids.insert(pid);
        }
        p += 4;
    }
}

fn parse_pmt(section: &[u8], state: &mut TsState) {
    if state.pmt_parsed || section.len() < 16 {
        return;
    }
    let total_minus_crc = section.len().saturating_sub(4);
    let program_info_len = (u16::from_be_bytes([section[10], section[11]]) & 0x0fff) as usize;
    let mut p = 12usize.saturating_add(program_info_len);
    if p > total_minus_crc {
        return;
    }
    let mut streams = Vec::new();
    while p + 5 <= total_minus_crc {
        let stream_type = section[p];
        let pid = (((section[p + 1] & 0x1f) as u16) << 8) | section[p + 2] as u16;
        let es_len = (u16::from_be_bytes([section[p + 3], section[p + 4]]) & 0x0fff) as usize;
        let desc_start = p + 5;
        let desc_end = desc_start.saturating_add(es_len).min(total_minus_crc);
        let mut stream = stream_from_type(stream_type, pid);
        if let Some(s) = stream.as_mut() {
            parse_descriptors(&section[desc_start..desc_end], s);
        }
        if let Some(s) = stream {
            if s.pid != 0x1fff {
                streams.push(s);
            }
        }
        p = desc_end;
    }
    state.pmt_parsed = true;
    state.track_pids = streams.iter().map(|s| s.pid).collect();
    state.streams = streams;
}

fn stream_from_type(stream_type: u8, pid: u16) -> Option<TsStream> {
    let (kind, codec, profile) = match stream_type {
        0x01 => (TrackKind::Video, "mpeg1video".to_string(), None),
        0x02 => (TrackKind::Video, "mpeg2video".into(), None),
        0x10 => (TrackKind::Video, "mpeg4".into(), None),
        0x1b => (TrackKind::Video, "h264".into(), None),
        0x24 => (TrackKind::Video, "hevc".into(), None),
        0xea => (TrackKind::Video, "vc1".into(), None),
        0x03 => (TrackKind::Audio, "mp3".into(), None),
        0x04 => (TrackKind::Audio, "mp2".into(), None),
        0x0f | 0x11 => (TrackKind::Audio, "aac".into(), None),
        0x81 => (TrackKind::Audio, "ac3".into(), None),
        0x84 | 0x87 => (TrackKind::Audio, "eac3".into(), None),
        0x82 | 0x8a => (TrackKind::Audio, "dts".into(), None),
        0x83 => (TrackKind::Audio, "truehd".into(), None),
        0x85 => (TrackKind::Audio, "dts".into(), Some("DTS-HD HRA".into())),
        0x86 => (TrackKind::Audio, "dts".into(), Some("DTS-HD MA".into())),
        0x90 | 0x80 => (TrackKind::Subtitle, "hdmv_pgs_subtitle".into(), None),
        0x06 => {
            return Some(TsStream {
                pid,
                stream_type,
                kind: None,
                codec: String::new(),
                language: None,
                profile: None,
                channels: None,
                dv_present: false,
                dv_config: None,
                pes_stream_id: None,
                buffer: Vec::new(),
            })
        }
        _ => return None,
    };
    Some(TsStream {
        pid,
        stream_type,
        kind: Some(kind),
        codec,
        language: None,
        profile,
        channels: None,
        dv_present: false,
        dv_config: None,
        pes_stream_id: None,
        buffer: Vec::new(),
    })
}

fn parse_descriptors(data: &[u8], stream: &mut TsStream) {
    let mut p = 0usize;
    let mut guard = 0usize;
    while p + 2 <= data.len() && guard < 64 {
        guard += 1;
        let tag = data[p];
        let len = data[p + 1] as usize;
        p += 2;
        if p + len > data.len() {
            break;
        }
        let body = &data[p..p + len];
        match tag {
            0x05 => {
                // registration_descriptor
                if body.len() >= 4 {
                    let id = &body[0..4];
                    match id {
                        b"AC-3" => {
                            stream.kind = Some(TrackKind::Audio);
                            stream.codec = "ac3".into();
                        }
                        b"EAC3" => {
                            stream.kind = Some(TrackKind::Audio);
                            stream.codec = "eac3".into();
                        }
                        b"DTS1" | b"DTS2" | b"DTS3" | b"DTSH" | b"DTSL" | b"DTSE" => {
                            stream.kind = Some(TrackKind::Audio);
                            stream.codec = "dts".into();
                        }
                        b"Opus" => {
                            stream.kind = Some(TrackKind::Audio);
                            stream.codec = "opus".into();
                        }
                        b"FLAC" => {
                            stream.kind = Some(TrackKind::Audio);
                            stream.codec = "flac".into();
                        }
                        b"DOVI" => {
                            stream.dv_present = true;
                            if body.len() >= 8 {
                                stream.dv_config = map_mp4_dv_config(&body[4..]);
                            }
                        }
                        _ => {}
                    }
                }
            }
            0x0a => {
                // ISO 639 language descriptor: 4-byte entries.
                for chunk in body.as_chunks::<4>().0 {
                    if chunk[0..3] == *b"und" {
                        continue;
                    }
                    let raw = String::from_utf8_lossy(&chunk[0..3]);
                    if let Some(lang) = normalize_language(&raw) {
                        if stream.language.is_none() {
                            stream.language = Some(lang);
                        }
                    }
                }
            }
            0x59 => {
                // DVB subtitling descriptor: 8-byte entries.
                for chunk in body.as_chunks::<8>().0 {
                    let raw = String::from_utf8_lossy(&chunk[0..3]);
                    if let Some(lang) = normalize_language(&raw) {
                        if stream.language.is_none() {
                            stream.language = Some(lang);
                        }
                    }
                }
                stream.kind = Some(TrackKind::Subtitle);
                stream.codec = "dvb_subtitle".into();
            }
            0x56 => {
                stream.kind = Some(TrackKind::Subtitle);
                stream.codec = "dvb_teletext".into();
            }
            0x6a => {
                stream.kind = Some(TrackKind::Audio);
                stream.codec = "ac3".into();
            }
            0x7a => {
                stream.kind = Some(TrackKind::Audio);
                stream.codec = "eac3".into();
            }
            0x7b => {
                stream.kind = Some(TrackKind::Audio);
                stream.codec = "dts".into();
            }
            0xb0 => {
                stream.dv_present = true;
                stream.dv_config = map_mp4_dv_config(body);
                if stream.kind.is_none() {
                    stream.kind = Some(TrackKind::Video);
                }
            }
            _ => {}
        }
        p += len;
    }
    let _ = stream.stream_type;
}

fn resolve_private_stream(s: &mut TsStream) {
    if s.kind.is_some() && !s.codec.is_empty() {
        return;
    }
    let data = s.buffer.as_slice();
    let has_adts = data
        .windows(2)
        .take(256)
        .any(|w| w[0] == 0xFF && (w[1] & 0xF0) == 0xF0);
    let has_dts = data
        .windows(4)
        .take(256)
        .any(|w| w == [0x7F, 0xFE, 0x80, 0x01]);
    let has_truehd = data
        .windows(4)
        .take(256)
        .any(|w| w == [0xF8, 0x72, 0x6F, 0xBA]);
    let has_ac3 = data.windows(2).take(256).any(|w| w == [0x0B, 0x77]);
    if s.kind.is_none() {
        if has_adts {
            s.kind = Some(TrackKind::Audio);
            s.codec = "aac".into();
        } else if has_truehd {
            s.kind = Some(TrackKind::Audio);
            s.codec = "truehd".into();
        } else if has_dts {
            s.kind = Some(TrackKind::Audio);
            s.codec = "dts".into();
        } else if has_ac3 {
            s.kind = Some(TrackKind::Audio);
            s.codec = "eac3".into();
            if analyze_audio("eac3", data, None).channels.is_none() {
                s.codec = "ac3".into();
            }
        } else if let Some(id) = s.pes_stream_id {
            if (0xC0..=0xDF).contains(&id) && s.dv_config.is_none() && !s.dv_present {
                s.kind = Some(TrackKind::Audio);
                if s.codec.is_empty() {
                    s.codec = "unknown".into();
                }
            } else if (0xE0..=0xEF).contains(&id) {
                s.kind = Some(TrackKind::Video);
                if s.codec.is_empty() {
                    s.codec = "unknown".into();
                }
            }
        }
    } else if s.codec.is_empty() {
        s.codec = "unknown".into();
    }
}

async fn find_last_pts_map(
    reader: &mut Reader<'_>,
    state: &TsState,
    target_pids: &[u16],
    total_packets: u64,
) -> Result<HashMap<u16, u64>, ProbeError> {
    let mut out: HashMap<u16, u64> = HashMap::new();
    if total_packets == 0 {
        return Ok(out);
    }
    let wanted: HashSet<u16> = target_pids.iter().copied().collect();
    let file_len = reader.file_len();
    let mut page_idx = (file_len.saturating_sub(1)) / PAGE_SIZE;
    let min_bytes_start = file_len.saturating_sub(TAIL_LIMIT);
    let min_page = min_bytes_start / PAGE_SIZE;
    let ps = state.packet_size;
    let sync_base = state.sync_base;
    loop {
        let page_start = page_idx * PAGE_SIZE;
        let page_logical_end = (page_start + PAGE_SIZE).min(file_len);
        let len = (PAGE_SIZE + ps).min(file_len.saturating_sub(page_start)) as usize;
        let buf = reader.read_range(page_start, len).await?;
        if buf.is_empty() {
            break;
        }
        let first_k = if page_start > sync_base {
            (page_start - sync_base).div_ceil(ps)
        } else {
            0
        };
        let mut page_last: HashMap<u16, u64> = HashMap::new();
        let mut k = first_k;
        while k < total_packets {
            let sync_pos = sync_base.saturating_add(k.saturating_mul(ps));
            if sync_pos >= page_logical_end {
                break;
            }
            if sync_pos < page_start {
                k += 1;
                continue;
            }
            let start = (sync_pos - page_start) as usize;
            if start + TS_PACKET_LEN > buf.len() {
                break;
            }
            let pkt = &buf[start..start + TS_PACKET_LEN];
            if pkt[0] == 0x47 {
                if let Some((pid, pts)) = parse_packet_pts(pkt, None) {
                    if wanted.contains(&pid) {
                        page_last.insert(pid, pts);
                    }
                }
            }
            k += 1;
        }
        for (pid, pts) in page_last {
            out.entry(pid).or_insert(pts);
        }
        if wanted.iter().all(|pid| out.contains_key(pid)) {
            break;
        }
        if page_idx <= min_page || page_idx == 0 {
            break;
        }
        page_idx -= 1;
    }
    Ok(out)
}
