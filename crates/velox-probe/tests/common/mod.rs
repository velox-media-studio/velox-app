#![allow(dead_code)]

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;

use bytes::Bytes;
use velox_probe::{probe_media, MediaProbe, ProbeError, ProbeLimits};
use velox_protocol::source::BoxFuture;
use velox_protocol::{MediaSource, ProtocolError};

pub struct MemSource {
    data: Arc<Vec<u8>>,
    chunk: Option<usize>,
    pub requests: AtomicU32,
    pub bytes_served: std::sync::atomic::AtomicU64,
}

impl MemSource {
    pub fn new(data: Vec<u8>) -> Self {
        Self {
            data: Arc::new(data),
            chunk: None,
            requests: AtomicU32::new(0),
            bytes_served: std::sync::atomic::AtomicU64::new(0),
        }
    }

    pub fn shared(data: Arc<Vec<u8>>) -> Self {
        Self {
            data,
            chunk: None,
            requests: AtomicU32::new(0),
            bytes_served: std::sync::atomic::AtomicU64::new(0),
        }
    }

    pub fn with_chunk(data: Vec<u8>, chunk: usize) -> Self {
        Self {
            data: Arc::new(data),
            chunk: Some(chunk.max(1)),
            requests: AtomicU32::new(0),
            bytes_served: std::sync::atomic::AtomicU64::new(0),
        }
    }
}

impl MediaSource for MemSource {
    fn max_parallel_reads(&self) -> usize {
        8
    }

    fn is_unreachable(&self) -> bool {
        false
    }

    fn network_changed(&self) {}

    fn reconnects(&self) -> (u64, std::time::Duration) {
        (0, std::time::Duration::ZERO)
    }

    fn silence_limit(&self) -> Option<std::time::Duration> {
        None
    }

    fn parallel_link(&self) -> Option<std::sync::Arc<velox_protocol::LinkState>> {
        None
    }

    fn content_length(&self) -> u64 {
        self.data.len() as u64
    }

    fn content_type(&self) -> &str {
        "application/octet-stream"
    }

    fn read_at(&self, offset: u64, len: usize) -> BoxFuture<'_, Result<Bytes, ProtocolError>> {
        self.requests.fetch_add(1, Ordering::Relaxed);
        let data = Arc::clone(&self.data);
        let chunk = self.chunk;
        Box::pin(async move {
            if offset >= data.len() as u64 || len == 0 {
                return Ok(Bytes::new());
            }
            let start = offset as usize;
            let mut end = (start + len).min(data.len());
            if let Some(c) = chunk {
                end = end.min(start + c);
            }
            let bytes = Bytes::copy_from_slice(&data[start..end]);
            self.bytes_served
                .fetch_add(bytes.len() as u64, Ordering::Relaxed);
            Ok(bytes)
        })
    }
}

pub async fn probe_mem(data: Vec<u8>) -> Result<MediaProbe, ProbeError> {
    let src = MemSource::new(data);
    probe_media(&src, "test.bin", &ProbeLimits::default()).await
}

pub async fn probe_mem_limits(
    data: Vec<u8>,
    limits: ProbeLimits,
) -> Result<MediaProbe, ProbeError> {
    let src = MemSource::new(data);
    probe_media(&src, "test.bin", &limits).await
}

pub fn fixture(name: &str) -> Vec<u8> {
    let path = format!("{}/tests/fixtures/{}", env!("CARGO_MANIFEST_DIR"), name);
    std::fs::read(path).expect("fixture")
}

pub fn fixture_names() -> Vec<String> {
    let dir = format!("{}/tests/fixtures", env!("CARGO_MANIFEST_DIR"));
    let mut names = Vec::new();
    for entry in std::fs::read_dir(dir).expect("fixtures dir") {
        let p = entry.expect("entry").path();
        let name = p.file_name().and_then(|s| s.to_str()).unwrap_or("");
        if matches!(
            p.extension().and_then(|s| s.to_str()),
            Some(
                "mkv"
                    | "mp4"
                    | "mov"
                    | "ts"
                    | "m2ts"
                    | "avi"
                    | "webm"
                    | "asf"
                    | "flv"
                    | "rm"
                    | "mpg"
                    | "mpeg"
                    | "vob",
            )
        ) {
            names.push(name.to_string());
        }
    }
    names.sort();
    names
}

// ---- EBML / Matroska builders ----

pub fn ebml_id_bytes(id: u32) -> Vec<u8> {
    if id <= 0xFF {
        vec![id as u8]
    } else if id <= 0xFFFF {
        (id as u16).to_be_bytes().to_vec()
    } else if id <= 0xFF_FFFF {
        vec![(id >> 16) as u8, (id >> 8) as u8, id as u8]
    } else {
        id.to_be_bytes().to_vec()
    }
}

pub fn vint_size(n: u64) -> Vec<u8> {
    for len in 1..=8usize {
        let max = if len == 8 {
            (1u64 << 56) - 1
        } else {
            (1u64 << (7 * len)) - 1
        };
        if n < max {
            let mut out = vec![0u8; len];
            let mut v = n;
            for i in (0..len).rev() {
                out[i] = (v & 0xff) as u8;
                v >>= 8;
            }
            out[0] |= 0x80u8 >> (len - 1);
            return out;
        }
    }
    vec![0x01, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF]
}

pub fn ebml_el(id: u32, payload: &[u8]) -> Vec<u8> {
    let mut out = ebml_id_bytes(id);
    out.extend_from_slice(&vint_size(payload.len() as u64));
    out.extend_from_slice(payload);
    out
}

pub fn ebml_el_unknown(id: u32, payload: &[u8]) -> Vec<u8> {
    let mut out = ebml_id_bytes(id);
    out.extend_from_slice(&[0x01, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF]);
    out.extend_from_slice(payload);
    out
}

pub fn ebml_uint_bytes(v: u64) -> Vec<u8> {
    if v == 0 {
        return vec![0];
    }
    let bytes = v.to_be_bytes();
    let first = bytes.iter().position(|&b| b != 0).unwrap_or(7);
    bytes[first..].to_vec()
}

pub fn ebml_uint(id: u32, v: u64) -> Vec<u8> {
    ebml_el(id, &ebml_uint_bytes(v))
}

pub fn ebml_str(id: u32, s: &str) -> Vec<u8> {
    ebml_el(id, s.as_bytes())
}

pub fn ebml_f64(id: u32, v: f64) -> Vec<u8> {
    ebml_el(id, &v.to_be_bytes())
}

pub fn mkv_header(doc_type: &str) -> Vec<u8> {
    let mut payload = Vec::new();
    payload.extend(ebml_uint(0x4286, 1));
    payload.extend(ebml_uint(0x42F7, 1));
    payload.extend(ebml_uint(0x42F2, 4));
    payload.extend(ebml_uint(0x42F3, 8));
    payload.extend(ebml_str(0x4282, doc_type));
    payload.extend(ebml_uint(0x4287, 4));
    payload.extend(ebml_uint(0x4285, 2));
    ebml_el(0x1A45_DFA3, &payload)
}

pub fn mkv_file_with_segment(segment_payload: &[u8]) -> Vec<u8> {
    let mut out = mkv_header("matroska");
    out.extend(ebml_el_unknown(0x1853_8067, segment_payload));
    out
}

pub fn mkv_info(duration_ms: Option<f64>, timestamp_scale: u64) -> Vec<u8> {
    let mut payload = Vec::new();
    payload.extend(ebml_uint(0x002A_D7B1, timestamp_scale));
    if let Some(d) = duration_ms {
        payload.extend(ebml_f64(0x4489, d));
    }
    ebml_el(0x1549_A966, &payload)
}

#[derive(Clone, Default)]
pub struct MkvTrackSpec {
    pub number: u64,
    pub uid: u64,
    pub track_type: u64,
    pub codec_id: String,
    pub codec_private: Vec<u8>,
    pub language: Option<String>,
    pub language_bcp47: Option<String>,
    pub name: Option<String>,
    pub default: bool,
    pub forced: bool,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub crop_left: u32,
    pub crop_right: u32,
    pub crop_top: u32,
    pub crop_bottom: u32,
    pub transfer: Option<u8>,
    pub channels: Option<u32>,
    pub bit_depth: Option<u32>,
    pub extra: Vec<u8>,
}

impl MkvTrackSpec {
    pub fn video(number: u64, codec_id: &str) -> Self {
        Self {
            number,
            uid: number,
            track_type: 1,
            codec_id: codec_id.into(),
            default: true,
            ..Default::default()
        }
    }
    pub fn audio(number: u64, codec_id: &str, channels: u32) -> Self {
        Self {
            number,
            uid: number,
            track_type: 2,
            codec_id: codec_id.into(),
            channels: Some(channels),
            default: true,
            ..Default::default()
        }
    }
    pub fn subtitle(number: u64, codec_id: &str) -> Self {
        Self {
            number,
            uid: number,
            track_type: 17,
            codec_id: codec_id.into(),
            ..Default::default()
        }
    }
}

pub fn mkv_track_entry(spec: &MkvTrackSpec) -> Vec<u8> {
    let mut p = Vec::new();
    p.extend(ebml_uint(0xD7, spec.number));
    p.extend(ebml_uint(0x73C5, spec.uid));
    p.extend(ebml_uint(0x83, spec.track_type));
    p.extend(ebml_uint(0x88, if spec.default { 1 } else { 0 }));
    if spec.forced {
        p.extend(ebml_uint(0x55AA, 1));
    }
    p.extend(ebml_str(0x86, &spec.codec_id));
    if !spec.codec_private.is_empty() {
        p.extend(ebml_el(0x63A2, &spec.codec_private));
    }
    if let Some(name) = &spec.name {
        p.extend(ebml_str(0x536E, name));
    }
    if let Some(lang) = &spec.language {
        p.extend(ebml_str(0x22B59C, lang));
    }
    if let Some(bcp) = &spec.language_bcp47 {
        p.extend(ebml_str(0x22B59D, bcp));
    }
    if spec.track_type == 1 {
        let mut v = Vec::new();
        if let Some(w) = spec.width {
            v.extend(ebml_uint(0xB0, w as u64));
        }
        if let Some(h) = spec.height {
            v.extend(ebml_uint(0xBA, h as u64));
        }
        if spec.crop_left > 0 {
            v.extend(ebml_uint(0x54CC, spec.crop_left as u64));
        }
        if spec.crop_right > 0 {
            v.extend(ebml_uint(0x54DD, spec.crop_right as u64));
        }
        if spec.crop_top > 0 {
            v.extend(ebml_uint(0x54BB, spec.crop_top as u64));
        }
        if spec.crop_bottom > 0 {
            v.extend(ebml_uint(0x54AA, spec.crop_bottom as u64));
        }
        if let Some(t) = spec.transfer {
            let colour = ebml_uint(0x55BA, t as u64);
            v.extend(ebml_el(0x55B0, &colour));
        }
        p.extend(ebml_el(0xE0, &v));
    }
    if spec.track_type == 2 {
        let mut a = Vec::new();
        if let Some(ch) = spec.channels {
            a.extend(ebml_uint(0x9F, ch as u64));
        }
        if let Some(bd) = spec.bit_depth {
            a.extend(ebml_uint(0x6264, bd as u64));
        }
        p.extend(ebml_el(0xE1, &a));
    }
    p.extend_from_slice(&spec.extra);
    ebml_el(0xAE, &p)
}

pub fn mkv_tracks(specs: &[MkvTrackSpec]) -> Vec<u8> {
    let mut payload = Vec::new();
    for s in specs {
        payload.extend(mkv_track_entry(s));
    }
    ebml_el(0x1654_AE6B, &payload)
}

pub fn mkv_simple_block(track: u64, payload: &[u8], flags: u8) -> Vec<u8> {
    let mut body = vint_size(track);
    body.extend_from_slice(&0u16.to_be_bytes());
    body.push(flags);
    body.extend_from_slice(payload);
    ebml_el(0xA3, &body)
}

pub fn mkv_cluster(blocks: &[Vec<u8>], timestamp: u64) -> Vec<u8> {
    let mut payload = ebml_uint(0xE7, timestamp);
    for b in blocks {
        payload.extend_from_slice(b);
    }
    ebml_el(0x1F43_B675, &payload)
}

pub struct TestChapter {
    pub start_ms: u64,
    pub displays: Vec<(Option<&'static str>, Option<&'static str>, &'static str)>,
}

pub struct TestEdition {
    pub default: bool,
    pub chapters: Vec<TestChapter>,
}

pub fn mkv_chapters(editions: &[TestEdition]) -> Vec<u8> {
    let mut payload = Vec::new();
    for ed in editions {
        let mut ep = Vec::new();
        if ed.default {
            ep.extend(ebml_uint(0x45DB, 1));
        }
        for ch in &ed.chapters {
            let mut cp = Vec::new();
            cp.extend(ebml_uint(0x91, ch.start_ms * 1_000_000));
            for (lang, bcp, text) in &ch.displays {
                let mut dp = Vec::new();
                dp.extend(ebml_str(0x85, text));
                if let Some(l) = lang {
                    dp.extend(ebml_str(0x437C, l));
                }
                if let Some(b) = bcp {
                    dp.extend(ebml_str(0x437D, b));
                }
                cp.extend(ebml_el(0x80, &dp));
            }
            ep.extend(ebml_el(0xB6, &cp));
        }
        payload.extend(ebml_el(0x45B9, &ep));
    }
    ebml_el(0x1043_A770, &payload)
}

fn mkv_seek_entry(id: u32, pos: u64) -> Vec<u8> {
    let id_bytes = ebml_id_bytes(id);
    let pos_bytes = (pos as u32).to_be_bytes();
    let mut p = Vec::new();
    p.extend(ebml_el(0x53AB, &id_bytes));
    p.extend(ebml_el(0x53AC, &pos_bytes));
    ebml_el(0x4DBB, &p)
}

pub fn mkv_seekhead(entries: &[(u32, u64)]) -> Vec<u8> {
    let mut p = Vec::new();
    for (id, pos) in entries {
        p.extend(mkv_seek_entry(*id, *pos));
    }
    ebml_el(0x114D_9B74, &p)
}

/// Build a Matroska file with SeekHead pointing to Info, Tracks, Cluster and
/// Chapters (all offsets relative to Segment data start). Chapters come after
/// the Cluster so callers can put large data in the middle.
pub fn build_mkv_seek_layout(
    info: Vec<u8>,
    tracks: Vec<u8>,
    cluster: Vec<u8>,
    chapters: Vec<u8>,
) -> Vec<u8> {
    let placeholder = mkv_seekhead(&[
        (0x1549_A966, 0),
        (0x1654_AE6B, 0),
        (0x1F43_B675, 0),
        (0x1043_A770, 0),
    ]);
    let seek_len = placeholder.len() as u64;
    let info_off = seek_len;
    let tracks_off = info_off + info.len() as u64;
    let cluster_off = tracks_off + tracks.len() as u64;
    let chapters_off = cluster_off + cluster.len() as u64;
    let seek = mkv_seekhead(&[
        (0x1549_A966, info_off),
        (0x1654_AE6B, tracks_off),
        (0x1F43_B675, cluster_off),
        (0x1043_A770, chapters_off),
    ]);
    let mut seg = Vec::new();
    seg.extend(seek);
    seg.extend(info);
    seg.extend(tracks);
    seg.extend(cluster);
    seg.extend(chapters);
    mkv_file_with_segment(&seg)
}

// ---- Bit writer ----

pub struct BitWriter {
    bytes: Vec<u8>,
    bit_len: usize,
}

impl BitWriter {
    pub fn new() -> Self {
        Self {
            bytes: Vec::new(),
            bit_len: 0,
        }
    }
    pub fn write(&mut self, value: u64, n: u32) {
        for i in (0..n).rev() {
            let bit = ((value >> i) & 1) as u8;
            if self.bit_len.is_multiple_of(8) {
                self.bytes.push(0);
            }
            if bit != 0 {
                let idx = self.bytes.len() - 1;
                self.bytes[idx] |= 1u8 << (7 - (self.bit_len % 8));
            }
            self.bit_len += 1;
        }
    }
    pub fn finish(self) -> Vec<u8> {
        self.bytes
    }
    pub fn into_padded(mut self, len: usize) -> Vec<u8> {
        if self.bytes.len() < len {
            self.bytes.resize(len, 0);
        }
        self.bytes
    }
}

pub fn dvcc(profile: u8, compat: u8, level: u8) -> Vec<u8> {
    let mut w = BitWriter::new();
    w.write(1, 4); // dv_version_major
    w.write(0, 4); // dv_version_minor
    w.write(profile as u64, 7);
    w.write(level as u64, 6);
    w.write(1, 1); // rpu_present_flag
    w.write(0, 1); // el_present_flag
    w.write(1, 1); // bl_present_flag
    w.write(compat as u64, 4);
    w.finish()
}

pub fn minimal_hvcc(profile_idc: u8, bit_depth_minus8: u8) -> Vec<u8> {
    let mut v = vec![0u8; 23];
    v[0] = 1;
    v[1] = profile_idc & 0x1f;
    v[12] = 120; // level
    v[13] = 0xf0;
    v[17] = 0xf8 | (bit_depth_minus8 & 7);
    v[18] = 0xf8;
    v[21] = 0x03; // lengthSizeMinusOne = 3
    v[22] = 0; // numOfArrays
    v
}

pub fn minimal_avcc(profile: u8, constraints: u8) -> Vec<u8> {
    vec![1, profile, constraints, 30, 0xff, 0xe0, 0]
}

pub fn length_prefixed(nals: &[&[u8]]) -> Vec<u8> {
    let mut out = Vec::new();
    for n in nals {
        out.extend_from_slice(&(n.len() as u32).to_be_bytes());
        out.extend_from_slice(n);
    }
    out
}

// ---- MP4 builders ----

pub fn mp4_box(typ: &[u8; 4], payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&((payload.len() + 8) as u32).to_be_bytes());
    out.extend_from_slice(typ);
    out.extend_from_slice(payload);
    out
}

pub fn mp4_fullbox(typ: &[u8; 4], version: u8, flags: u32, payload: &[u8]) -> Vec<u8> {
    let mut body = Vec::new();
    let vf = ((version as u32) << 24) | (flags & 0x00ff_ffff);
    body.extend_from_slice(&vf.to_be_bytes());
    body.extend_from_slice(payload);
    mp4_box(typ, &body)
}

pub fn mp4_ftyp(major: &[u8; 4]) -> Vec<u8> {
    let mut p = Vec::new();
    p.extend_from_slice(major);
    p.extend_from_slice(&0u32.to_be_bytes());
    p.extend_from_slice(b"isom");
    p.extend_from_slice(b"mp42");
    mp4_box(b"ftyp", &p)
}

pub fn mp4_mvhd(timescale: u32, duration: u64, version: u8) -> Vec<u8> {
    let mut p = Vec::new();
    if version == 1 {
        p.extend_from_slice(&0u64.to_be_bytes());
        p.extend_from_slice(&0u64.to_be_bytes());
        p.extend_from_slice(&timescale.to_be_bytes());
        p.extend_from_slice(&duration.to_be_bytes());
    } else {
        p.extend_from_slice(&0u32.to_be_bytes());
        p.extend_from_slice(&0u32.to_be_bytes());
        p.extend_from_slice(&timescale.to_be_bytes());
        p.extend_from_slice(&(duration as u32).to_be_bytes());
    }
    p.extend_from_slice(&0x0001_0000u32.to_be_bytes()); // rate
    p.extend_from_slice(&0x0100u16.to_be_bytes()); // volume
    p.extend_from_slice(&[0u8; 10]);
    // unity matrix
    for &v in &[0x0001_0000u32, 0, 0, 0, 0x0001_0000, 0, 0, 0, 0x4000_0000] {
        p.extend_from_slice(&v.to_be_bytes());
    }
    p.extend_from_slice(&[0u8; 24]);
    p.extend_from_slice(&2u32.to_be_bytes()); // next track id
    mp4_fullbox(b"mvhd", version, 0, &p)
}

pub fn mp4_tkhd(track_id: u32, duration: u32, width: u32, height: u32, rotate90: bool) -> Vec<u8> {
    let mut p = Vec::new();
    p.extend_from_slice(&0u32.to_be_bytes()); // creation
    p.extend_from_slice(&0u32.to_be_bytes()); // modification
    p.extend_from_slice(&track_id.to_be_bytes());
    p.extend_from_slice(&0u32.to_be_bytes());
    p.extend_from_slice(&duration.to_be_bytes());
    p.extend_from_slice(&[0u8; 8]);
    p.extend_from_slice(&0u16.to_be_bytes()); // layer
    p.extend_from_slice(&0u16.to_be_bytes()); // alt
    p.extend_from_slice(&0u16.to_be_bytes()); // volume
    p.extend_from_slice(&0u16.to_be_bytes());
    let matrix: [i32; 9] = if rotate90 {
        [0, -65536, 0, 65536, 0, 0, 0, 0, 0x4000_0000]
    } else {
        [65536, 0, 0, 0, 65536, 0, 0, 0, 0x4000_0000]
    };
    for v in matrix {
        p.extend_from_slice(&v.to_be_bytes());
    }
    p.extend_from_slice(&(width << 16).to_be_bytes());
    p.extend_from_slice(&(height << 16).to_be_bytes());
    mp4_fullbox(b"tkhd", 0, 3, &p)
}

pub fn mp4_mdhd(timescale: u32, duration: u32, language: &str) -> Vec<u8> {
    let mut p = Vec::new();
    p.extend_from_slice(&0u32.to_be_bytes());
    p.extend_from_slice(&0u32.to_be_bytes());
    p.extend_from_slice(&timescale.to_be_bytes());
    p.extend_from_slice(&duration.to_be_bytes());
    let mut packed: u16 = 0;
    for (i, b) in language.as_bytes().iter().take(3).enumerate() {
        packed |= (((*b - 0x60) as u16) & 0x1f) << (10 - 5 * i);
    }
    p.extend_from_slice(&packed.to_be_bytes());
    p.extend_from_slice(&0u16.to_be_bytes());
    mp4_fullbox(b"mdhd", 0, 0, &p)
}

pub fn mp4_hdlr(handler: &[u8; 4], name: &str) -> Vec<u8> {
    let mut p = Vec::new();
    p.extend_from_slice(&0u32.to_be_bytes());
    p.extend_from_slice(handler);
    p.extend_from_slice(&[0u8; 12]);
    p.extend_from_slice(name.as_bytes());
    p.push(0);
    mp4_fullbox(b"hdlr", 0, 0, &p)
}

pub fn mp4_video_sample_entry(
    fourcc: &[u8; 4],
    width: u16,
    height: u16,
    children: &[u8],
) -> Vec<u8> {
    let mut p = vec![0u8; 78];
    p[6..8].copy_from_slice(&1u16.to_be_bytes()); // data_reference_index
    p[24..26].copy_from_slice(&width.to_be_bytes());
    p[26..28].copy_from_slice(&height.to_be_bytes());
    p[28..32].copy_from_slice(&0x0048_0000u32.to_be_bytes());
    p[32..36].copy_from_slice(&0x0048_0000u32.to_be_bytes());
    p[40..42].copy_from_slice(&1u16.to_be_bytes());
    p[74..76].copy_from_slice(&24u16.to_be_bytes());
    p[76..78].copy_from_slice(&0xffffu16.to_be_bytes());
    p.extend_from_slice(children);
    mp4_box(fourcc, &p)
}

pub fn mp4_stsd(entries: &[Vec<u8>]) -> Vec<u8> {
    let mut p = Vec::new();
    p.extend_from_slice(&(entries.len() as u32).to_be_bytes());
    for e in entries {
        p.extend_from_slice(e);
    }
    mp4_fullbox(b"stsd", 0, 0, &p)
}

pub fn mp4_video_trak(
    track_id: u32,
    width: u16,
    height: u16,
    sample_entry: Vec<u8>,
    extra_trak_boxes: &[Vec<u8>],
) -> Vec<u8> {
    let stsd = mp4_stsd(&[sample_entry]);
    let stbl = mp4_box(b"stbl", &stsd);
    let minf = mp4_box(b"minf", &stbl);
    let mut mdia_payload = Vec::new();
    mdia_payload.extend(mp4_mdhd(1000, 1000, "und"));
    mdia_payload.extend(mp4_hdlr(b"vide", "VideoHandler"));
    mdia_payload.extend(minf);
    let mdia = mp4_box(b"mdia", &mdia_payload);
    let mut trak_payload = mp4_tkhd(track_id, 1000, width as u32, height as u32, false);
    if let Some(rot) = extra_trak_boxes.first() {
        let _ = rot;
    }
    trak_payload.extend(mdia);
    for b in extra_trak_boxes {
        trak_payload.extend_from_slice(b);
    }
    mp4_box(b"trak", &trak_payload)
}

pub fn mp4_udta_chpl(chapters: &[(u64, &str)]) -> Vec<u8> {
    let mut p = Vec::new();
    p.extend_from_slice(&[0u8; 4]); // reserved after fullbox
    p.push(chapters.len() as u8);
    for (start_100ns, title) in chapters {
        p.extend_from_slice(&start_100ns.to_be_bytes());
        p.push(title.len() as u8);
        p.extend_from_slice(title.as_bytes());
    }
    let chpl = mp4_fullbox(b"chpl", 1, 0, &p);
    mp4_box(b"udta", &chpl)
}

// ---- MPEG-TS builders ----

pub fn ts_packet(pid: u16, pusi: bool, payload: &[u8], cc: u8) -> Vec<u8> {
    let mut pkt = vec![0xFFu8; 188];
    pkt[0] = 0x47;
    pkt[1] = (if pusi { 0x40 } else { 0 }) | ((pid >> 8) as u8 & 0x1f);
    pkt[2] = pid as u8;
    pkt[3] = 0x10 | (cc & 0x0f);
    let n = payload.len().min(184);
    pkt[4..4 + n].copy_from_slice(&payload[..n]);
    pkt
}

pub fn ts_pat(program: u16, pmt_pid: u16) -> Vec<u8> {
    let mut section = Vec::new();
    section.extend_from_slice(&0u16.to_be_bytes()); // tsid
    section.push(0xC1);
    section.push(0);
    section.push(0);
    section.extend_from_slice(&program.to_be_bytes());
    section.extend_from_slice(&(0xE000 | pmt_pid).to_be_bytes());
    let mut pkt = Vec::new();
    pkt.push(0); // pointer field
    pkt.push(0x00);
    let len = (section.len() + 4) as u16;
    pkt.push(0xB0 | ((len >> 8) as u8 & 0x0f));
    pkt.push(len as u8);
    pkt.extend_from_slice(&section);
    pkt.extend_from_slice(&[0x12, 0x34, 0x56, 0x78]);
    pkt
}

pub fn ts_pmt(pcr_pid: u16, program_descriptors: &[u8], streams: &[(u8, u16, Vec<u8>)]) -> Vec<u8> {
    let mut section = Vec::new();
    section.extend_from_slice(&1u16.to_be_bytes()); // program number
    section.push(0xC1);
    section.push(0);
    section.push(0);
    section.extend_from_slice(&(0xE000 | pcr_pid).to_be_bytes());
    section
        .extend_from_slice(&(0xF000 | (program_descriptors.len() as u16 & 0x0fff)).to_be_bytes());
    section.extend_from_slice(program_descriptors);
    for (st, pid, desc) in streams {
        section.push(*st);
        section.extend_from_slice(&(0xE000 | *pid).to_be_bytes());
        let mut d = desc.clone();
        d.extend_from_slice(&[0x0A, 0x04, b'u', b'n', b'd', 0]);
        section.extend_from_slice(&(0xF000 | (d.len() as u16 & 0x0fff)).to_be_bytes());
        section.extend_from_slice(&d);
    }
    let mut pkt = Vec::new();
    pkt.push(0);
    pkt.push(0x02);
    let len = (section.len() + 4) as u16;
    pkt.push(0xB0 | ((len >> 8) as u8 & 0x0f));
    pkt.push(len as u8);
    pkt.extend_from_slice(&section);
    pkt.extend_from_slice(&[0x12, 0x34, 0x56, 0x78]);
    pkt
}

pub fn pes_payload(stream_id: u8, pts: Option<u64>, data: &[u8]) -> Vec<u8> {
    let mut p = Vec::new();
    p.extend_from_slice(&[0, 0, 1, stream_id]);
    let len = if data.len() + 8 + if pts.is_some() { 5 } else { 0 } <= 65535 {
        (data.len() + 3 + if pts.is_some() { 5 } else { 0 }) as u16
    } else {
        0
    };
    p.extend_from_slice(&len.to_be_bytes());
    p.push(0x80);
    p.push(if pts.is_some() { 0x80 } else { 0 });
    p.push(if pts.is_some() { 5 } else { 0 });
    if let Some(pts) = pts {
        let b0 = 0x21 | (((pts >> 30) & 0x07) as u8) << 1;
        let b1 = (pts >> 22) as u8;
        let b2 = (((pts >> 15) & 0x7f) as u8) << 1 | 1;
        let b3 = (pts >> 7) as u8;
        let b4 = (((pts & 0x7f) as u8) << 1) | 1;
        p.extend_from_slice(&[b0, b1, b2, b3, b4]);
    }
    p.extend_from_slice(data);
    p
}

pub fn ts_pes_packets(pid: u16, stream_id: u8, pts: Option<u64>, data: &[u8]) -> Vec<Vec<u8>> {
    let pes = pes_payload(stream_id, pts, data);
    let mut out = Vec::new();
    let mut offset = 0usize;
    let mut cc = 0u8;
    while offset < pes.len() {
        let take = (pes.len() - offset).min(184);
        let pusi = offset == 0;
        out.push(ts_packet(pid, pusi, &pes[offset..offset + take], cc));
        offset += take;
        cc = cc.wrapping_add(1);
    }
    out
}

// ---- Audio elementary-bitstream builders ----

pub fn eac3_joc_frame(atmos: bool) -> Vec<u8> {
    let mut w = BitWriter::new();
    w.write(0x0B77, 16); // syncword
    w.write(0, 2); // strmtyp
    w.write(0, 3); // substreamid
    w.write(1, 11); // frmsiz (nonzero)
    w.write(0, 2); // fscod 48 kHz
    w.write(3, 2); // numblkscod 6 blocks
    w.write(7, 3); // acmod 3/2
    w.write(1, 1); // lfeon
    w.write(16, 5); // bsid (E-AC-3)
    w.write(31, 5); // dialnorm
    w.write(0, 1); // compre
    w.write(0, 1); // mixmdate
    w.write(0, 1); // infomdate
                   // strmtyp == 0 && numblkscod == 3 => no convsync bit
    if atmos {
        w.write(1, 1); // addbsie
        w.write(1, 6); // addbsil = 1 => 2 bytes addbsi
        w.write(0x01, 8); // flag_ec3_extension_type_a (LSB) + reserved
        w.write(0x00, 8); // complexity_index_type_a
    } else {
        w.write(0, 1); // addbsie
    }
    w.into_padded(24)
}

pub fn dts_substream_frame(mask: u32, coding_mode: u32, dts_x: bool, imax: bool) -> Vec<u8> {
    let mut w = BitWriter::new();
    w.write(0x6458_2025, 32); // DTS_SYNCWORD_SUBSTREAM
    w.write(0, 8); // UserDefinedBits
    w.write(0, 2); // nExtSSIndex
    w.write(0, 1); // bHeaderSizeType = 0: 8/16 bit sizes
    w.write(4, 8); // nuExtSSHeaderSize
    w.write(32, 16); // nuExtSSFsize
    w.write(0, 1); // bStaticFieldsPresent = 0
    w.write(16, 16); // nuAssetFsize[0]
                     // Audio asset descriptor, no static fields.
    w.write(8, 9); // nuAssetDescriptFsize
    w.write(0, 3); // nuAssetIndex
    w.write(0, 1); // bDRCCoefPresent
    w.write(0, 1); // bDialNormPresent
                   // bMixMetadataEnbl is false when bStaticFieldsPresent=0.
    w.write(coding_mode as u64, 2);
    if coding_mode == 0 {
        w.write(mask as u64, 12);
    }
    let header = w.into_padded(16);
    let mut out = header;
    if mask & 0x200 != 0 || coding_mode == 1 {
        out.extend_from_slice(&0x41A2_9547u32.to_be_bytes()); // XLL sync
        out.extend_from_slice(&[0u8; 8]);
        if dts_x {
            out.extend_from_slice(&0x0200_0850u32.to_be_bytes());
        } else if imax {
            out.extend_from_slice(&0xF140_00D0u32.to_be_bytes());
        }
    }
    out
}

pub fn dts_core_frame(channels_amode: u32, lfe: bool) -> Vec<u8> {
    let mut w = BitWriter::new();
    w.write(0x7FFE_8001, 32);
    w.write(1, 1); // ftype
    w.write(31, 5); // deficit
    w.write(0, 1); // cpf
    w.write(15, 7); // nblks
    w.write(999, 14); // fsize (bytes-1)
    w.write(channels_amode as u64, 6);
    w.write(13, 4); // sfreq 48k
    w.write(24, 5);
    w.write(0, 1); // fixed
    w.write(0, 1); // dynf
    w.write(0, 1); // timef
    w.write(0, 1); // auxf
    w.write(0, 1); // hdcd
    w.write(0, 3); // ext_audio_id
    w.write(0, 1); // ext_audio
    w.write(0, 1); // aspf
    w.write(if lfe { 1 } else { 0 }, 2); // lff
    w.write(0, 1); // hflag
    w.into_padded(64)
}

pub fn truehd_atmos_header(atmos: bool) -> Vec<u8> {
    let mut v = vec![
        0xF8,
        0x72,
        0x6F,
        0xBA, // major sync FBA
        0x00,
        0x07,
        0x80,
        0x4F, // format_info
        0xB7,
        0x52, // signature
        0x10,
        0x00, // flags
        0x00,
        0x00, // reserved
        0x84,
        0xED,                            // variable rate + peak data rate
        0x40,                            // substreams/ext
        if atmos { 0xC8 } else { 0x14 }, // substream_info (bit 7 = object presentation)
    ];
    v.extend_from_slice(&[0u8; 16]);
    v
}

pub fn hevc_sei_hdr10plus_nal() -> Vec<u8> {
    // HEVC prefix SEI (NAL type 39), payload type 4 (user_data_registered_itu_t_t35),
    // T.35 HDR10+ bytes: 0xB5 country, 0x003C provider, 0x0001 oriented code.
    let payload: [u8; 8] = [0xB5, 0x00, 0x3C, 0x00, 0x01, 0x04, 0x00, 0x00];
    let mut rbsp = vec![0x04, payload.len() as u8];
    rbsp.extend_from_slice(&payload);
    rbsp.push(0x80);
    let mut nal = vec![0x4E, 0x01];
    nal.extend_from_slice(&rbsp);
    nal
}

pub fn hevc_nal_type(nal_type: u8, payload: &[u8]) -> Vec<u8> {
    let mut nal = vec![(nal_type << 1), 0x01];
    nal.extend_from_slice(payload);
    nal
}

pub fn opus_head(channels: u8) -> Vec<u8> {
    let mut v = b"OpusHead".to_vec();
    v.push(1);
    v.push(channels);
    v.extend_from_slice(&[0u8; 10]);
    v
}
