use std::collections::HashSet;

use velox_model::library::TrackKind;
use velox_model::HdrFormat;

use crate::bitstream::{inspect_hevc_nals, length_prefixed_nals, parse_avcc, parse_hvcc, VideoSps};
use crate::codec::{
    analyze_audio, dv_profile_string, map_mp4_audio_codec, map_mp4_dv_config,
    map_mp4_subtitle_codec, map_mp4_video_codec, parse_audio_specific_config,
    parse_flac_streaminfo_channels, parse_opus_head_channels, AudioInfo,
};
use crate::language::decode_mp4_language;
use crate::reader::Reader;
use crate::{Container, ProbeData, ProbeError, TrackInfo};

#[derive(Debug, Clone, Copy)]
struct BoxRef {
    typ: [u8; 4],
    data_offset: u64,
    data_end: u64,
    next_offset: Option<u64>,
    truncated: bool,
}

#[derive(Default, Clone)]
struct SampleInfo {
    codec: Option<String>,
    profile: Option<String>,
    width: Option<u32>,
    height: Option<u32>,
    channels: Option<u32>,
    dv_signaled: bool,
    dv_config: Option<(u8, u8)>,
    transfer: Option<u8>,
    clap_width: Option<u32>,
    clap_height: Option<u32>,
    nal_length_size: usize,
    audio_config_channels: Option<u32>,
}

#[derive(Default, Clone)]
struct StblRefs {
    stts: Option<BoxRef>,
    stsc: Option<BoxRef>,
    stco: Option<BoxRef>,
    co64: Option<BoxRef>,
    stsz: Option<BoxRef>,
}

#[derive(Clone, Default)]
struct Mp4Track {
    id: u32,
    handler: [u8; 4],
    is_default: bool,
    is_forced: bool,
    language: Option<String>,
    title: Option<String>,
    tkhd_width: Option<u32>,
    tkhd_height: Option<u32>,
    rotated_90: bool,
    mdhd_timescale: u32,
    mdhd_duration: u64,
    sample: SampleInfo,
    chapter_refs: Vec<u32>,
    stbl: StblRefs,
}

#[derive(Default)]
struct Movie {
    timescale: u32,
    duration: u64,
    mehd_duration: Option<u64>,
    mvhd_seen: bool,
    tracks: Vec<Mp4Track>,
    chpl: Vec<crate::Chapter>,
    partial: bool,
}

pub(crate) async fn probe(reader: &mut Reader<'_>) -> Result<(Container, ProbeData), ProbeError> {
    let file_len = reader.file_len();
    let mut container = Container::Mp4;
    let mut movie = Movie::default();
    let mut moov_seen = false;
    let mut sidx_ms: Option<u64> = None;
    let mut offset = 0u64;
    let mut guard = 0usize;

    while offset + 8 <= file_len && guard < 4096 {
        guard += 1;
        let Some(b) = read_box(reader, offset, file_len).await? else {
            movie.partial = true;
            break;
        };
        if b.truncated {
            movie.partial = true;
        }
        match &b.typ {
            b"ftyp" => {
                let brand = reader.read_range(b.data_offset, 4).await?;
                if brand.len() == 4 && &brand[..] == b"qt  " {
                    container = Container::QuickTime;
                }
            }
            b"moov" => {
                moov_seen = true;
                parse_moov(reader, &b, &mut movie).await?;
                let duration_known =
                    movie.mehd_duration.is_some() || (movie.mvhd_seen && movie.duration > 0);
                if duration_known {
                    break;
                }
            }
            b"sidx" => {
                if let Some(ms) = parse_sidx(reader, &b).await? {
                    sidx_ms = Some(sidx_ms.map_or(ms, |cur| cur.max(ms)));
                }
                if moov_seen && sidx_ms.is_some() {
                    break;
                }
            }
            _ => {}
        }
        if b.truncated {
            break;
        }
        match b.next_offset {
            Some(n) if n > offset => offset = n,
            _ => break,
        }
    }

    if !moov_seen {
        movie.partial = true;
    }

    // Resolve duration: fragmented movie extension duration, then movie header,
    // then sidx, then the longest track duration.
    let mut duration_ms: Option<u64> = None;
    if let Some(frag) = movie.mehd_duration {
        if frag > 0 && movie.timescale > 0 {
            duration_ms = Some(((frag as u128) * 1000 / movie.timescale as u128) as u64);
        }
    }
    if duration_ms.is_none() && movie.mvhd_seen && movie.duration > 0 && movie.timescale > 0 {
        duration_ms = Some(
            ((movie.duration as u128) * 1000 / movie.timescale as u128).min(u64::MAX as u128)
                as u64,
        );
    }
    if duration_ms.is_none() {
        duration_ms = sidx_ms;
    }
    if duration_ms.is_none() {
        let mut best = 0u64;
        for t in &movie.tracks {
            if t.mdhd_timescale > 0 && t.mdhd_duration > 0 {
                let ms = ((t.mdhd_duration as u128) * 1000 / t.mdhd_timescale as u128)
                    .min(u64::MAX as u128) as u64;
                best = best.max(ms);
            }
        }
        if best > 0 {
            duration_ms = Some(best);
        }
    }

    // Find chapter track ids referenced by other tracks.
    let mut chapter_track_ids: HashSet<u32> = HashSet::new();
    for t in &movie.tracks {
        for id in &t.chapter_refs {
            chapter_track_ids.insert(*id);
        }
    }

    // Parse chapter track samples (small tables only).
    let mut chapter_from_tracks: Vec<crate::Chapter> = Vec::new();
    for t in &movie.tracks {
        if chapter_track_ids.contains(&t.id) {
            if let Some(mut chs) = parse_chapter_track(reader, t, &mut movie.partial).await? {
                chapter_from_tracks.append(&mut chs);
            }
        }
    }

    let mut data = ProbeData {
        duration_ms,
        partial: movie.partial,
        ..Default::default()
    };

    // Need shared state for first samples? Collect tracks into ProbeData first.
    let mut track_refs: Vec<(usize, Mp4Track)> = Vec::new();
    for t in movie.tracks.clone() {
        if chapter_track_ids.contains(&t.id) {
            continue;
        }
        let kind = match &t.handler {
            b"vide" => Some(TrackKind::Video),
            b"soun" => Some(TrackKind::Audio),
            b"sbtl" | b"subt" | b"text" | b"subp" => Some(TrackKind::Subtitle),
            _ => {
                if t.sample.codec.is_some() && t.sample.width.is_some() {
                    Some(TrackKind::Video)
                } else if t.sample.channels.is_some() || t.sample.audio_config_channels.is_some() {
                    Some(TrackKind::Audio)
                } else {
                    None
                }
            }
        };
        let Some(kind) = kind else {
            continue;
        };
        let mut info = TrackInfo::new(kind);
        info.language = t.language.clone();
        info.title = t.title.clone().filter(|s| is_meaningful_title(s));
        info.is_default = t.is_default;
        info.is_forced = t.is_forced;
        let mut codec = t.sample.codec.clone().unwrap_or_else(|| "unknown".into());
        let mut profile = t.sample.profile.clone();
        let mut hdr: Option<HdrFormat> = None;
        let mut width = t.sample.width;
        let mut height = t.sample.height;
        let mut channels = t.sample.channels;
        match kind {
            TrackKind::Video => {
                if let (Some(cw), Some(ch)) = (t.sample.clap_width, t.sample.clap_height) {
                    width = Some(cw);
                    height = Some(ch);
                }
                if let (Some(w), Some(h)) = (width, height) {
                    if t.rotated_90 {
                        width = Some(h);
                        height = Some(w);
                    }
                } else if let (Some(w), Some(h)) = (t.tkhd_width, t.tkhd_height) {
                    let (mut w, mut h) = (w, h);
                    if t.rotated_90 {
                        std::mem::swap(&mut w, &mut h);
                    }
                    width = Some(w);
                    height = Some(h);
                }
                if let Some(transfer) = t.sample.transfer {
                    hdr = hdr_from_transfer(Some(transfer));
                }
                if t.sample.dv_signaled || t.sample.dv_config.is_some() {
                    hdr = Some(HdrFormat::DolbyVision);
                    if let Some((p, c)) = t.sample.dv_config {
                        profile = Some(dv_profile_string(p, c));
                    } else if profile.is_none() {
                        profile = Some("Dolby Vision".into());
                    }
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
                if channels.is_none() {
                    channels = t.sample.audio_config_channels;
                }
            }
            TrackKind::Subtitle => {}
        }
        if kind == TrackKind::Video && t.sample.nal_length_size == 0 {
            // default 4 for incomplete configs
            codec = codec.clone();
        }
        info.codec = Some(codec);
        info.profile = profile;
        info.channels = channels;
        info.width = width;
        info.height = height;
        info.hdr = hdr;
        if kind == TrackKind::Video {
            info.frame_rate_milli = average_frame_rate(reader, &t);
        }
        track_refs.push((data.tracks.len(), t));
        data.tracks.push(info);
    }

    // First-sample analysis for audio profiles/atmos and HEVC DV/HDR10+.
    for (idx, t) in track_refs.clone() {
        let Some(info) = data.tracks.get(idx) else {
            continue;
        };
        let codec = info.codec.clone().unwrap_or_default();
        if info.kind == TrackKind::Audio && matches!(codec.as_str(), "truehd" | "eac3" | "dts") {
            if let Some(sample) =
                read_first_sample(reader, &t, 64 * 1024, &mut movie.partial).await?
            {
                let ch_before = data.tracks[idx].channels;
                let ainfo: AudioInfo = analyze_audio(&codec, &sample, ch_before);
                let tr = &mut data.tracks[idx];
                if tr.channels.is_none() {
                    tr.channels = ainfo.channels;
                }
                if ainfo.atmos {
                    tr.has_atmos = true;
                    tr.profile = Some("Atmos".into());
                } else if let Some(p) = ainfo.profile {
                    if !p.is_empty() {
                        tr.profile = Some(p);
                    }
                }
            }
        } else if info.kind == TrackKind::Audio && matches!(codec.as_str(), "ac3" | "eac3") {
            if data.tracks[idx].channels.is_none() {
                if let Some(sample) =
                    read_first_sample(reader, &t, 16 * 1024, &mut movie.partial).await?
                {
                    let ainfo = analyze_audio(&codec, &sample, None);
                    if data.tracks[idx].channels.is_none() {
                        data.tracks[idx].channels = ainfo.channels;
                    }
                    if codec == "eac3" && ainfo.atmos {
                        data.tracks[idx].has_atmos = true;
                        data.tracks[idx].profile = Some("Atmos".into());
                    }
                }
            }
        } else if info.kind == TrackKind::Video && codec == "hevc" {
            let need_video = data.tracks[idx].hdr != Some(HdrFormat::DolbyVision)
                || data.tracks[idx].profile.is_none();
            if need_video {
                if let Some(sample) =
                    read_first_sample(reader, &t, 16 * 1024, &mut movie.partial).await?
                {
                    let len_size = if t.sample.nal_length_size > 0 {
                        t.sample.nal_length_size
                    } else {
                        4
                    };
                    let nals =
                        if sample.starts_with(&[0, 0, 1]) || sample.starts_with(&[0, 0, 0, 1]) {
                            crate::bitstream::annexb_nals(&sample)
                        } else {
                            length_prefixed_nals(&sample, len_size)
                        };
                    let finfo = inspect_hevc_nals(&nals);
                    let tr = &mut data.tracks[idx];
                    if tr.hdr != Some(HdrFormat::DolbyVision) && finfo.dv_nal62 {
                        tr.hdr = Some(HdrFormat::DolbyVision);
                        tr.profile = Some("Dolby Vision".into());
                    }
                    tr.has_hdr10_plus |= finfo.hdr10plus;
                    if finfo.hdr10plus && tr.hdr != Some(HdrFormat::DolbyVision) {
                        tr.hdr = Some(HdrFormat::Hdr10Plus);
                    }
                    if let Some(sps) = finfo.sps {
                        if tr.profile.is_none() {
                            tr.profile = sps.profile;
                        }
                        if tr.width.is_none() {
                            tr.width = sps.width;
                        }
                        if tr.height.is_none() {
                            tr.height = sps.height;
                        }
                        if tr.hdr.is_none() {
                            tr.hdr = hdr_from_transfer(sps.transfer);
                        }
                    }
                }
            } else if data.tracks[idx].profile.is_none() {
                // Nothing else needed.
            }
        } else if info.kind == TrackKind::Subtitle {
            // Nothing beyond stsd mapping.
        }
    }

    // Cover MJPEG tracks alongside a real video track are not primary videos.
    let video_count = data
        .tracks
        .iter()
        .filter(|t| t.kind == TrackKind::Video)
        .count();
    if video_count > 1 {
        for t in data.tracks.iter_mut() {
            if t.kind == TrackKind::Video && t.codec.as_deref() == Some("mjpeg") {
                t.is_cover = true;
            }
        }
    }

    if !chapter_from_tracks.is_empty() {
        data.chapters = chapter_from_tracks;
    } else {
        data.chapters = movie.chpl;
    }
    // Keep chapter order stable.
    data.chapters.sort_by_key(|c| c.start_ms);
    // Dolby Vision with HDR10+ next to it, where the first frame is at hand.
    for (idx, t) in &track_refs {
        let Some(info) = data.tracks.get_mut(*idx) else {
            continue;
        };
        if info.codec.as_deref() != Some("hevc")
            || info.hdr != Some(HdrFormat::DolbyVision)
            || info.has_hdr10_plus
        {
            continue;
        }
        if let Some(sample) = cached_first_sample(reader, t) {
            let len_size = match t.sample.nal_length_size {
                0 => 4,
                n => n,
            };
            let nals = length_prefixed_nals(&sample, len_size);
            info.has_hdr10_plus = inspect_hevc_nals(&nals).hdr10plus;
        }
    }
    Ok((container, data))
}

fn is_meaningful_title(s: &str) -> bool {
    let t = s.trim().trim_matches('\0');
    if t.is_empty() {
        return false;
    }
    let lower = t.to_ascii_lowercase();
    !matches!(
        lower.as_str(),
        "soundhandler"
            | "videohandler"
            | "subtitlehandler"
            | "datahandler"
            | "closedcaptionhandler"
            | "core media audio"
            | "core media video"
            | "apple sound media handler"
            | "apple video media handler"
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

async fn read_box(
    reader: &mut Reader<'_>,
    offset: u64,
    parent_end: u64,
) -> Result<Option<BoxRef>, ProbeError> {
    let limit = parent_end.min(reader.file_len());
    if offset + 8 > limit {
        return Ok(None);
    }
    let hdr = reader.read_range(offset, 8).await?;
    if hdr.len() < 8 {
        return Ok(None);
    }
    let typ = [hdr[4], hdr[5], hdr[6], hdr[7]];
    let size32 = u32::from_be_bytes([hdr[0], hdr[1], hdr[2], hdr[3]]) as u64;
    let (size, header_len) = if size32 == 1 {
        let ext = reader.read_range(offset + 8, 8).await?;
        if ext.len() < 8 {
            return Ok(None);
        }
        let s = u64::from_be_bytes([
            ext[0], ext[1], ext[2], ext[3], ext[4], ext[5], ext[6], ext[7],
        ]);
        (s, 16u64)
    } else if size32 == 0 {
        (limit.saturating_sub(offset), 8u64)
    } else {
        (size32, 8u64)
    };
    if size < header_len {
        return Ok(None);
    }
    let data_offset = offset.saturating_add(header_len);
    let declared_end = data_offset.checked_add(size.saturating_sub(header_len));
    let Some(declared_end) = declared_end else {
        return Ok(None);
    };
    if declared_end < data_offset {
        return Ok(None);
    }
    let data_end = declared_end.min(limit);
    let truncated = declared_end > limit;
    let next_offset = if declared_end > offset && declared_end <= limit {
        Some(declared_end)
    } else if truncated {
        None
    } else {
        Some(declared_end)
    };
    Ok(Some(BoxRef {
        typ,
        data_offset,
        data_end,
        next_offset,
        truncated,
    }))
}

async fn parse_moov(
    reader: &mut Reader<'_>,
    moov: &BoxRef,
    movie: &mut Movie,
) -> Result<(), ProbeError> {
    let mut offset = moov.data_offset;
    let mut guard = 0usize;
    while offset < moov.data_end && guard < 4096 {
        guard += 1;
        let Some(b) = read_box(reader, offset, moov.data_end).await? else {
            movie.partial = true;
            break;
        };
        if b.truncated {
            movie.partial = true;
        }
        match &b.typ {
            b"mvhd" => parse_mvhd(reader, &b, movie).await?,
            b"trak" => {
                if let Some(t) = parse_trak(reader, &b, movie).await? {
                    movie.tracks.push(t);
                }
            }
            b"mvex" => parse_mvex(reader, &b, movie).await?,
            b"udta" => parse_movie_udta(reader, &b, movie).await?,
            _ => {}
        }
        match b.next_offset {
            Some(n) if n > offset => offset = n,
            _ => break,
        }
    }
    Ok(())
}

async fn parse_mvhd(
    reader: &mut Reader<'_>,
    b: &BoxRef,
    movie: &mut Movie,
) -> Result<(), ProbeError> {
    let body = reader.read_range(b.data_offset, 40).await?;
    if body.len() < 20 {
        movie.partial = true;
        return Ok(());
    }
    movie.mvhd_seen = true;
    let version = body[0];
    if version == 1 {
        if body.len() < 32 {
            movie.partial = true;
            return Ok(());
        }
        movie.timescale = u32::from_be_bytes([body[20], body[21], body[22], body[23]]);
        movie.duration = u64::from_be_bytes([
            body[24], body[25], body[26], body[27], body[28], body[29], body[30], body[31],
        ]);
    } else {
        movie.timescale = u32::from_be_bytes([body[12], body[13], body[14], body[15]]);
        movie.duration = u32::from_be_bytes([body[16], body[17], body[18], body[19]]) as u64;
    }
    Ok(())
}

async fn parse_mvex(
    reader: &mut Reader<'_>,
    b: &BoxRef,
    movie: &mut Movie,
) -> Result<(), ProbeError> {
    let mut offset = b.data_offset;
    let mut guard = 0usize;
    while offset < b.data_end && guard < 256 {
        guard += 1;
        let Some(ch) = read_box(reader, offset, b.data_end).await? else {
            break;
        };
        if &ch.typ == b"mehd" {
            let body = reader.read_range(ch.data_offset, 12).await?;
            if body.len() >= 8 {
                let v = body[0];
                let dur = if v == 1 {
                    if body.len() >= 12 {
                        u64::from_be_bytes([
                            body[4], body[5], body[6], body[7], body[8], body[9], body[10],
                            body[11],
                        ])
                    } else {
                        continue;
                    }
                } else {
                    u32::from_be_bytes([body[4], body[5], body[6], body[7]]) as u64
                };
                movie.mehd_duration = Some(dur);
            }
        }
        match ch.next_offset {
            Some(n) if n > offset => offset = n,
            _ => break,
        }
    }
    Ok(())
}

async fn parse_movie_udta(
    reader: &mut Reader<'_>,
    b: &BoxRef,
    movie: &mut Movie,
) -> Result<(), ProbeError> {
    let mut offset = b.data_offset;
    let mut guard = 0usize;
    while offset < b.data_end && guard < 512 {
        guard += 1;
        let Some(ch) = read_box(reader, offset, b.data_end).await? else {
            break;
        };
        if &ch.typ == b"chpl" {
            let body = reader
                .read_range(
                    ch.data_offset,
                    (ch.data_end - ch.data_offset).min(128 * 1024) as usize,
                )
                .await?;
            if let Some(chapters) = parse_chpl(&body) {
                if !chapters.is_empty() {
                    movie.chpl = chapters;
                }
            }
        }
        match ch.next_offset {
            Some(n) if n > offset => offset = n,
            _ => break,
        }
    }
    Ok(())
}

fn parse_chpl(data: &[u8]) -> Option<Vec<crate::Chapter>> {
    if data.len() < 9 {
        return None;
    }
    // FullBox (version + 24-bit flags), 32-bit reserved, 8-bit entry count.
    let count = data[8] as usize;
    let mut pos = 9usize;
    let mut out = Vec::new();
    for _ in 0..count.min(512) {
        if pos + 9 > data.len() {
            break;
        }
        let start = u64::from_be_bytes([
            data[pos],
            data[pos + 1],
            data[pos + 2],
            data[pos + 3],
            data[pos + 4],
            data[pos + 5],
            data[pos + 6],
            data[pos + 7],
        ]);
        pos += 8;
        let len = data[pos] as usize;
        pos += 1;
        if pos + len > data.len() {
            break;
        }
        let title = String::from_utf8_lossy(&data[pos..pos + len])
            .trim_matches('\0')
            .trim()
            .to_string();
        pos += len;
        out.push(crate::Chapter {
            start_ms: start / 10_000,
            title: if title.is_empty() { None } else { Some(title) },
        });
    }
    Some(out)
}

async fn parse_sidx(reader: &mut Reader<'_>, b: &BoxRef) -> Result<Option<u64>, ProbeError> {
    let head = reader.read_range(b.data_offset, 32).await?;
    if head.len() < 32 {
        return Ok(None);
    }
    let version = head[0];
    let timescale = u32::from_be_bytes([head[8], head[9], head[10], head[11]]);
    if timescale == 0 {
        return Ok(None);
    }
    let (earliest, first_offset_len_off) = if version == 1 {
        let earliest = u64::from_be_bytes([
            head[12], head[13], head[14], head[15], head[16], head[17], head[18], head[19],
        ]);
        (earliest, 28usize)
    } else {
        let earliest = u32::from_be_bytes([head[12], head[13], head[14], head[15]]) as u64;
        (earliest, 24usize)
    };
    let _ = first_offset_len_off;
    let entries_start_in_head = if version == 1 { 32usize } else { 24usize };
    // Reference count is the last 2 bytes before the entries.
    let ref_count_off = if version == 1 { 30usize } else { 22usize };
    let ref_count = u16::from_be_bytes([head[ref_count_off], head[ref_count_off + 1]]) as usize;
    let mut total: u128 = earliest as u128;
    let entries_abs = b.data_offset + entries_start_in_head as u64;
    let mut idx = 0usize;
    while idx < ref_count && idx < 100_000 {
        let take = (ref_count - idx).min(256);
        let bytes = reader
            .read_range(entries_abs + (idx as u64) * 12, take * 12)
            .await?;
        if bytes.len() < take * 12 {
            break;
        }
        for i in 0..take {
            let off = i * 12;
            let dur = u32::from_be_bytes([
                bytes[off + 4],
                bytes[off + 5],
                bytes[off + 6],
                bytes[off + 7],
            ]) as u128;
            total = total.saturating_add(dur);
        }
        idx += take;
    }
    let ms = (total * 1000 / timescale as u128).min(u64::MAX as u128) as u64;
    Ok(Some(ms))
}

async fn parse_trak(
    reader: &mut Reader<'_>,
    trak: &BoxRef,
    movie: &mut Movie,
) -> Result<Option<Mp4Track>, ProbeError> {
    let mut track = Mp4Track::default();
    let mut offset = trak.data_offset;
    let mut guard = 0usize;
    while offset < trak.data_end && guard < 512 {
        guard += 1;
        let Some(b) = read_box(reader, offset, trak.data_end).await? else {
            movie.partial = true;
            break;
        };
        if b.truncated {
            movie.partial = true;
        }
        match &b.typ {
            b"tkhd" => parse_tkhd(reader, &b, &mut track, movie).await?,
            b"tref" => parse_tref(reader, &b, &mut track).await?,
            b"mdia" => parse_mdia(reader, &b, &mut track, movie).await?,
            b"udta" => parse_track_udta(reader, &b, &mut track).await?,
            _ => {}
        }
        match b.next_offset {
            Some(n) if n > offset => offset = n,
            _ => break,
        }
    }
    if track.id == 0 {
        Ok(None)
    } else {
        Ok(Some(track))
    }
}

async fn parse_tkhd(
    reader: &mut Reader<'_>,
    b: &BoxRef,
    track: &mut Mp4Track,
    movie: &mut Movie,
) -> Result<(), ProbeError> {
    let max_len = (b.data_end.saturating_sub(b.data_offset)).min(104) as usize;
    let body = reader.read_range(b.data_offset, max_len).await?;
    if body.len() < 84 {
        movie.partial = true;
        return Ok(());
    }
    let version = body[0];
    let flags = ((body[1] as u32) << 16) | ((body[2] as u32) << 8) | body[3] as u32;
    track.is_default = flags & 1 != 0;
    let (track_id_off, matrix_off) = if version == 1 {
        (20usize, 52usize)
    } else {
        (12usize, 40usize)
    };
    if body.len() < matrix_off + 36 + 8 {
        movie.partial = true;
        return Ok(());
    }
    track.id = u32::from_be_bytes([
        body[track_id_off],
        body[track_id_off + 1],
        body[track_id_off + 2],
        body[track_id_off + 3],
    ]);
    let a = i32::from_be_bytes([
        body[matrix_off],
        body[matrix_off + 1],
        body[matrix_off + 2],
        body[matrix_off + 3],
    ]);
    let bval = i32::from_be_bytes([
        body[matrix_off + 4],
        body[matrix_off + 5],
        body[matrix_off + 6],
        body[matrix_off + 7],
    ]);
    let c = i32::from_be_bytes([
        body[matrix_off + 12],
        body[matrix_off + 13],
        body[matrix_off + 14],
        body[matrix_off + 15],
    ]);
    let d = i32::from_be_bytes([
        body[matrix_off + 16],
        body[matrix_off + 17],
        body[matrix_off + 18],
        body[matrix_off + 19],
    ]);
    track.rotated_90 = a == 0 && d == 0 && (bval != 0 || c != 0);
    let w = u32::from_be_bytes([
        body[matrix_off + 36],
        body[matrix_off + 37],
        body[matrix_off + 38],
        body[matrix_off + 39],
    ]);
    let h = u32::from_be_bytes([
        body[matrix_off + 40],
        body[matrix_off + 41],
        body[matrix_off + 42],
        body[matrix_off + 43],
    ]);
    track.tkhd_width = (w > 0).then(|| ((w as u64 + 0x8000) >> 16) as u32);
    track.tkhd_height = (h > 0).then(|| ((h as u64 + 0x8000) >> 16) as u32);
    Ok(())
}

async fn parse_tref(
    reader: &mut Reader<'_>,
    b: &BoxRef,
    track: &mut Mp4Track,
) -> Result<(), ProbeError> {
    let mut offset = b.data_offset;
    let mut guard = 0usize;
    while offset < b.data_end && guard < 32 {
        guard += 1;
        let Some(ch) = read_box(reader, offset, b.data_end).await? else {
            break;
        };
        if &ch.typ == b"chap" {
            let body = reader
                .read_range(
                    ch.data_offset,
                    (ch.data_end - ch.data_offset).min(64) as usize,
                )
                .await?;
            for chunk in body.as_chunks::<4>().0 {
                track
                    .chapter_refs
                    .push(u32::from_be_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]));
            }
        }
        match ch.next_offset {
            Some(n) if n > offset => offset = n,
            _ => break,
        }
    }
    Ok(())
}

async fn parse_mdia(
    reader: &mut Reader<'_>,
    b: &BoxRef,
    track: &mut Mp4Track,
    movie: &mut Movie,
) -> Result<(), ProbeError> {
    let mut offset = b.data_offset;
    let mut guard = 0usize;
    while offset < b.data_end && guard < 128 {
        guard += 1;
        let Some(ch) = read_box(reader, offset, b.data_end).await? else {
            movie.partial = true;
            break;
        };
        if ch.truncated {
            movie.partial = true;
        }
        match &ch.typ {
            b"mdhd" => parse_mdhd(reader, &ch, track, movie).await?,
            b"hdlr" => {
                let body = reader.read_range(ch.data_offset, 12).await?;
                if body.len() >= 12 {
                    track.handler = [body[8], body[9], body[10], body[11]];
                }
            }
            b"minf" => parse_minf(reader, &ch, track, movie).await?,
            _ => {}
        }
        match ch.next_offset {
            Some(n) if n > offset => offset = n,
            _ => break,
        }
    }
    Ok(())
}

async fn parse_mdhd(
    reader: &mut Reader<'_>,
    b: &BoxRef,
    track: &mut Mp4Track,
    movie: &mut Movie,
) -> Result<(), ProbeError> {
    let body = reader.read_range(b.data_offset, 44).await?;
    if body.len() < 24 {
        movie.partial = true;
        return Ok(());
    }
    let version = body[0];
    let (timescale_off, duration_off, lang_off) = if version == 1 {
        (20usize, 24usize, 32usize)
    } else {
        (12usize, 16usize, 20usize)
    };
    if body.len() < lang_off + 2 {
        movie.partial = true;
        return Ok(());
    }
    track.mdhd_timescale = u32::from_be_bytes([
        body[timescale_off],
        body[timescale_off + 1],
        body[timescale_off + 2],
        body[timescale_off + 3],
    ]);
    track.mdhd_duration = if version == 1 {
        if body.len() < duration_off + 8 {
            movie.partial = true;
            0
        } else {
            u64::from_be_bytes([
                body[duration_off],
                body[duration_off + 1],
                body[duration_off + 2],
                body[duration_off + 3],
                body[duration_off + 4],
                body[duration_off + 5],
                body[duration_off + 6],
                body[duration_off + 7],
            ])
        }
    } else {
        u32::from_be_bytes([
            body[duration_off],
            body[duration_off + 1],
            body[duration_off + 2],
            body[duration_off + 3],
        ]) as u64
    };
    let packed = u16::from_be_bytes([body[lang_off], body[lang_off + 1]]);
    track.language = decode_mp4_language(packed);
    Ok(())
}

async fn parse_minf(
    reader: &mut Reader<'_>,
    b: &BoxRef,
    track: &mut Mp4Track,
    movie: &mut Movie,
) -> Result<(), ProbeError> {
    let mut offset = b.data_offset;
    let mut guard = 0usize;
    while offset < b.data_end && guard < 64 {
        guard += 1;
        let Some(ch) = read_box(reader, offset, b.data_end).await? else {
            movie.partial = true;
            break;
        };
        if &ch.typ == b"stbl" {
            parse_stbl(reader, &ch, track, movie).await?;
        }
        match ch.next_offset {
            Some(n) if n > offset => offset = n,
            _ => break,
        }
    }
    Ok(())
}

async fn parse_stbl(
    reader: &mut Reader<'_>,
    stbl: &BoxRef,
    track: &mut Mp4Track,
    movie: &mut Movie,
) -> Result<(), ProbeError> {
    let mut offset = stbl.data_offset;
    let mut guard = 0usize;
    while offset < stbl.data_end && guard < 256 {
        guard += 1;
        let Some(b) = read_box(reader, offset, stbl.data_end).await? else {
            movie.partial = true;
            break;
        };
        if b.truncated {
            movie.partial = true;
        }
        match &b.typ {
            b"stsd" => {
                track.sample = parse_stsd(reader, &b, movie).await?;
            }
            b"stts" => track.stbl.stts = Some(b),
            b"stsc" => track.stbl.stsc = Some(b),
            b"stco" => track.stbl.stco = Some(b),
            b"co64" => track.stbl.co64 = Some(b),
            b"stsz" => track.stbl.stsz = Some(b),
            _ => {}
        }
        match b.next_offset {
            Some(n) if n > offset => offset = n,
            _ => break,
        }
    }
    Ok(())
}

async fn parse_stsd(
    reader: &mut Reader<'_>,
    b: &BoxRef,
    movie: &mut Movie,
) -> Result<SampleInfo, ProbeError> {
    let size = (b.data_end - b.data_offset).min(256 * 1024) as usize;
    if size < 8 {
        return Ok(SampleInfo::default());
    }
    let data = reader.read_range(b.data_offset, size).await?;
    if data.len() < 16 {
        movie.partial = true;
        return Ok(SampleInfo::default());
    }
    let entry_count = u32::from_be_bytes([data[4], data[5], data[6], data[7]]) as usize;
    let mut pos = 8usize;
    let mut info = SampleInfo::default();
    for entry_idx in 0..entry_count.min(8) {
        if pos + 8 > data.len() {
            break;
        }
        let esize =
            u32::from_be_bytes([data[pos], data[pos + 1], data[pos + 2], data[pos + 3]]) as usize;
        if esize < 8 || pos + esize > data.len() {
            break;
        }
        let entry_type = [data[pos + 4], data[pos + 5], data[pos + 6], data[pos + 7]];
        let payload = pos + 8;
        let entry_end = pos + esize;
        if entry_idx == 0 {
            parse_sample_entry(&data[payload..entry_end], entry_type, &mut info);
        }
        pos = entry_end;
    }
    Ok(info)
}

fn parse_sample_entry(payload: &[u8], entry_type: [u8; 4], info: &mut SampleInfo) {
    let ty = String::from_utf8_lossy(&entry_type).to_ascii_lowercase();
    if matches!(
        ty.as_str(),
        "avc1"
            | "avc3"
            | "hvc1"
            | "hev1"
            | "dvhe"
            | "dvh1"
            | "av01"
            | "vp09"
            | "vp08"
            | "mp4v"
            | "mp2v"
            | "m2v1"
            | "vc-1"
            | "wvc1"
            | "jpeg"
            | "mjpa"
            | "mjpb"
    ) {
        let (codec, dv) = map_mp4_video_codec(&entry_type);
        info.codec = Some(codec);
        info.dv_signaled = dv;
        if payload.len() >= 78 {
            info.width = Some(u16::from_be_bytes([payload[24], payload[25]]) as u32);
            info.height = Some(u16::from_be_bytes([payload[26], payload[27]]) as u32);
            parse_sample_children(&payload[78..], info, 0);
        }
    } else if matches!(
        ty.as_str(),
        "mp4a"
            | "ac-3"
            | "ec-3"
            | "dtsc"
            | "dtse"
            | "dtsh"
            | "dtsl"
            | "dtsx"
            | "opus"
            | "flac"
            | "alac"
            | "lpcm"
            | "ipcm"
            | "sowt"
            | "twos"
            | "raw "
    ) {
        info.codec = Some(map_mp4_audio_codec(&entry_type));
        if payload.len() >= 28 {
            let channels = u16::from_be_bytes([payload[16], payload[17]]);
            if channels > 0 {
                info.channels = Some(channels as u32);
            }
            let version = u16::from_be_bytes([payload[8], payload[9]]);
            let extra = match version {
                1 => 16usize,
                2 => 36usize,
                _ => 0usize,
            };
            let child_start = 28usize + extra;
            if payload.len() > child_start {
                parse_sample_children(&payload[child_start..], info, 0);
            }
        }
    } else if matches!(ty.as_str(), "tx3g" | "wvtt" | "text" | "stpp") {
        info.codec = Some(map_mp4_subtitle_codec(&entry_type));
    } else {
        info.codec = Some(if ty.trim().is_empty() {
            "unknown".to_string()
        } else {
            ty
        });
    }
}

fn parse_sample_children(mut data: &[u8], info: &mut SampleInfo, depth: usize) {
    if depth > 8 {
        return;
    }
    let mut guard = 0usize;
    while data.len() >= 8 && guard < 256 {
        guard += 1;
        let size = u32::from_be_bytes([data[0], data[1], data[2], data[3]]) as usize;
        let typ = [data[4], data[5], data[6], data[7]];
        let (body, next) = if size == 0 {
            (&data[8..], data.len())
        } else if size == 1 {
            if data.len() < 16 {
                break;
            }
            let sz = u64::from_be_bytes([
                data[8], data[9], data[10], data[11], data[12], data[13], data[14], data[15],
            ]) as usize;
            if sz < 16 || sz > data.len() {
                break;
            }
            (&data[16..sz], sz)
        } else {
            if size < 8 || size > data.len() {
                break;
            }
            (&data[8..size], size)
        };
        match &typ {
            b"avcC" => {
                if let Some(sps) = parse_avcc(body) {
                    apply_video_sps(info, sps);
                }
                if body.len() >= 5 {
                    info.nal_length_size = (body[4] & 3) as usize + 1;
                }
            }
            b"hvcC" => {
                if let Some(sps) = parse_hvcc(body) {
                    apply_video_sps(info, sps);
                }
                if body.len() >= 22 {
                    info.nal_length_size = (body[21] & 3) as usize + 1;
                }
            }
            b"colr" => {
                if body.len() >= 8 {
                    let kind = &body[0..4];
                    if kind == b"nclx" || kind == b"nclc" {
                        let t = u16::from_be_bytes([body[6], body[7]]);
                        if t <= 255 {
                            info.transfer = Some(t as u8);
                        }
                    }
                }
            }
            b"dvcC" | b"dvvC" => {
                info.dv_signaled = true;
                if let Some(pc) = map_mp4_dv_config(body) {
                    info.dv_config = Some(pc);
                }
            }
            b"clap" => {
                if body.len() >= 16 {
                    let wn = u32::from_be_bytes([body[0], body[1], body[2], body[3]]);
                    let wd = u32::from_be_bytes([body[4], body[5], body[6], body[7]]);
                    let hn = u32::from_be_bytes([body[8], body[9], body[10], body[11]]);
                    let hd = u32::from_be_bytes([body[12], body[13], body[14], body[15]]);
                    if wd > 0 && hd > 0 {
                        let w = ((wn as u64 + wd as u64 / 2) / wd as u64) as u32;
                        let h = ((hn as u64 + hd as u64 / 2) / hd as u64) as u32;
                        if w > 0 && h > 0 {
                            info.clap_width = Some(w);
                            info.clap_height = Some(h);
                        }
                    }
                }
            }
            b"esds" => {
                if info.audio_config_channels.is_none() {
                    if let Some(ch) = parse_esds_channels(body) {
                        info.audio_config_channels = Some(ch);
                    }
                }
            }
            b"dac3" => {
                if let Some(ch) = parse_dac3_channels(body) {
                    if info.channels.is_none() {
                        info.channels = Some(ch);
                    }
                }
            }
            b"dec3" => {
                if let Some(ch) = parse_dec3_channels(body) {
                    if info.channels.is_none() {
                        info.channels = Some(ch);
                    }
                }
            }
            b"dOps" => {
                if let Some(ch) = parse_opus_head_channels(body) {
                    if info.channels.is_none() {
                        info.channels = Some(ch);
                    }
                }
            }
            b"dfLa" => {
                if body.len() >= 4 {
                    if let Some(ch) = parse_flac_streaminfo_channels(&body[4..]) {
                        if info.channels.is_none() {
                            info.channels = Some(ch);
                        }
                    }
                }
            }
            b"wave" => {
                parse_sample_children(body, info, depth + 1);
            }
            _ => {}
        }
        if next == 0 || next > data.len() {
            break;
        }
        data = &data[next..];
    }
}

fn apply_video_sps(info: &mut SampleInfo, sps: VideoSps) {
    if info.profile.is_none() {
        info.profile = sps.profile;
    }
    if info.width.is_none() {
        info.width = sps.width;
    }
    if info.height.is_none() {
        info.height = sps.height;
    }
    if info.transfer.is_none() {
        info.transfer = sps.transfer;
    }
}

fn parse_descriptor_len(data: &[u8], pos: &mut usize) -> Option<usize> {
    let mut len = 0usize;
    for _ in 0..4 {
        let b = *data.get(*pos)?;
        *pos += 1;
        len = (len << 7) | (b & 0x7f) as usize;
        if b & 0x80 == 0 {
            return Some(len);
        }
    }
    None
}

fn parse_esds_channels(data: &[u8]) -> Option<u32> {
    if data.len() < 5 {
        return None;
    }
    let mut pos = 4usize;
    scan_esds(data, &mut pos, data.len(), 0)
}

fn scan_esds(data: &[u8], pos: &mut usize, end: usize, depth: usize) -> Option<u32> {
    if depth > 8 {
        return None;
    }
    let end = end.min(data.len());
    let mut guard = 0usize;
    while *pos + 2 <= end && guard < 64 {
        guard += 1;
        let tag = data[*pos];
        *pos += 1;
        let len = parse_descriptor_len(data, pos)?;
        if *pos > end {
            return None;
        }
        let body_start = *pos;
        if body_start > end {
            return None;
        }
        let body_end = body_start.checked_add(len)?.min(end);
        match tag {
            0x03 => {
                // ES_Descriptor
                if body_start + 3 <= body_end {
                    let flags = data[body_start + 2];
                    let mut sub = body_start + 3;
                    if flags & 0x80 != 0 {
                        sub += 2;
                    }
                    if flags & 0x40 != 0 && sub < body_end {
                        let url_len = data[sub] as usize;
                        sub += 1 + url_len;
                    }
                    if flags & 0x20 != 0 {
                        sub += 2;
                    }
                    if sub <= body_end {
                        let mut p = sub;
                        if let Some(ch) = scan_esds(data, &mut p, body_end, depth + 1) {
                            return Some(ch);
                        }
                    }
                }
            }
            0x04 => {
                // DecoderConfigDescriptor: objectType(1) + streamType(1) +
                // bufferSize(3) + maxBitrate(4) + avgBitrate(4) = 13 bytes.
                let sub = body_start + 13;
                if sub <= body_end {
                    let mut p = sub;
                    if let Some(ch) = scan_esds(data, &mut p, body_end, depth + 1) {
                        return Some(ch);
                    }
                }
            }
            0x05 => {
                if let Some(ch) = parse_audio_specific_config(&data[body_start..body_end]) {
                    return Some(ch);
                }
            }
            _ => {}
        }
        *pos = body_end;
    }
    None
}

fn parse_dac3_channels(data: &[u8]) -> Option<u32> {
    for skip in [0usize, 4] {
        if data.len() >= skip + 3 {
            let mut br = crate::bitstream::BitReader::new(&data[skip..]);
            let _fscod = br.read_bits(2)?;
            let _bsid = br.read_bits(5)?;
            let _bsmod = br.read_bits(3)?;
            let acmod = br.read_bits(3)?;
            let lfeon = br.read_bit()? != 0;
            return Some(acmod_channels(acmod, lfeon));
        }
    }
    None
}

fn parse_dec3_channels(data: &[u8]) -> Option<u32> {
    for skip in [0usize, 4] {
        if data.len() >= skip + 4 {
            let mut br = crate::bitstream::BitReader::new(&data[skip..]);
            let _data_rate = br.read_bits(13)?;
            let _num_ind = br.read_bits(3)?;
            let _fscod = br.read_bits(2)?;
            let _bsid = br.read_bits(5)?;
            let _bsmod = br.read_bits(3)?;
            let acmod = br.read_bits(3)?;
            let lfeon = br.read_bit()? != 0;
            return Some(acmod_channels(acmod, lfeon));
        }
    }
    None
}

fn acmod_channels(acmod: u32, lfeon: bool) -> u32 {
    let base = match acmod {
        0 => 2,
        1 => 1,
        2 => 2,
        3 => 3,
        4 => 3,
        5 => 4,
        6 => 4,
        7 => 5,
        _ => 2,
    };
    base + if lfeon { 1 } else { 0 }
}

async fn parse_track_udta(
    reader: &mut Reader<'_>,
    b: &BoxRef,
    track: &mut Mp4Track,
) -> Result<(), ProbeError> {
    let mut offset = b.data_offset;
    let mut guard = 0usize;
    while offset < b.data_end && guard < 64 {
        guard += 1;
        let Some(ch) = read_box(reader, offset, b.data_end).await? else {
            break;
        };
        match &ch.typ {
            b"name" => {
                let body = reader
                    .read_range(
                        ch.data_offset,
                        (ch.data_end - ch.data_offset).min(512) as usize,
                    )
                    .await?;
                if let Ok(s) = std::str::from_utf8(&body) {
                    let t = s.trim_matches('\0').trim();
                    if is_meaningful_title(t) {
                        track.title = Some(t.to_string());
                    }
                }
            }
            b"kind" => {
                let body = reader
                    .read_range(
                        ch.data_offset,
                        (ch.data_end - ch.data_offset).min(256) as usize,
                    )
                    .await?;
                let s = String::from_utf8_lossy(&body);
                if s.contains("forced-subtitle") || s.contains("forced_subtitle") {
                    track.is_forced = true;
                }
            }
            b"meta" => {
                read_meta_title(reader, &ch, &mut track.title).await?;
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

async fn read_meta_title(
    reader: &mut Reader<'_>,
    meta: &BoxRef,
    title: &mut Option<String>,
) -> Result<(), ProbeError> {
    // meta is a FullBox: 4 bytes version/flags before children.
    let start = meta.data_offset + 4;
    if start >= meta.data_end {
        return Ok(());
    }
    let mut offset = start;
    let mut guard = 0usize;
    while offset < meta.data_end && guard < 64 {
        guard += 1;
        let Some(ch) = read_box(reader, offset, meta.data_end).await? else {
            break;
        };
        if &ch.typ == b"ilst" {
            let mut item_off = ch.data_offset;
            let mut g = 0usize;
            while item_off < ch.data_end && g < 64 {
                g += 1;
                let Some(item) = read_box(reader, item_off, ch.data_end).await? else {
                    break;
                };
                if &item.typ == b"\xA9nam" || &item.typ == b"name" {
                    let mut data_off = item.data_offset;
                    let mut dg = 0usize;
                    while data_off < item.data_end && dg < 8 {
                        dg += 1;
                        let Some(db) = read_box(reader, data_off, item.data_end).await? else {
                            break;
                        };
                        if &db.typ == b"data" {
                            let body = reader
                                .read_range(
                                    db.data_offset,
                                    (db.data_end - db.data_offset).min(1024) as usize,
                                )
                                .await?;
                            if body.len() > 8 {
                                let s = String::from_utf8_lossy(&body[8..]);
                                let t = s.trim_matches('\0').trim();
                                if is_meaningful_title(t) {
                                    *title = Some(t.to_string());
                                }
                            }
                        }
                        match db.next_offset {
                            Some(n) if n > data_off => data_off = n,
                            _ => break,
                        }
                    }
                }
                match item.next_offset {
                    Some(n) if n > item_off => item_off = n,
                    _ => break,
                }
            }
        }
        match ch.next_offset {
            Some(n) if n > offset => offset = n,
            _ => break,
        }
    }
    Ok(())
}

/// Frames per second over the whole track, from the sample durations when
/// they are already here and from the sample count otherwise. Reads nothing.
fn average_frame_rate(reader: &Reader<'_>, track: &Mp4Track) -> Option<u32> {
    let timescale = u128::from(track.mdhd_timescale);
    let be32 = |b: &[u8]| u128::from(u32::from_be_bytes([b[0], b[1], b[2], b[3]]));
    let durations = track.stbl.stts.and_then(|stts| {
        let head = reader.cached(stts.data_offset, 8);
        let entries = usize::try_from(be32(head.get(4..8)?)).ok()?;
        let len = entries.checked_mul(8).filter(|len| *len <= 512 * 1024)?;
        let body = reader.cached(stts.data_offset + 8, len);
        (body.len() == len).then(|| {
            body.as_chunks::<8>()
                .0
                .iter()
                .fold((0, 0), |(frames, ticks), e| {
                    let n = be32(&e[..4]);
                    (frames + n, ticks + n * be32(&e[4..]))
                })
        })
    });
    let (frames, ticks) = match durations {
        Some(found) => found,
        None => {
            let head = reader.cached(track.stbl.stsz?.data_offset, 12);
            (be32(head.get(8..12)?), u128::from(track.mdhd_duration))
        }
    };
    if frames == 0 || ticks == 0 {
        return None;
    }
    u32::try_from((frames * timescale * 1000 + ticks / 2) / ticks).ok()
}

/// The start of the first sample, only when it has already been read.
fn cached_first_sample(reader: &Reader<'_>, track: &Mp4Track) -> Option<Vec<u8>> {
    let be = |b: &[u8]| b.iter().fold(0u64, |v, byte| (v << 8) | u64::from(*byte));
    let offset = if let Some(co64) = track.stbl.co64 {
        be(reader.cached(co64.data_offset, 16).get(8..16)?)
    } else {
        be(reader.cached(track.stbl.stco?.data_offset, 12).get(8..12)?)
    };
    let sample = reader.cached(offset, 16 * 1024);
    (!sample.is_empty()).then_some(sample)
}

async fn read_first_sample(
    reader: &mut Reader<'_>,
    track: &Mp4Track,
    cap: usize,
    partial: &mut bool,
) -> Result<Option<Vec<u8>>, ProbeError> {
    let Some(stsz) = track.stbl.stsz else {
        return Ok(None);
    };
    let head = reader.read_range(stsz.data_offset, 16).await?;
    if head.len() < 12 {
        *partial = true;
        return Ok(None);
    }
    let uniform = u32::from_be_bytes([head[4], head[5], head[6], head[7]]);
    let count = u32::from_be_bytes([head[8], head[9], head[10], head[11]]);
    if count == 0 {
        return Ok(None);
    }
    let first_size = if uniform != 0 {
        uniform
    } else {
        if head.len() < 16 {
            return Ok(None);
        }
        u32::from_be_bytes([head[12], head[13], head[14], head[15]])
    };
    if first_size == 0 {
        return Ok(None);
    }
    let offset = if let Some(co64) = track.stbl.co64 {
        let b = reader.read_range(co64.data_offset, 16).await?;
        if b.len() < 16 {
            *partial = true;
            return Ok(None);
        }
        u64::from_be_bytes([b[8], b[9], b[10], b[11], b[12], b[13], b[14], b[15]])
    } else if let Some(stco) = track.stbl.stco {
        let b = reader.read_range(stco.data_offset, 12).await?;
        if b.len() < 12 {
            *partial = true;
            return Ok(None);
        }
        u32::from_be_bytes([b[8], b[9], b[10], b[11]]) as u64
    } else {
        return Ok(None);
    };
    if offset >= reader.file_len() {
        return Ok(None);
    }
    let len = (first_size as usize).min(cap);
    let sample = reader.read_range(offset, len).await?;
    if sample.is_empty() {
        Ok(None)
    } else {
        Ok(Some(sample))
    }
}

async fn read_full_table(
    reader: &mut Reader<'_>,
    b: BoxRef,
    cap: usize,
    partial: &mut bool,
) -> Result<Vec<u8>, ProbeError> {
    let declared = b.data_end.saturating_sub(b.data_offset);
    if b.size_declared_exceeds() {
        *partial = true;
    }
    let len = declared.min(cap as u64) as usize;
    let body = reader.read_range(b.data_offset, len).await?;
    if body.len() < declared.min(cap as u64) as usize {
        *partial = true;
    }
    Ok(body)
}

impl BoxRef {
    fn size_declared_exceeds(&self) -> bool {
        self.truncated
    }
}

struct SampleTables {
    times: Vec<u64>,
    sizes: Vec<u32>,
}

async fn parse_chapter_track(
    reader: &mut Reader<'_>,
    track: &Mp4Track,
    partial: &mut bool,
) -> Result<Option<Vec<crate::Chapter>>, ProbeError> {
    let Some(tables) = read_sample_tables(reader, track, partial).await? else {
        return Ok(None);
    };
    if track.mdhd_timescale == 0 {
        return Ok(None);
    }
    let mut chunks = match (track.stbl.stco, track.stbl.co64) {
        (_, Some(co64)) => {
            let b = read_full_table(reader, co64, 512 * 1024, partial).await?;
            parse_chunk_offsets(&b, true)
        }
        (Some(stco), _) => {
            let b = read_full_table(reader, stco, 512 * 1024, partial).await?;
            parse_chunk_offsets(&b, false)
        }
        _ => Vec::new(),
    };
    if chunks.is_empty() || tables.sizes.is_empty() {
        return Ok(None);
    }
    let stsc_body = match track.stbl.stsc {
        Some(r) => read_full_table(reader, r, 256 * 1024, partial).await?,
        None => return Ok(None),
    };
    let stsc = parse_stsc(&stsc_body);
    if stsc.is_empty() {
        return Ok(None);
    }
    // Build sample offsets.
    let mut offsets = Vec::new();
    let sample_count = tables.sizes.len().min(2048);
    let mut sample_idx = 0usize;
    let mut chunk_idx = 0usize;
    while sample_idx < sample_count && chunk_idx < chunks.len() {
        let chunk_num = chunk_idx as u32 + 1;
        let mut per_chunk = 1u32;
        for &(first_chunk, spc, _) in &stsc {
            if first_chunk <= chunk_num {
                per_chunk = spc.max(1);
            } else {
                break;
            }
        }
        let mut off = chunks[chunk_idx];
        for _ in 0..per_chunk {
            if sample_idx >= sample_count {
                break;
            }
            let sz = tables.sizes[sample_idx] as u64;
            offsets.push(off);
            off = off.saturating_add(sz);
            sample_idx += 1;
        }
        chunk_idx += 1;
        if chunk_idx > 4096 {
            break;
        }
    }
    let mut chapters = Vec::new();
    for (i, off) in offsets.into_iter().enumerate() {
        let sz = tables.sizes[i] as usize;
        if !(2..=8192).contains(&sz) {
            continue;
        }
        let data = reader.read_range(off, sz).await?;
        if data.len() < 2 {
            continue;
        }
        let text_len = u16::from_be_bytes([data[0], data[1]]) as usize;
        let end = 2usize.saturating_add(text_len).min(data.len());
        if end <= 2 {
            continue;
        }
        let text = String::from_utf8_lossy(&data[2..end]);
        let t = text.trim_matches('\0').trim();
        if t.is_empty() {
            continue;
        }
        let start_ms = tables
            .times
            .get(i)
            .copied()
            .unwrap_or(0)
            .saturating_mul(1000)
            / track.mdhd_timescale as u64;
        chapters.push(crate::Chapter {
            start_ms,
            title: Some(t.to_string()),
        });
    }
    chunks.clear();
    Ok(Some(chapters))
}

fn parse_chunk_offsets(data: &[u8], is64: bool) -> Vec<u64> {
    if data.len() < 8 {
        return Vec::new();
    }
    let count = u32::from_be_bytes([data[4], data[5], data[6], data[7]]) as usize;
    let mut out = Vec::new();
    let entry = if is64 { 8 } else { 4 };
    let max = count.min(8192);
    for i in 0..max {
        let pos = 8 + i * entry;
        if pos + entry > data.len() {
            break;
        }
        let v = if is64 {
            u64::from_be_bytes([
                data[pos],
                data[pos + 1],
                data[pos + 2],
                data[pos + 3],
                data[pos + 4],
                data[pos + 5],
                data[pos + 6],
                data[pos + 7],
            ])
        } else {
            u32::from_be_bytes([data[pos], data[pos + 1], data[pos + 2], data[pos + 3]]) as u64
        };
        out.push(v);
    }
    out
}

fn parse_stsc(data: &[u8]) -> Vec<(u32, u32, u32)> {
    if data.len() < 8 {
        return Vec::new();
    }
    let count = u32::from_be_bytes([data[4], data[5], data[6], data[7]]) as usize;
    let mut out = Vec::new();
    for i in 0..count.min(4096) {
        let p = 8 + i * 12;
        if p + 12 > data.len() {
            break;
        }
        out.push((
            u32::from_be_bytes([data[p], data[p + 1], data[p + 2], data[p + 3]]),
            u32::from_be_bytes([data[p + 4], data[p + 5], data[p + 6], data[p + 7]]),
            u32::from_be_bytes([data[p + 8], data[p + 9], data[p + 10], data[p + 11]]),
        ));
    }
    out
}

fn parse_stts(data: &[u8], timescale: u32) -> Vec<u64> {
    if data.len() < 8 || timescale == 0 {
        return Vec::new();
    }
    let count = u32::from_be_bytes([data[4], data[5], data[6], data[7]]) as usize;
    let mut times = Vec::new();
    let mut t = 0u64;
    for i in 0..count.min(4096) {
        let p = 8 + i * 8;
        if p + 8 > data.len() {
            break;
        }
        let n = u32::from_be_bytes([data[p], data[p + 1], data[p + 2], data[p + 3]]);
        let delta = u32::from_be_bytes([data[p + 4], data[p + 5], data[p + 6], data[p + 7]]);
        for _ in 0..n.min(2048) {
            if times.len() >= 2048 {
                break;
            }
            times.push(t);
            t = t.saturating_add(delta as u64);
        }
    }
    times
}

async fn read_sample_tables(
    reader: &mut Reader<'_>,
    track: &Mp4Track,
    partial: &mut bool,
) -> Result<Option<SampleTables>, ProbeError> {
    let stts_body = match track.stbl.stts {
        Some(r) => read_full_table(reader, r, 512 * 1024, partial).await?,
        None => {
            // A single-sample chapter track has no stts; treat as time 0.
            Vec::new()
        }
    };
    let times = parse_stts(&stts_body, track.mdhd_timescale);
    let stsz = match track.stbl.stsz {
        Some(r) => read_full_table(reader, r, 512 * 1024, partial).await?,
        None => return Ok(None),
    };
    if stsz.len() < 12 {
        return Ok(None);
    }
    let uniform = u32::from_be_bytes([stsz[4], stsz[5], stsz[6], stsz[7]]);
    let count = u32::from_be_bytes([stsz[8], stsz[9], stsz[10], stsz[11]]) as usize;
    let max = count.min(2048);
    let mut sizes = Vec::new();
    if uniform != 0 {
        sizes = vec![uniform; max];
    } else {
        for i in 0..max {
            let p = 12 + i * 4;
            if p + 4 > stsz.len() {
                break;
            }
            sizes.push(u32::from_be_bytes([
                stsz[p],
                stsz[p + 1],
                stsz[p + 2],
                stsz[p + 3],
            ]));
        }
    }
    Ok(Some(SampleTables { times, sizes }))
}
