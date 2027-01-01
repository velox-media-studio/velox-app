//! Frame rate of every container, and HDR10+ next to Dolby Vision.

use crate::common;

use common::*;
use velox_model::HdrFormat;

#[tokio::test]
async fn every_container_states_its_frame_rate() {
    let cases = [
        // DefaultDuration of the video track.
        ("multi.mkv", Some(5_000)),
        ("sample.webm", Some(5_000)),
        ("moov_front.mp4", Some(5_000)),
        ("moov_back.mp4", Some(5_000)),
        ("sample.mov", Some(5_000)),
        ("sample.avi", Some(5_000)),
        ("sample.ts", Some(5_000)),
        ("sample.m2ts", Some(5_000)),
        ("sample.mpg", Some(5_000)),
        ("sample.vob", Some(5_000)),
        ("sample.flv", Some(5_000)),
        ("sample.rm", Some(5_000)),
        // No field says it.
        ("sample.asf", None),
    ];
    for (name, expected) in cases {
        let probe = probe_mem(fixture(name)).await.expect(name);
        assert_eq!(probe.file.frame_rate_milli, expected, "{name}");
    }
}

/// An HEVC frame whose only unit announces HDR10+.
fn hdr10plus_frame() -> Vec<u8> {
    length_prefixed(&[&hevc_sei_hdr10plus_nal()])
}

#[tokio::test]
async fn matroska_dolby_vision_with_hdr10plus() {
    let mut video = MkvTrackSpec::video(1, "V_MPEGH/ISO/HEVC");
    video.width = Some(64);
    video.height = Some(48);
    video.codec_private = minimal_hvcc(2, 2);
    let mut mapping = ebml_el(0x41E7, b"dvcC");
    mapping.extend(ebml_el(0x41ED, &dvcc(8, 1, 6)));
    video.extra = ebml_el(0x41E4, &mapping);
    let cluster = mkv_cluster(&[mkv_simple_block(1, &hdr10plus_frame(), 0)], 0);
    let mut segment = mkv_info(Some(1000.0), 1_000_000);
    segment.extend(mkv_tracks(&[video]));
    segment.extend(cluster);

    let probe = probe_mem(mkv_file_with_segment(&segment))
        .await
        .expect("mkv");
    assert_eq!(probe.file.hdr_format, Some(HdrFormat::DolbyVision));
    assert!(probe.file.has_hdr10_plus);
}

#[tokio::test]
async fn mp4_dolby_vision_with_hdr10plus() {
    let sample = hdr10plus_frame();
    let mut entry = mp4_box(b"hvcC", &minimal_hvcc(2, 2));
    entry.extend(mp4_box(b"dvcC", &dvcc(8, 1, 6)));
    let build = |sample_offset: u32| {
        let mut stts = 1u32.to_be_bytes().to_vec();
        stts.extend(60u32.to_be_bytes());
        stts.extend(1000u32.to_be_bytes());
        let mut stsz = (sample.len() as u32).to_be_bytes().to_vec();
        stsz.extend(60u32.to_be_bytes());
        let mut stco = 1u32.to_be_bytes().to_vec();
        stco.extend(sample_offset.to_be_bytes());
        let mut stbl = mp4_stsd(&[mp4_video_sample_entry(b"hvc1", 64, 48, &entry)]);
        stbl.extend(mp4_fullbox(b"stts", 0, 0, &stts));
        stbl.extend(mp4_fullbox(b"stsz", 0, 0, &stsz));
        stbl.extend(mp4_fullbox(b"stco", 0, 0, &stco));
        let mut mdia = mp4_mdhd(60_000, 60_000, "und");
        mdia.extend(mp4_hdlr(b"vide", "VideoHandler"));
        mdia.extend(mp4_box(b"minf", &mp4_box(b"stbl", &stbl)));
        let mut trak = mp4_tkhd(1, 1000, 64, 48, false);
        trak.extend(mp4_box(b"mdia", &mdia));
        let mut moov = mp4_mvhd(1000, 1000, 0);
        moov.extend(mp4_box(b"trak", &trak));
        let mut file = mp4_ftyp(b"isom");
        file.extend(mp4_box(b"moov", &moov));
        file
    };
    let offset = build(0).len() as u32 + 8;
    let mut file = build(offset);
    file.extend(mp4_box(b"mdat", &sample));

    let probe = probe_mem(file).await.expect("mp4");
    assert_eq!(probe.file.hdr_format, Some(HdrFormat::DolbyVision));
    assert!(probe.file.has_hdr10_plus);
    assert_eq!(probe.file.frame_rate_milli, Some(60_000));
}
