use crate::common;

use common::*;
use velox_model::library::TrackKind;
use velox_probe::{Container, ProbeError, ProbeLimits};

#[tokio::test]
async fn legacy_fixtures_match_probe_fields() {
    // ASF/WMV. Duration is play_duration - preroll = 1064 ms (ffprobe format
    // duration is 1128 ms because it adds a packet duration).
    let asf = probe_mem(fixture("sample.asf")).await.expect("asf");
    assert_eq!(asf.container, Container::Asf);
    assert_eq!(asf.file.duration_ms, Some(1064));
    assert_eq!(asf.file.width, Some(64));
    assert_eq!(asf.file.height, Some(48));
    assert_eq!(asf.file.video_codec.as_deref(), Some("wmv2"));
    assert_eq!(asf.file.audio_codec.as_deref(), Some("wmav2"));
    assert_eq!(asf.file.audio_channels, Some(2));
    assert_eq!(asf.file.tracks.len(), 2);
    assert_eq!(asf.file.tracks[0].kind, TrackKind::Video);
    assert_eq!(asf.file.tracks[1].kind, TrackKind::Audio);
    assert!(!asf.partial);

    // FLV: audio tag appears before video tag, matching ffprobe stream order.
    let flv = probe_mem(fixture("sample.flv")).await.expect("flv");
    assert_eq!(flv.container, Container::Flv);
    assert_eq!(flv.file.duration_ms, Some(623));
    assert_eq!(flv.file.width, Some(64));
    assert_eq!(flv.file.height, Some(48));
    assert_eq!(flv.file.video_codec.as_deref(), Some("flv1"));
    assert_eq!(flv.file.audio_codec.as_deref(), Some("aac"));
    assert_eq!(flv.file.audio_channels, Some(2));
    assert_eq!(flv.file.tracks.len(), 2);
    assert_eq!(flv.file.tracks[0].kind, TrackKind::Audio);
    assert_eq!(flv.file.tracks[1].kind, TrackKind::Video);

    // RealMedia.
    let rm = probe_mem(fixture("sample.rm")).await.expect("rm");
    assert_eq!(rm.container, Container::RealMedia);
    assert_eq!(rm.file.duration_ms, Some(1008));
    assert_eq!(rm.file.width, Some(64));
    assert_eq!(rm.file.height, Some(48));
    assert_eq!(rm.file.video_codec.as_deref(), Some("rv20"));
    assert_eq!(rm.file.audio_codec.as_deref(), Some("ac3"));
    assert_eq!(rm.file.audio_channels, Some(2));
    assert_eq!(rm.file.tracks.len(), 2);
    assert_eq!(rm.file.tracks[0].kind, TrackKind::Video);
    assert_eq!(rm.file.tracks[1].kind, TrackKind::Audio);

    // MPEG-PS (mpg and VOB). PTS span is 528 ms; ffprobe reports 576 ms after
    // adding frame duration.
    for name in ["sample.mpg", "sample.vob"] {
        let ps = probe_mem(fixture(name)).await.expect("mpeg-ps");
        assert_eq!(ps.container, Container::MpegPs, "{name}");
        assert_eq!(ps.file.duration_ms, Some(528), "{name}");
        assert_eq!(ps.file.width, Some(64), "{name}");
        assert_eq!(ps.file.height, Some(48), "{name}");
        assert_eq!(ps.file.video_codec.as_deref(), Some("mpeg2video"), "{name}");
        assert_eq!(ps.file.audio_codec.as_deref(), Some("ac3"), "{name}");
        assert_eq!(ps.file.audio_channels, Some(2), "{name}");
        assert_eq!(ps.file.tracks.len(), 2, "{name}");
        assert_eq!(ps.file.tracks[0].kind, TrackKind::Video, "{name}");
        assert_eq!(ps.file.tracks[1].kind, TrackKind::Audio, "{name}");
        assert!(ps.file.bit_rate_bps.is_some(), "{name}");
    }
}

#[tokio::test]
async fn legacy_codec_name_mapping_wmv3_vc1() {
    let asf = fixture("sample.asf");
    for (from, to, codec) in [
        (b"WMV2".as_slice(), b"WMV3".as_slice(), "wmv3"),
        (b"WMV2".as_slice(), b"WMVA".as_slice(), "vc1"),
        (b"WMV2".as_slice(), b"WVC1".as_slice(), "vc1"),
    ] {
        let mut patched = asf.clone();
        let pos = patched
            .windows(4)
            .position(|w| w == from)
            .expect("fourcc in fixture");
        patched[pos..pos + 4].copy_from_slice(to);
        let p = probe_mem(patched).await.expect("asf codec");
        assert_eq!(p.file.video_codec.as_deref(), Some(codec));
    }
}

#[tokio::test]
async fn rm_synthetic_rv40_cook_headers() {
    let file = build_rm_file(b"RV40", b"cook", 2000);
    let p = probe_mem(file).await.expect("synthetic rm");
    assert_eq!(p.container, Container::RealMedia);
    assert_eq!(p.file.duration_ms, Some(2000));
    assert_eq!(p.file.width, Some(320));
    assert_eq!(p.file.height, Some(240));
    assert_eq!(p.file.video_codec.as_deref(), Some("rv40"));
    assert_eq!(p.file.audio_codec.as_deref(), Some("cook"));
    assert_eq!(p.file.audio_channels, Some(2));
    assert_eq!(p.file.tracks.len(), 2);
}

#[tokio::test]
async fn rm_synthetic_audio_version5_headers() {
    for (fourcc, channels, codec) in [
        (b"cook", 2u16, "cook"),
        (b"sipr", 1u16, "sipr"),
        (b"raac", 2u16, "aac"),
    ] {
        let td = v5_audio_td(fourcc, channels, 44_100);
        let p = probe_mem(build_rm_file_with_audio(b"RV40", &td, 1000))
            .await
            .expect("synthetic rm v5");
        assert_eq!(p.file.audio_codec.as_deref(), Some(codec), "{fourcc:?}");
        assert_eq!(p.file.audio_channels, Some(channels as u32), "{fourcc:?}");
    }
}

#[tokio::test]
async fn rm_synthetic_audio_version4_and_version3_headers() {
    for (fourcc, channels, codec) in [
        (b"cook", 2u16, "cook"),
        (b"sipr", 1u16, "sipr"),
        (b"dnet", 2u16, "ac3"),
    ] {
        let td = v4_audio_td(fourcc, channels);
        let p = probe_mem(build_rm_file_with_audio(b"RV40", &td, 1000))
            .await
            .expect("synthetic rm v4");
        assert_eq!(p.file.audio_codec.as_deref(), Some(codec), "{fourcc:?}");
        assert_eq!(p.file.audio_channels, Some(channels as u32), "{fourcc:?}");
    }

    let mut td = vec![0u8; 16];
    td[0..4].copy_from_slice(b".ra\xfd");
    td[4..6].copy_from_slice(&3u16.to_be_bytes());
    let p = probe_mem(build_rm_file_with_audio(b"RV40", &td, 1000))
        .await
        .expect("synthetic rm v3");
    assert_eq!(p.file.audio_codec.as_deref(), Some("ra_144"));
    assert_eq!(p.file.audio_channels, Some(1));
}

#[tokio::test]
async fn rm_synthetic_audio_rejects_invalid_channel_count() {
    let td = v5_audio_td(b"cook", 9, 44_100);
    let p = probe_mem(build_rm_file_with_audio(b"RV40", &td, 1000))
        .await
        .expect("synthetic rm invalid channels");
    assert_eq!(p.file.audio_codec.as_deref(), Some("cook"));
    assert_eq!(p.file.audio_channels, None);

    let td = v4_audio_td(b"cook", 0);
    let p = probe_mem(build_rm_file_with_audio(b"RV40", &td, 1000))
        .await
        .expect("synthetic rm zero channels");
    assert_eq!(p.file.audio_codec.as_deref(), Some("cook"));
    assert_eq!(p.file.audio_channels, None);
}

fn v4_audio_td(fourcc: &[u8; 4], channels: u16) -> Vec<u8> {
    let mut td = vec![0u8; 56];
    td[0..4].copy_from_slice(b".ra\xfd");
    td[4..6].copy_from_slice(&4u16.to_be_bytes());
    td[8..12].copy_from_slice(b".ra4");
    td[48..50].copy_from_slice(&32_000u16.to_be_bytes());
    td[54..56].copy_from_slice(&channels.to_be_bytes());
    td.push(4);
    td.extend_from_slice(b"Int0");
    td.push(4);
    td.extend_from_slice(fourcc);
    td.extend_from_slice(&[0u8; 12]);
    td
}

fn v5_audio_td(fourcc: &[u8; 4], channels: u16, sample_rate: u16) -> Vec<u8> {
    let mut td = vec![0u8; 70];
    td[0..4].copy_from_slice(b".ra\xfd");
    td[4..6].copy_from_slice(&5u16.to_be_bytes());
    td[8..12].copy_from_slice(b".ra5");
    td[54..56].copy_from_slice(&sample_rate.to_be_bytes());
    td[56..60].copy_from_slice(&0x0000_0010u32.to_be_bytes());
    td[60..62].copy_from_slice(&channels.to_be_bytes());
    td[62..66].copy_from_slice(b"Int0");
    td[66..70].copy_from_slice(fourcc);
    td.extend_from_slice(&[0u8; 4]);
    td
}

fn rm_chunk(fourcc: &[u8; 4], body: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(fourcc);
    out.extend_from_slice(&((body.len() + 8) as u32).to_be_bytes());
    out.extend_from_slice(body);
    out
}

fn build_rm_file(video: &[u8; 4], audio: &[u8; 4], duration_ms: u32) -> Vec<u8> {
    build_rm_file_with_audio(video, &v4_audio_td(audio, 2), duration_ms)
}

fn build_rm_file_with_audio(video: &[u8; 4], td_a: &[u8], duration_ms: u32) -> Vec<u8> {
    let mut file = Vec::new();
    file.extend(rm_chunk(b".RMF", &[0u8; 10]));

    let mut prop = Vec::new();
    prop.extend_from_slice(&0u16.to_be_bytes()); // version
    prop.extend_from_slice(&100_000u32.to_be_bytes());
    prop.extend_from_slice(&100_000u32.to_be_bytes());
    prop.extend_from_slice(&4096u32.to_be_bytes());
    prop.extend_from_slice(&100u32.to_be_bytes());
    prop.extend_from_slice(&10u32.to_be_bytes());
    prop.extend_from_slice(&duration_ms.to_be_bytes());
    prop.extend_from_slice(&0u32.to_be_bytes());
    prop.extend_from_slice(&0u32.to_be_bytes());
    prop.extend_from_slice(&357u32.to_be_bytes());
    prop.extend_from_slice(&2u16.to_be_bytes());
    prop.extend_from_slice(&3u16.to_be_bytes());
    file.extend(rm_chunk(b"PROP", &prop));

    let mut mdpr_v = Vec::new();
    mdpr_v.extend_from_slice(&0u16.to_be_bytes()); // version
    mdpr_v.extend_from_slice(&0u16.to_be_bytes()); // stream number
    mdpr_v.extend_from_slice(&60_000u32.to_be_bytes());
    mdpr_v.extend_from_slice(&60_000u32.to_be_bytes());
    mdpr_v.extend_from_slice(&4096u32.to_be_bytes());
    mdpr_v.extend_from_slice(&15u32.to_be_bytes());
    mdpr_v.extend_from_slice(&0u32.to_be_bytes());
    mdpr_v.extend_from_slice(&0u32.to_be_bytes());
    mdpr_v.extend_from_slice(&duration_ms.to_be_bytes());
    mdpr_v.push(0);
    mdpr_v.push(0);
    let mut td_v = Vec::new();
    td_v.extend_from_slice(&34u32.to_be_bytes());
    td_v.extend_from_slice(b"VIDO");
    td_v.extend_from_slice(video);
    td_v.extend_from_slice(&320u16.to_be_bytes());
    td_v.extend_from_slice(&240u16.to_be_bytes());
    td_v.extend_from_slice(&[0u8; 18]);
    mdpr_v.extend_from_slice(&(td_v.len() as u32).to_be_bytes());
    mdpr_v.extend_from_slice(&td_v);
    file.extend(rm_chunk(b"MDPR", &mdpr_v));

    let mut mdpr_a = Vec::new();
    mdpr_a.extend_from_slice(&0u16.to_be_bytes());
    mdpr_a.extend_from_slice(&1u16.to_be_bytes());
    mdpr_a.extend_from_slice(&32_000u32.to_be_bytes());
    mdpr_a.extend_from_slice(&32_000u32.to_be_bytes());
    mdpr_a.extend_from_slice(&1024u32.to_be_bytes());
    mdpr_a.extend_from_slice(&192u32.to_be_bytes());
    mdpr_a.extend_from_slice(&0u32.to_be_bytes());
    mdpr_a.extend_from_slice(&0u32.to_be_bytes());
    mdpr_a.extend_from_slice(&duration_ms.to_be_bytes());
    mdpr_a.push(0);
    mdpr_a.push(0);
    mdpr_a.extend_from_slice(&(td_a.len() as u32).to_be_bytes());
    mdpr_a.extend_from_slice(td_a);
    file.extend(rm_chunk(b"MDPR", &mdpr_a));
    file
}

fn flv_tag(tag_type: u8, timestamp_ms: u32, payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    out.push(tag_type);
    let sz = payload.len() as u32;
    out.push((sz >> 16) as u8);
    out.push((sz >> 8) as u8);
    out.push(sz as u8);
    out.push((timestamp_ms >> 16) as u8);
    out.push((timestamp_ms >> 8) as u8);
    out.push(timestamp_ms as u8);
    out.push((timestamp_ms >> 24) as u8);
    out.extend_from_slice(&[0, 0, 0]);
    out.extend_from_slice(payload);
    out.extend_from_slice(&(11 + sz).to_be_bytes());
    out
}

fn flv_file(tags: &[Vec<u8>]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(b"FLV\x01\x05\x00\x00\x00\x09");
    out.extend_from_slice(&0u32.to_be_bytes());
    for t in tags {
        out.extend_from_slice(t);
    }
    out
}

fn flv_metadata_duration(duration: f64) -> Vec<u8> {
    let mut p = Vec::new();
    p.push(0x02);
    p.extend_from_slice(&10u16.to_be_bytes());
    p.extend_from_slice(b"onMetaData");
    p.push(0x08);
    p.extend_from_slice(&1u32.to_be_bytes());
    p.extend_from_slice(&8u16.to_be_bytes());
    p.extend_from_slice(b"duration");
    p.push(0x00);
    p.extend_from_slice(&duration.to_be_bytes());
    p.extend_from_slice(&[0, 0, 9]);
    p
}

fn flv_video_tag(ts: u32, keyframe: bool) -> Vec<u8> {
    // FrameType 1/2 high nibble, CodecID 2 (flv1) low nibble.
    let first = if keyframe { 0x12 } else { 0x22 };
    flv_tag(9, ts, &[first, 0, 0, 0, 0, 0, 0, 0])
}

fn flv_audio_tag(ts: u32) -> Vec<u8> {
    // AAC, 44.1 kHz, 16-bit, stereo + AAC sequence header (LC 44.1k stereo).
    flv_tag(8, ts, &[0xAF, 0x00, 0x12, 0x10])
}

#[tokio::test]
async fn flv_missing_or_zero_metadata_uses_last_tag_timestamp() {
    // No onMetaData at all.
    let tags = vec![
        flv_audio_tag(0),
        flv_video_tag(100, true),
        flv_audio_tag(250),
    ];
    let p = probe_mem(flv_file(&tags)).await.expect("flv no metadata");
    assert_eq!(p.container, Container::Flv);
    assert_eq!(p.file.duration_ms, Some(250));
    assert_eq!(p.file.video_codec.as_deref(), Some("flv1"));
    assert_eq!(p.file.audio_codec.as_deref(), Some("aac"));
    assert_eq!(p.file.audio_channels, Some(2));
    assert_eq!(p.file.tracks[0].kind, TrackKind::Audio);
    assert_eq!(p.file.tracks[1].kind, TrackKind::Video);

    // onMetaData present but duration is 0.
    let tags = vec![
        flv_tag(18, 0, &flv_metadata_duration(0.0)),
        flv_audio_tag(0),
        flv_video_tag(100, true),
        flv_audio_tag(375),
    ];
    let p = probe_mem(flv_file(&tags)).await.expect("flv zero meta");
    assert_eq!(p.file.duration_ms, Some(375));

    // Positive metadata duration is used as seconds -> ms.
    let tags = vec![
        flv_tag(18, 0, &flv_metadata_duration(1.5)),
        flv_audio_tag(0),
        flv_video_tag(100, true),
        flv_audio_tag(375),
    ];
    let p = probe_mem(flv_file(&tags)).await.expect("flv valid meta");
    assert_eq!(p.file.duration_ms, Some(1500));
}

fn mpeg_ps_pack() -> Vec<u8> {
    vec![
        0x00, 0x00, 0x01, 0xBA, 0x44, 0x00, 0x04, 0x00, 0x04, 0x01, 0x00, 0x06, 0xA3, 0xF8,
    ]
}

fn ps_pes_mp2(stream_id: u8, pts: Option<u64>, payload: &[u8]) -> Vec<u8> {
    let mut header_data = Vec::new();
    let mut flags2 = 0u8;
    if let Some(pts) = pts {
        flags2 = 0x80;
        let b0 = 0x21 | ((((pts >> 30) & 7) as u8) << 1);
        let b1 = (pts >> 22) as u8;
        let b2 = ((((pts >> 15) & 0x7f) as u8) << 1) | 1;
        let b3 = (pts >> 7) as u8;
        let b4 = (((pts & 0x7f) as u8) << 1) | 1;
        header_data.extend_from_slice(&[b0, b1, b2, b3, b4]);
    }
    let plen = 3 + header_data.len() + payload.len();
    let mut out = Vec::new();
    out.extend_from_slice(&[0, 0, 1, stream_id]);
    out.extend_from_slice(&(plen as u16).to_be_bytes());
    out.push(0x80);
    out.push(flags2);
    out.push(header_data.len() as u8);
    out.extend_from_slice(&header_data);
    out.extend_from_slice(payload);
    out
}

fn ps_padding(len: usize) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&[0, 0, 1, 0xBE]);
    out.extend_from_slice(&(len as u16).to_be_bytes());
    out.extend(std::iter::repeat_n(0xFFu8, len));
    out
}

#[tokio::test]
async fn ps_private_stream_1_lists_dts_lpcm_and_subtitle() {
    let mut file = mpeg_ps_pack();
    // MPEG-2 sequence header: 64x48.
    let video_payload = [
        0x00, 0x00, 0x01, 0xB3, 0x04, 0x00, 0x30, 0x20, 0x20, 0x00, 0x00, 0x01, 0xB5, 0x14, 0x8A,
        0x00, 0x01, 0x00, 0x04,
    ];
    file.extend(ps_pes_mp2(0xE0, Some(0), &video_payload));

    // DTS private stream (0x88): DVD sub-header (sid, frame count, pointer)
    // followed by a DTS core frame header.
    let dts_frame = dts_core_frame(9, true);
    let mut dts_payload = vec![0x88, 0x01, 0x00, 0x01];
    dts_payload.extend_from_slice(&dts_frame);
    file.extend(ps_pes_mp2(0xBD, Some(0), &dts_payload));

    // DVD LPCM (0xA0): sub-header + audio_data_info (2 channels in low 3 bits).
    let lpcm_payload = [0xA0, 0x01, 0x00, 0x01, 0x01, 0xAA, 0xBB];
    file.extend(ps_pes_mp2(0xBD, Some(0), &lpcm_payload));

    // DVD subpicture private stream 1 (0x20).
    let sub_payload = [0x20, 0x00, 0x04, 0xAA, 0xBB];
    file.extend(ps_pes_mp2(0xBD, Some(0), &sub_payload));

    file.extend(ps_padding(3000));
    file.extend(ps_pes_mp2(0xE0, Some(90_000), &video_payload));

    let p = probe_mem(file).await.expect("synthetic ps");
    assert_eq!(p.container, Container::MpegPs);
    assert_eq!(p.file.duration_ms, Some(1000));
    assert_eq!(p.file.width, Some(64));
    assert_eq!(p.file.height, Some(48));
    assert_eq!(p.file.video_codec.as_deref(), Some("mpeg2video"));
    assert_eq!(p.file.tracks.len(), 4);
    assert_eq!(p.file.tracks[0].codec.as_deref(), Some("mpeg2video"));
    assert_eq!(p.file.tracks[1].codec.as_deref(), Some("dts"));
    assert_eq!(p.file.tracks[1].kind, TrackKind::Audio);
    assert_eq!(p.file.tracks[1].channels, Some(6));
    assert_eq!(p.file.tracks[2].codec.as_deref(), Some("pcm_dvd"));
    assert_eq!(p.file.tracks[2].kind, TrackKind::Audio);
    assert_eq!(p.file.tracks[2].channels, Some(2));
    assert_eq!(p.file.tracks[3].codec.as_deref(), Some("dvd_subtitle"));
    assert_eq!(p.file.tracks[3].kind, TrackKind::Subtitle);
}

#[tokio::test]
async fn ps_vob_duration_sanity_rejects_low_bitrate() {
    let mut file = mpeg_ps_pack();
    let video_payload = [
        0x00, 0x00, 0x01, 0xB3, 0x04, 0x00, 0x30, 0x20, 0x20, 0x00, 0x00, 0x01, 0xB5, 0x14, 0x8A,
        0x00, 0x01, 0x00, 0x04,
    ];
    // 10 second span in a small file => < 20 kbps.
    file.extend(ps_pes_mp2(0xE0, Some(0), &video_payload));
    file.extend(ps_pes_mp2(0xE0, Some(900_000), &video_payload));
    let p = probe_mem(file).await.expect("low bitrate ps");
    assert_eq!(p.file.duration_ms, None);
    assert_eq!(p.file.bit_rate_bps, None);
}

#[tokio::test]
async fn legacy_read_budgets() {
    // ASF: header only, even with 2 MiB appended.
    let mut asf = fixture("sample.asf");
    asf.extend(vec![0u8; 2 * 1024 * 1024]);
    let src = MemSource::new(asf);
    let p = velox_probe::probe_media(&src, "big.asf", &ProbeLimits::default())
        .await
        .expect("asf budget");
    assert_eq!(p.file.duration_ms, Some(1064));
    eprintln!("asf-big: req={} bytes={}", p.requests, p.bytes_read);
    assert!(p.requests <= 6, "requests={}", p.requests);
    assert!(p.bytes_read <= 1024 * 1024, "bytes={}", p.bytes_read);

    // RealMedia: header only, DATA and trailing index are skipped.
    let mut rm = fixture("sample.rm");
    rm.extend(vec![0u8; 2 * 1024 * 1024]);
    let src = MemSource::new(rm);
    let p = velox_probe::probe_media(&src, "big.rm", &ProbeLimits::default())
        .await
        .expect("rm budget");
    assert_eq!(p.file.duration_ms, Some(1008));
    eprintln!("rm-big: req={} bytes={}", p.requests, p.bytes_read);
    assert!(p.requests <= 6, "requests={}", p.requests);
    assert!(p.bytes_read <= 1024 * 1024, "bytes={}", p.bytes_read);

    // FLV with onMetaData present.
    let src = MemSource::new(fixture("sample.flv"));
    let p = velox_probe::probe_media(&src, "small.flv", &ProbeLimits::default())
        .await
        .expect("flv budget");
    assert_eq!(p.file.duration_ms, Some(623));
    assert!(p.requests <= 6 && p.bytes_read <= 1024 * 1024);

    // Large FLV with metadata omitted: head scan stops after a few tags and
    // the last tag timestamp is found in a bounded tail window.
    let mut tags = vec![flv_audio_tag(0), flv_video_tag(100, true)];
    for i in 1..=8 {
        tags.push(flv_audio_tag(i * 20));
    }
    // A large intermediate video tag.
    let big_video = flv_tag(9, 200, &{
        let mut v = vec![0x12u8];
        v.extend(std::iter::repeat_n(0u8, 1_500_000));
        v
    });
    tags.push(big_video);
    tags.push(flv_audio_tag(5000));
    let file = flv_file(&tags);
    assert!(file.len() > 1_500_000);
    let src = MemSource::new(file);
    let p = velox_probe::probe_media(&src, "big.flv", &ProbeLimits::default())
        .await
        .expect("big flv");
    assert_eq!(p.file.duration_ms, Some(5000));
    eprintln!("flv-big-no-meta: req={} bytes={}", p.requests, p.bytes_read);
    assert!(p.requests <= 6, "requests={}", p.requests);
    assert!(p.bytes_read <= 1024 * 1024, "bytes={}", p.bytes_read);

    // PS with padding: head + tail stay below 4 MiB.
    let src = MemSource::new(fixture("sample.mpg"));
    let p = velox_probe::probe_media(&src, "small.mpg", &ProbeLimits::default())
        .await
        .expect("ps budget");
    assert!(p.bytes_read <= 4 * 1024 * 1024);
}

#[tokio::test]
async fn legacy_extensions_are_checked_by_content() {
    let src = MemSource::new(fixture("sample.asf"));
    let p = velox_probe::probe_media(&src, "wrong.mkv", &ProbeLimits::default())
        .await
        .expect("content detection");
    assert_eq!(p.container, Container::Asf);

    let err = probe_mem(b"FLV not really a media file".to_vec())
        .await
        .unwrap_err();
    assert!(matches!(
        err,
        ProbeError::Unsupported | ProbeError::Malformed(_)
    ));
}

#[tokio::test]
async fn ps_vob_duration_wrap_and_reset() {
    let video_payload = [
        0x00, 0x00, 0x01, 0xB3, 0x04, 0x00, 0x30, 0x20, 0x20, 0x00, 0x00, 0x01, 0xB5, 0x14, 0x8A,
        0x00, 0x01, 0x00, 0x04,
    ];
    // True 33-bit wrap with a 1 second span and enough bytes for >= 20 kbps.
    let mut wrap = mpeg_ps_pack();
    wrap.extend(ps_pes_mp2(
        0xE0,
        Some((1u64 << 33) - 45_000),
        &video_payload,
    ));
    wrap.extend(ps_padding(3000));
    wrap.extend(ps_pes_mp2(0xE0, Some(45_000), &video_payload));
    let p = probe_mem(wrap).await.expect("ps wrap");
    assert_eq!(p.file.duration_ms, Some(1000));

    // Backward jump of 9 seconds: naive wrap would be ~26.5 hours => unknown.
    let mut reset = mpeg_ps_pack();
    reset.extend(ps_pes_mp2(0xE0, Some(900_000), &video_payload));
    reset.extend(ps_padding(3000));
    reset.extend(ps_pes_mp2(0xE0, Some(90_000), &video_payload));
    let p = probe_mem(reset).await.expect("ps reset");
    assert_eq!(p.file.duration_ms, None);
}

#[tokio::test]
async fn ps_duration_counts_a_stream_that_ends_well_before_the_file_does() {
    let video = [
        0x00, 0x00, 0x01, 0xB3, 0x04, 0x00, 0x30, 0x20, 0x20, 0x00, 0x00, 0x01, 0xB5, 0x14, 0x8A,
        0x00, 0x01, 0x00, 0x04,
    ];
    let mut file = mpeg_ps_pack();
    file.extend(ps_pes_mp2(0xE0, Some(0), &video));
    file.extend(ps_pes_mp2(0xC0, Some(0), &[0xFF, 0xFD, 0x80, 0x00]));
    file.extend(ps_pes_mp2(0xC0, Some(180_000), &[0xFF, 0xFD, 0x80, 0x00]));
    // More than the first tail window lies between the sound and the end.
    for _ in 0..5 {
        file.extend(ps_padding(60_000));
    }
    file.extend(ps_pes_mp2(0xE0, Some(90_000), &video));

    let p = probe_mem(file).await.expect("synthetic ps");
    assert_eq!(p.file.duration_ms, Some(2000));
}
