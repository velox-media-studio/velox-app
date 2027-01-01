use crate::common;

use common::{fixture, fixture_names, probe_mem};
use velox_model::library::TrackKind;
use velox_model::HdrFormat;
use velox_probe::Container;

#[tokio::test]
async fn fixture_directory_is_small_and_generated() {
    let names = fixture_names();
    assert!(
        names.len() >= 11,
        "expected committed fixtures, got {names:?}"
    );
    let mut total = 0u64;
    for name in &names {
        total += fixture(name).len() as u64;
    }
    assert!(total <= 400 * 1024, "fixtures exceed 400 KiB: {total}");
    let script = format!("{}/tests/fixtures/generate.sh", env!("CARGO_MANIFEST_DIR"));
    assert!(std::path::Path::new(&script).exists());
}

#[tokio::test]
async fn mkv_multitrack_chapters_cover_and_language() {
    let p = probe_mem(fixture("multi.mkv")).await.expect("probe mkv");
    assert_eq!(p.container, Container::Matroska);
    assert!(!p.partial);
    assert_eq!(p.file.duration_ms, Some(1128));
    assert_eq!(p.file.width, Some(64));
    assert_eq!(p.file.height, Some(48));
    assert_eq!(p.file.video_codec.as_deref(), Some("h264"));
    assert_eq!(p.file.audio_codec.as_deref(), Some("aac"));
    assert_eq!(p.file.audio_channels, Some(2));
    assert!(!p.file.has_atmos);
    assert_eq!(p.file.hdr_format, None);

    // The JPEG cover attachment is not a track and never becomes the main video.
    assert_eq!(p.file.tracks.len(), 5);
    let video = p
        .file
        .tracks
        .iter()
        .find(|t| t.kind == TrackKind::Video)
        .unwrap();
    assert_eq!(video.codec.as_deref(), Some("h264"));
    assert_eq!(video.stream_index, 0);
    assert_eq!(video.order, 0);

    let audio: Vec<_> = p
        .file
        .tracks
        .iter()
        .filter(|t| t.kind == TrackKind::Audio)
        .collect();
    assert_eq!(audio.len(), 2);
    assert_eq!(audio[0].language.as_deref(), Some("zh"));
    assert_eq!(audio[0].title.as_deref(), Some("国语"));
    assert_eq!(audio[0].channels, Some(2));
    assert_eq!(audio[0].order, 0);
    assert_eq!(audio[1].language.as_deref(), Some("en"));
    assert_eq!(audio[1].title.as_deref(), Some("English"));
    assert_eq!(audio[1].order, 1);

    let subs: Vec<_> = p
        .file
        .tracks
        .iter()
        .filter(|t| t.kind == TrackKind::Subtitle)
        .collect();
    assert_eq!(subs.len(), 2);
    assert_eq!(subs[0].codec.as_deref(), Some("subrip"));
    assert_eq!(subs[0].language.as_deref(), Some("zh"));
    assert_eq!(subs[0].title.as_deref(), Some("中文"));
    assert!(subs[0].is_default);
    assert!(subs[0].is_forced);
    assert_eq!(subs[1].codec.as_deref(), Some("ass"));
    assert_eq!(subs[1].language.as_deref(), Some("en"));
    assert_eq!(subs[1].title.as_deref(), Some("English ASS"));
    assert!(!subs[1].is_forced);

    assert_eq!(p.chapters.len(), 2);
    assert_eq!(p.chapters[0].start_ms, 0);
    assert_eq!(p.chapters[0].title.as_deref(), Some("第一章"));
    assert_eq!(p.chapters[1].start_ms, 500);
    assert_eq!(p.chapters[1].title.as_deref(), Some("Chapter Two"));

    // Default audio falls back to the first audio track when none is marked.
    assert_eq!(p.file.bit_rate_bps, Some((6620u64 * 8 * 1000) / 1128));
}

#[tokio::test]
async fn mp4_multitrack_chapters_titles_and_forced_subtitle() {
    let bytes = fixture("multi.mp4");
    let len = bytes.len() as u64;
    let p = probe_mem(bytes).await.expect("probe mp4");
    assert_eq!(p.container, Container::Mp4);
    assert_eq!(p.file.duration_ms, Some(1000));
    assert_eq!(p.file.width, Some(64));
    assert_eq!(p.file.height, Some(48));
    assert_eq!(p.file.video_codec.as_deref(), Some("h264"));
    assert_eq!(p.file.audio_codec.as_deref(), Some("aac"));
    assert_eq!(p.file.audio_channels, Some(2));
    // Chapter track and metadata data track are excluded from media tracks.
    assert_eq!(p.file.tracks.len(), 5);
    let audio: Vec<_> = p
        .file
        .tracks
        .iter()
        .filter(|t| t.kind == TrackKind::Audio)
        .collect();
    assert_eq!(audio.len(), 2);
    assert_eq!(audio[0].language.as_deref(), Some("zh"));
    assert_eq!(audio[0].title.as_deref(), Some("国语"));
    assert!(audio[0].is_default);
    assert_eq!(audio[1].language.as_deref(), Some("en"));
    assert_eq!(audio[1].title.as_deref(), Some("English"));
    assert!(!audio[1].is_default);
    let subs: Vec<_> = p
        .file
        .tracks
        .iter()
        .filter(|t| t.kind == TrackKind::Subtitle)
        .collect();
    assert_eq!(subs.len(), 2);
    assert_eq!(subs[0].codec.as_deref(), Some("mov_text"));
    assert!(subs[0].is_default && subs[0].is_forced);
    assert_eq!(subs[1].codec.as_deref(), Some("mov_text"));
    assert!(!subs[1].is_forced);
    assert_eq!(p.chapters.len(), 2);
    assert_eq!(p.chapters[0].title.as_deref(), Some("第一章"));
    assert_eq!(p.chapters[1].start_ms, 500);
    assert_eq!(p.chapters[1].title.as_deref(), Some("Chapter Two"));
    assert_eq!(p.file.bit_rate_bps, Some((len * 8 * 1000) / 1000));
}

#[tokio::test]
async fn hdr_formats_are_detected() {
    let hdr = probe_mem(fixture("hdr10.mp4")).await.expect("probe hdr10");
    assert_eq!(hdr.container, Container::Mp4);
    assert_eq!(hdr.file.hdr_format, Some(HdrFormat::Hdr10));
    assert_eq!(hdr.file.video_codec.as_deref(), Some("hevc"));
    assert_eq!(hdr.file.width, Some(64));
    assert_eq!(hdr.file.height, Some(48));
    assert_eq!(hdr.file.tracks[0].profile.as_deref(), Some("Main 10"));

    let hlg = probe_mem(fixture("hlg.mp4")).await.expect("probe hlg");
    assert_eq!(hlg.file.hdr_format, Some(HdrFormat::Hlg));
    assert_eq!(hlg.file.video_codec.as_deref(), Some("hevc"));
}

#[tokio::test]
async fn mp4_layouts_fragmented_rotated_and_quicktime() {
    for name in ["moov_front.mp4", "moov_back.mp4"] {
        let p = probe_mem(fixture(name)).await.expect("probe mp4 layout");
        assert_eq!(p.container, Container::Mp4, "{name}");
        assert_eq!(p.file.duration_ms, Some(1000), "{name}");
        assert_eq!(p.file.video_codec.as_deref(), Some("h264"), "{name}");
        assert_eq!(p.file.audio_codec.as_deref(), Some("aac"), "{name}");
        assert_eq!(p.file.width, Some(64), "{name}");
        assert_eq!(p.file.height, Some(48), "{name}");
    }

    let frag = probe_mem(fixture("fragmented.mp4"))
        .await
        .expect("probe fragmented");
    assert_eq!(frag.container, Container::Mp4);
    assert_eq!(frag.file.duration_ms, Some(1128));
    assert_eq!(frag.file.video_codec.as_deref(), Some("h264"));
    assert_eq!(frag.file.audio_codec.as_deref(), Some("aac"));

    let rot = probe_mem(fixture("rotated.mp4"))
        .await
        .expect("probe rotated");
    assert_eq!(rot.file.width, Some(48));
    assert_eq!(rot.file.height, Some(64));

    let mov = probe_mem(fixture("sample.mov")).await.expect("probe mov");
    assert_eq!(mov.container, Container::QuickTime);
    assert_eq!(mov.file.duration_ms, Some(1000));
    assert_eq!(mov.file.video_codec.as_deref(), Some("h264"));
    assert_eq!(mov.file.audio_codec.as_deref(), Some("aac"));
}

#[tokio::test]
async fn ts_m2ts_avi_and_webm() {
    let ts = probe_mem(fixture("sample.ts")).await.expect("probe ts");
    assert_eq!(ts.container, Container::MpegTs);
    assert!(!ts.partial);
    assert_eq!(ts.file.width, Some(64));
    assert_eq!(ts.file.height, Some(48));
    assert_eq!(ts.file.video_codec.as_deref(), Some("h264"));
    assert_eq!(ts.file.audio_codec.as_deref(), Some("aac"));
    assert_eq!(ts.file.audio_channels, Some(2));
    assert_eq!(ts.file.tracks.len(), 3);
    assert_eq!(ts.file.tracks[1].language.as_deref(), Some("zh"));
    assert_eq!(ts.file.tracks[2].language.as_deref(), Some("en"));
    // First/last PTS span of the longest stream (video: 5 frames at 5 fps).
    assert_eq!(ts.file.duration_ms, Some(800));
    assert!(ts.file.bit_rate_bps.is_some());

    let m2ts = probe_mem(fixture("sample.m2ts")).await.expect("probe m2ts");
    assert_eq!(m2ts.container, Container::MpegTs);
    assert_eq!(m2ts.file.video_codec.as_deref(), Some("h264"));
    assert_eq!(m2ts.file.audio_codec.as_deref(), Some("aac"));
    assert_eq!(m2ts.file.audio_channels, Some(2));
    assert_eq!(m2ts.file.width, Some(64));
    assert_eq!(m2ts.file.height, Some(48));
    assert_eq!(m2ts.file.duration_ms, Some(800));

    let avi = probe_mem(fixture("sample.avi")).await.expect("probe avi");
    assert_eq!(avi.container, Container::Avi);
    assert_eq!(avi.file.duration_ms, Some(1008));
    assert_eq!(avi.file.width, Some(64));
    assert_eq!(avi.file.height, Some(48));
    assert_eq!(avi.file.video_codec.as_deref(), Some("mpeg4"));
    assert_eq!(avi.file.audio_codec.as_deref(), Some("ac3"));
    assert_eq!(avi.file.audio_channels, Some(2));
    assert!(!avi.file.tracks[0].is_default);

    let webm = probe_mem(fixture("sample.webm")).await.expect("probe webm");
    assert_eq!(webm.container, Container::WebM);
    assert_eq!(webm.file.duration_ms, Some(1008));
    assert_eq!(webm.file.width, Some(64));
    assert_eq!(webm.file.height, Some(48));
    assert_eq!(webm.file.video_codec.as_deref(), Some("vp8"));
    assert_eq!(webm.file.audio_codec.as_deref(), Some("opus"));
    assert_eq!(webm.file.audio_channels, Some(2));
}

#[tokio::test]
async fn extensions_are_ignored_for_detection() {
    let mkv = fixture("multi.mkv");
    let src = common::MemSource::new(mkv);
    let p = velox_probe::probe_media(
        &src,
        "not-really-an.mp4",
        &velox_probe::ProbeLimits::default(),
    )
    .await
    .expect("content should be detected");
    assert_eq!(p.container, Container::Matroska);

    let src2 = common::MemSource::new(b"not media at all".to_vec());
    let err = velox_probe::probe_media(&src2, "looks.mp4", &velox_probe::ProbeLimits::default())
        .await
        .unwrap_err();
    assert!(matches!(err, velox_probe::ProbeError::Unsupported));
}
