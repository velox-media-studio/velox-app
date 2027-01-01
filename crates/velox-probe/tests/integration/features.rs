use crate::common;

use common::*;
use velox_model::library::TrackKind;
use velox_model::HdrFormat;
use velox_probe::Container;

fn mkv_single_track(track: MkvTrackSpec, cluster: Option<Vec<u8>>, duration_ms: f64) -> Vec<u8> {
    let info = mkv_info(Some(duration_ms), 1_000_000);
    let tracks = mkv_tracks(&[track]);
    let mut seg = Vec::new();
    seg.extend(info);
    seg.extend(tracks);
    if let Some(c) = cluster {
        seg.extend(c);
    }
    mkv_file_with_segment(&seg)
}

#[tokio::test]
async fn matroska_dolby_vision_mapping_and_nal62() {
    let mut video = MkvTrackSpec::video(1, "V_MPEGH/ISO/HEVC");
    video.width = Some(1920);
    video.height = Some(1080);
    video.crop_top = 140;
    video.crop_bottom = 140;
    video.codec_private = minimal_hvcc(2, 2);
    let dv = dvcc(8, 1, 6);
    let mut extra = Vec::new();
    let mut mapping = Vec::new();
    mapping.extend(ebml_el(0x41E7, b"dvcC"));
    mapping.extend(ebml_el(0x41ED, &dv));
    extra.extend(ebml_el(0x41E4, &mapping));
    video.extra = extra;

    let file = mkv_single_track(video, None, 1000.0);
    let p = probe_mem(file).await.expect("dv mkv");
    assert_eq!(p.container, Container::Matroska);
    assert_eq!(p.file.hdr_format, Some(HdrFormat::DolbyVision));
    assert_eq!(
        p.file.tracks[0].profile.as_deref(),
        Some("Dolby Vision 8.1")
    );
    // 1920x1080 minus 140+140 top/bottom crop.
    assert_eq!(p.file.width, Some(1920));
    assert_eq!(p.file.height, Some(800));

    // Old file without BlockAdditionMapping: HEVC NAL type 62 in first frame.
    let mut old = MkvTrackSpec::video(1, "V_MPEGH/ISO/HEVC");
    old.width = Some(64);
    old.height = Some(48);
    old.codec_private = minimal_hvcc(2, 2);
    let nal62 = hevc_nal_type(62, &[0u8; 8]);
    let block = mkv_simple_block(1, &length_prefixed(&[&nal62]), 0);
    let cluster = mkv_cluster(&[block], 0);
    let file = mkv_single_track(old, Some(cluster), 1000.0);
    let p = probe_mem(file).await.expect("old dv mkv");
    assert_eq!(p.file.hdr_format, Some(HdrFormat::DolbyVision));
    assert_eq!(p.file.tracks[0].profile.as_deref(), Some("Dolby Vision"));
    assert!(!p.partial);
}

#[tokio::test]
async fn hdr10plus_hlg_sdr_and_unknown_hdr() {
    // HDR10+ SEI in first HEVC frame with container PQ transfer.
    let mut video = MkvTrackSpec::video(1, "V_MPEGH/ISO/HEVC");
    video.width = Some(64);
    video.height = Some(48);
    video.codec_private = minimal_hvcc(2, 2);
    video.transfer = Some(16);
    let sei = hevc_sei_hdr10plus_nal();
    let block = mkv_simple_block(1, &length_prefixed(&[&sei]), 0);
    let cluster = mkv_cluster(&[block], 0);
    let p = probe_mem(mkv_single_track(video, Some(cluster), 1000.0))
        .await
        .expect("hdr10+ mkv");
    assert_eq!(p.file.hdr_format, Some(HdrFormat::Hdr10Plus));
    assert_eq!(p.file.tracks[0].profile.as_deref(), Some("Main 10"));

    // HLG signalled in Matroska Colour.
    let mut video = MkvTrackSpec::video(1, "V_MPEGH/ISO/HEVC");
    video.width = Some(64);
    video.height = Some(48);
    video.codec_private = minimal_hvcc(2, 2);
    video.transfer = Some(18);
    let cluster = mkv_cluster(&[], 0);
    let p = probe_mem(mkv_single_track(video, Some(cluster), 1000.0))
        .await
        .expect("hlg mkv");
    assert_eq!(p.file.hdr_format, Some(HdrFormat::Hlg));

    // Explicit SDR transfer.
    let mut video = MkvTrackSpec::video(1, "V_MPEG4/ISO/AVC");
    video.width = Some(64);
    video.height = Some(48);
    video.codec_private = minimal_avcc(100, 0);
    video.transfer = Some(1);
    let p = probe_mem(mkv_single_track(video, None, 1000.0))
        .await
        .expect("sdr mkv");
    assert_eq!(p.file.hdr_format, Some(HdrFormat::Sdr));
    assert_eq!(p.file.tracks[0].profile.as_deref(), Some("High"));

    // No color information at all is unknown, not guessed as SDR.
    let mut video = MkvTrackSpec::video(1, "V_MPEG4/ISO/AVC");
    video.width = Some(64);
    video.height = Some(48);
    video.codec_private = minimal_avcc(77, 0);
    let p = probe_mem(mkv_single_track(video, None, 1000.0))
        .await
        .expect("unknown hdr mkv");
    assert_eq!(p.file.hdr_format, None);
    assert_eq!(p.file.tracks[0].profile.as_deref(), Some("Main"));
}

#[tokio::test]
async fn matroska_audio_profiles_atmos_joc_and_dts() {
    // TrueHD with object presentation bit set.
    for (atmos, expected_profile) in [(true, Some("Atmos")), (false, None)] {
        let mut audio = MkvTrackSpec::audio(1, "A_TRUEHD", 8);
        audio.channels = Some(8);
        let frame = truehd_atmos_header(atmos);
        let cluster = mkv_cluster(&[mkv_simple_block(1, &frame, 0x80)], 0);
        let p = probe_mem(mkv_single_track(audio, Some(cluster), 1000.0))
            .await
            .expect("truehd");
        assert_eq!(p.file.audio_codec.as_deref(), Some("truehd"));
        assert_eq!(p.file.audio_channels, Some(8));
        assert_eq!(p.file.has_atmos, atmos);
        assert_eq!(p.file.tracks[0].profile.as_deref(), expected_profile);
    }

    // E-AC-3 with and without JOC.
    for (atmos, expected_profile) in [(true, Some("Atmos")), (false, None)] {
        let audio = MkvTrackSpec::audio(1, "A_EAC3", 6);
        let frame = eac3_joc_frame(atmos);
        let cluster = mkv_cluster(&[mkv_simple_block(1, &frame, 0x80)], 0);
        let p = probe_mem(mkv_single_track(audio, Some(cluster), 1000.0))
            .await
            .expect("eac3");
        assert_eq!(p.file.audio_codec.as_deref(), Some("eac3"));
        assert_eq!(p.file.audio_channels, Some(6));
        assert_eq!(p.file.has_atmos, atmos);
        assert_eq!(p.file.tracks[0].profile.as_deref(), expected_profile);
    }

    // DTS core only.
    let audio = MkvTrackSpec::audio(1, "A_DTS", 6);
    let frame = dts_core_frame(9, true);
    let cluster = mkv_cluster(&[mkv_simple_block(1, &frame, 0x80)], 0);
    let p = probe_mem(mkv_single_track(audio, Some(cluster), 1000.0))
        .await
        .expect("dts core");
    assert_eq!(p.file.tracks[0].profile.as_deref(), Some("DTS"));

    // DTS-HD HRA, DTS-HD MA and DTS:X from the extension substream headers.
    for (frame, expected) in [
        (dts_substream_frame(0x020, 0, false, false), "DTS-HD HRA"),
        (dts_substream_frame(0x200, 0, false, false), "DTS-HD MA"),
        (dts_substream_frame(0x200, 0, true, false), "DTS:X"),
        (dts_substream_frame(0, 1, false, true), "DTS:X"),
    ] {
        let audio = MkvTrackSpec::audio(1, "A_DTS", 8);
        let cluster = mkv_cluster(&[mkv_simple_block(1, &frame, 0x80)], 0);
        let p = probe_mem(mkv_single_track(audio, Some(cluster), 1000.0))
            .await
            .expect("dts-hd");
        assert_eq!(p.file.tracks[0].profile.as_deref(), Some(expected));
    }
}

#[tokio::test]
async fn matroska_subtitles_languages_crop_and_chapter_choice() {
    let mut tracks = Vec::new();
    let mut video = MkvTrackSpec::video(1, "V_MPEG4/ISO/AVC");
    video.width = Some(1920);
    video.height = Some(1080);
    video.crop_left = 4;
    video.crop_right = 4;
    video.crop_top = 140;
    video.crop_bottom = 140;
    video.codec_private = minimal_avcc(100, 0);
    tracks.push(video);

    let mut g = MkvTrackSpec::subtitle(2, "S_HDMV/PGS");
    g.language_bcp47 = Some("zh-Hant-HK".into());
    g.name = Some("PGS".into());
    g.forced = true;
    tracks.push(g);
    let mut v = MkvTrackSpec::subtitle(3, "S_VOBSUB");
    v.language = Some("yue".into());
    tracks.push(v);
    let mut w = MkvTrackSpec::subtitle(4, "S_TEXT/WEBVTT");
    w.language = Some("jpn".into());
    tracks.push(w);
    let mut u = MkvTrackSpec::subtitle(5, "S_HDMV/PGS");
    u.language = Some("und".into());
    tracks.push(u);
    let mut none = MkvTrackSpec::subtitle(6, "S_HDMV/PGS");
    none.language = None;
    tracks.push(none);

    let chapters = mkv_chapters(&[
        TestEdition {
            default: false,
            chapters: vec![TestChapter {
                start_ms: 0,
                displays: vec![(Some("eng"), None, "Wrong Edition")],
            }],
        },
        TestEdition {
            default: true,
            chapters: vec![
                TestChapter {
                    start_ms: 1000,
                    displays: vec![
                        (Some("eng"), None, "English First"),
                        (Some("chi"), None, "中文优先"),
                    ],
                },
                TestChapter {
                    start_ms: 2000,
                    displays: vec![(Some("eng"), None, "English Only")],
                },
            ],
        },
    ]);

    let mut seg = Vec::new();
    seg.extend(mkv_info(Some(3000.0), 1_000_000));
    seg.extend(mkv_tracks(&tracks));
    seg.extend(chapters);
    let p = probe_mem(mkv_file_with_segment(&seg))
        .await
        .expect("mkv tracks");

    assert_eq!(p.file.width, Some(1912));
    assert_eq!(p.file.height, Some(800));
    let subs: Vec<_> = p
        .file
        .tracks
        .iter()
        .filter(|t| t.kind == TrackKind::Subtitle)
        .collect();
    assert_eq!(subs.len(), 5);
    assert_eq!(subs[0].codec.as_deref(), Some("hdmv_pgs_subtitle"));
    assert_eq!(subs[0].language.as_deref(), Some("zh-Hant-HK"));
    assert_eq!(subs[0].title.as_deref(), Some("PGS"));
    assert!(subs[0].is_forced);
    assert_eq!(subs[0].order, 0);
    assert_eq!(subs[1].codec.as_deref(), Some("dvd_subtitle"));
    assert_eq!(subs[1].language.as_deref(), Some("yue"));
    assert_eq!(subs[2].codec.as_deref(), Some("webvtt"));
    assert_eq!(subs[2].language.as_deref(), Some("ja"));
    assert_eq!(subs[3].language, None);
    assert_eq!(subs[4].language, None);
    assert_eq!(subs[0].stream_index, 1);
    assert_eq!(subs[4].stream_index, 5);

    assert_eq!(p.chapters.len(), 2);
    assert_eq!(p.chapters[0].start_ms, 1000);
    assert_eq!(p.chapters[0].title.as_deref(), Some("中文优先"));
    assert_eq!(p.chapters[1].start_ms, 2000);
    assert_eq!(p.chapters[1].title.as_deref(), Some("English Only"));
}

fn minimal_mp4(moov_children: Vec<u8>) -> Vec<u8> {
    let mut out = mp4_ftyp(b"isom");
    out.extend(mp4_box(b"moov", &moov_children));
    out
}

#[tokio::test]
async fn mp4_chpl_mehd_dolby_vision_and_chapter_track() {
    // chpl-only chapters.
    let video_trak = mp4_video_trak(
        1,
        64,
        48,
        mp4_video_sample_entry(b"avc1", 64, 48, &mp4_box(b"avcC", &minimal_avcc(100, 0))),
        &[],
    );
    let mut moov = mp4_mvhd(1000, 1000, 0);
    moov.extend(video_trak);
    moov.extend(mp4_udta_chpl(&[(0, "First"), (5_000_000, "第二")]));
    let p = probe_mem(minimal_mp4(moov)).await.expect("mp4 chpl");
    assert_eq!(p.container, Container::Mp4);
    assert_eq!(p.file.duration_ms, Some(1000));
    assert_eq!(p.chapters.len(), 2);
    assert_eq!(p.chapters[0].title.as_deref(), Some("First"));
    assert_eq!(p.chapters[1].start_ms, 500);
    assert_eq!(p.chapters[1].title.as_deref(), Some("第二"));

    // mehd fragment duration with empty mvhd duration.
    let video_trak = mp4_video_trak(
        1,
        64,
        48,
        mp4_video_sample_entry(b"avc1", 64, 48, &mp4_box(b"avcC", &minimal_avcc(100, 0))),
        &[],
    );
    let mut moov = mp4_mvhd(1000, 0, 0);
    moov.extend(mp4_box(
        b"mvex",
        &mp4_fullbox(b"mehd", 0, 0, &2000u32.to_be_bytes()),
    ));
    moov.extend(video_trak);
    let p = probe_mem(minimal_mp4(moov)).await.expect("mp4 mehd");
    assert_eq!(p.file.duration_ms, Some(2000));

    // Dolby Vision dvcC box inside hvc1 sample entry, profile 5.
    let mut entry_children = mp4_box(b"hvcC", &minimal_hvcc(2, 2));
    entry_children.extend(mp4_box(b"dvcC", &dvcc(5, 0, 0)));
    let video_trak = mp4_video_trak(
        1,
        1920,
        1080,
        mp4_video_sample_entry(b"hvc1", 1920, 1080, &entry_children),
        &[],
    );
    let mut moov = mp4_mvhd(1000, 1000, 0);
    moov.extend(video_trak);
    let p = probe_mem(minimal_mp4(moov)).await.expect("mp4 dv");
    assert_eq!(p.file.hdr_format, Some(HdrFormat::DolbyVision));
    assert_eq!(p.file.tracks[0].profile.as_deref(), Some("Dolby Vision 5"));

    // DV fourcc alone (dvh1) with no configuration box.
    let video_trak = mp4_video_trak(
        1,
        64,
        48,
        mp4_video_sample_entry(b"dvh1", 64, 48, &mp4_box(b"hvcC", &minimal_hvcc(2, 2))),
        &[],
    );
    let mut moov = mp4_mvhd(1000, 1000, 0);
    moov.extend(video_trak);
    let p = probe_mem(minimal_mp4(moov)).await.expect("mp4 dvh1");
    assert_eq!(p.file.hdr_format, Some(HdrFormat::DolbyVision));

    // Chapter track works when chpl is not present: rename chpl to free.
    let mut bytes = fixture("multi.mp4");
    let pos = bytes
        .windows(4)
        .position(|w| w == b"chpl")
        .expect("chpl box in fixture");
    bytes[pos..pos + 4].copy_from_slice(b"free");
    let p = probe_mem(bytes).await.expect("chapter track only");
    assert_eq!(p.chapters.len(), 2);
    assert_eq!(p.chapters[0].title.as_deref(), Some("第一章"));
    assert_eq!(p.chapters[1].start_ms, 500);
}

#[tokio::test]
async fn ts_dovi_descriptor_and_first_frame_audio() {
    let desc = {
        let dv = dvcc(8, 1, 6);
        let mut d = vec![0xB0, dv.len() as u8];
        d.extend_from_slice(&dv);
        d
    };
    let pmt = ts_pmt(
        0x101,
        &[],
        &[
            (0x24, 0x101, desc),
            (0x83, 0x102, Vec::new()),
            (0x84, 0x103, Vec::new()),
        ],
    );
    let mut file = Vec::new();
    file.extend(ts_packet(0, true, &ts_pat(1, 0x100), 0));
    file.extend(ts_packet(0x100, true, &pmt, 0));
    let thd = truehd_atmos_header(true);
    for pkt in ts_pes_packets(0x102, 0xBD, Some(0), &thd) {
        file.extend(pkt);
    }
    let eac3 = eac3_joc_frame(true);
    for pkt in ts_pes_packets(0x103, 0xBD, Some(9000), &eac3) {
        file.extend(pkt);
    }
    let p = probe_mem(file).await.expect("ts features");
    assert_eq!(p.container, Container::MpegTs);
    assert_eq!(p.file.tracks.len(), 3);
    assert_eq!(p.file.video_codec.as_deref(), Some("hevc"));
    assert_eq!(p.file.hdr_format, Some(HdrFormat::DolbyVision));
    assert_eq!(
        p.file.tracks[0].profile.as_deref(),
        Some("Dolby Vision 8.1")
    );
    assert_eq!(p.file.tracks[1].codec.as_deref(), Some("truehd"));
    assert_eq!(p.file.tracks[1].profile.as_deref(), Some("Atmos"));
    assert!(!p.file.tracks[1].is_default);
    // Default audio falls back to first audio track (TrueHD Atmos).
    assert_eq!(p.file.audio_codec.as_deref(), Some("truehd"));
    assert!(p.file.has_atmos);
    assert_eq!(p.file.tracks[2].codec.as_deref(), Some("eac3"));
    assert_eq!(p.file.tracks[2].profile.as_deref(), Some("Atmos"));
    assert_eq!(p.file.tracks[2].channels, Some(6));
}
