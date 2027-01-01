use crate::common;

use common::*;
use velox_probe::{Container, ProbeError, ProbeLimits};
use velox_protocol::MediaSource;

fn twenty_aac_tracks(extra_audio: Option<MkvTrackSpec>) -> Vec<MkvTrackSpec> {
    let mut tracks = Vec::new();
    let mut video = MkvTrackSpec::video(1, "V_MPEG4/ISO/AVC");
    video.width = Some(1920);
    video.height = Some(1080);
    video.codec_private = minimal_avcc(100, 0);
    tracks.push(video);
    let mut number = 2u64;
    if let Some(extra) = extra_audio {
        let mut extra = extra;
        extra.number = number;
        extra.uid = number;
        tracks.push(extra);
        number += 1;
    }
    while tracks.len() < 20 {
        let mut audio = MkvTrackSpec::audio(number, "A_AAC", 2);
        audio.language = Some("eng".into());
        tracks.push(audio);
        number += 1;
    }
    tracks
}

fn chapters_for_limit() -> Vec<u8> {
    mkv_chapters(&[TestEdition {
        default: true,
        chapters: vec![
            TestChapter {
                start_ms: 0,
                displays: vec![(Some("eng"), None, "Start")],
            },
            TestChapter {
                start_ms: 500,
                displays: vec![(Some("eng"), None, "End")],
            },
        ],
    }])
}

#[tokio::test]
async fn ordinary_mkv_20_tracks_chapters_at_end_via_seekhead() {
    let info = mkv_info(Some(1000.0), 1_000_000);
    let tracks = mkv_tracks(&twenty_aac_tracks(None));
    let big_cluster = ebml_el(0x1F43_B675, &vec![0u8; 200_000]);
    let chapters = chapters_for_limit();
    let file = build_mkv_seek_layout(info, tracks, big_cluster, chapters);
    assert!(file.len() > 200_000);

    let src = MemSource::new(file);
    let p = velox_probe::probe_media(&src, "big.mkv", &ProbeLimits::default())
        .await
        .expect("probe");
    assert_eq!(p.container, Container::Matroska);
    assert_eq!(p.file.tracks.len(), 20);
    assert_eq!(p.file.duration_ms, Some(1000));
    assert_eq!(p.chapters.len(), 2);
    assert_eq!(p.chapters[1].start_ms, 500);
    assert!(!p.partial);
    eprintln!(
        "mkv20: requests={} bytes={} file={}",
        p.requests,
        p.bytes_read,
        src.content_length()
    );
    assert!(p.requests <= 6, "requests={}", p.requests);
    assert!(p.bytes_read <= 1024 * 1024, "bytes={}", p.bytes_read);
}

#[tokio::test]
async fn mkv_audio_first_frame_stays_within_extra_2mib() {
    let info = mkv_info(Some(1000.0), 1_000_000);
    let mut eac3 = MkvTrackSpec::audio(2, "A_EAC3", 6);
    eac3.default = true;
    let tracks = mkv_tracks(&twenty_aac_tracks(Some(eac3)));

    // A large video block that must be skipped, followed by the E-AC-3 frame
    // for track 2.
    let video_block = mkv_simple_block(1, &vec![0xAAu8; 1_500_000], 0x80);
    let audio_frame = eac3_joc_frame(true);
    let audio_block = mkv_simple_block(2, &audio_frame, 0x80);
    let blocks = vec![video_block, audio_block];
    let cluster = mkv_cluster(&blocks, 0);
    let chapters = chapters_for_limit();
    let file = build_mkv_seek_layout(info, tracks, cluster, chapters);

    let src = MemSource::new(file);
    let p = velox_probe::probe_media(&src, "audio.mkv", &ProbeLimits::default())
        .await
        .expect("probe");
    assert_eq!(p.container, Container::Matroska);
    assert_eq!(p.file.audio_codec.as_deref(), Some("eac3"));
    assert!(p.file.has_atmos);
    assert_eq!(p.file.tracks[1].profile.as_deref(), Some("Atmos"));
    assert!(!p.partial);
    eprintln!(
        "mkv20-audio: requests={} bytes={} file={}",
        p.requests,
        p.bytes_read,
        src.content_length()
    );
    // Extra budget for reading the first audio frame is at most 2 MiB on top
    // of the metadata budget; the large video block is never read in full.
    assert!(
        p.bytes_read <= 1024 * 1024 + 2 * 1024 * 1024,
        "bytes={}",
        p.bytes_read
    );
    assert!(p.bytes_read < 1024 * 1024, "bytes={}", p.bytes_read);
    assert!(p.requests <= 10, "requests={}", p.requests);
}

#[tokio::test]
async fn mp4_moov_front_and_moov_back_with_10mb_sample_table() {
    // moov front: trailing 2 MiB of data must not be read.
    let mut front = fixture("moov_front.mp4");
    front.extend(vec![0u8; 2 * 1024 * 1024]);
    let src = MemSource::new(front);
    let p = velox_probe::probe_media(&src, "front.mp4", &ProbeLimits::default())
        .await
        .expect("front");
    assert_eq!(p.container, Container::Mp4);
    assert_eq!(p.file.duration_ms, Some(1000));
    eprintln!(
        "mp4-moov-front(+2MiB): requests={} bytes={}",
        p.requests, p.bytes_read
    );
    assert!(p.requests <= 6, "requests={}", p.requests);
    assert!(p.bytes_read <= 512 * 1024, "bytes={}", p.bytes_read);

    // moov at end with a 10 MiB stsz table in the middle.
    let mut back = fixture("moov_back.mp4");
    let extra = 10 * 1024 * 1024usize;
    let path = find_box_path(&back, 0, back.len(), b"stsz").expect("stsz");
    let stsz_off = *path.last().unwrap();
    let stsz_size = u32::from_be_bytes([
        back[stsz_off],
        back[stsz_off + 1],
        back[stsz_off + 2],
        back[stsz_off + 3],
    ]) as usize;
    back.splice(stsz_off + stsz_size..stsz_off + stsz_size, vec![0u8; extra]);
    for off in path {
        let old = u32::from_be_bytes([back[off], back[off + 1], back[off + 2], back[off + 3]]);
        let new = (old as usize + extra) as u32;
        back[off..off + 4].copy_from_slice(&new.to_be_bytes());
    }
    assert!(back.len() > 10 * 1024 * 1024);
    let back_len = back.len();

    let src = MemSource::new(back);
    let p = velox_probe::probe_media(&src, "back.mp4", &ProbeLimits::default())
        .await
        .expect("back");
    assert_eq!(p.container, Container::Mp4);
    assert_eq!(p.file.duration_ms, Some(1000));
    assert_eq!(p.file.width, Some(64));
    assert_eq!(p.file.height, Some(48));
    assert_eq!(p.file.video_codec.as_deref(), Some("h264"));
    assert_eq!(p.file.audio_codec.as_deref(), Some("aac"));
    eprintln!(
        "mp4-moov-back(10MiB stsz): requests={} bytes={} file={}",
        p.requests, p.bytes_read, back_len
    );
    assert!(p.requests <= 20, "requests={}", p.requests);
    assert!(p.bytes_read <= 1024 * 1024, "bytes={}", p.bytes_read);
}

fn find_box_path(data: &[u8], start: usize, end: usize, target: &[u8; 4]) -> Option<Vec<usize>> {
    let mut off = start;
    let mut guard = 0usize;
    while off + 8 <= end && guard < 512 {
        guard += 1;
        let size =
            u32::from_be_bytes([data[off], data[off + 1], data[off + 2], data[off + 3]]) as usize;
        if size < 8 || off + size > end {
            break;
        }
        if &data[off + 4..off + 8] == target {
            return Some(vec![off]);
        }
        if matches!(
            &data[off + 4..off + 8],
            b"moov" | b"trak" | b"mdia" | b"minf" | b"stbl"
        ) {
            if let Some(mut path) = find_box_path(data, off + 8, off + size, target) {
                path.insert(0, off);
                return Some(path);
            }
        }
        off += size;
    }
    None
}

#[tokio::test]
async fn short_reads_are_resumed() {
    let data = fixture("multi.mkv");
    let src = MemSource::with_chunk(data.clone(), 13);
    let limits = ProbeLimits {
        max_bytes: 200_000,
        max_requests: 2000,
    };
    let p = velox_probe::probe_media(&src, "short.mkv", &limits)
        .await
        .expect("short reads");
    assert_eq!(p.container, Container::Matroska);
    assert_eq!(p.file.tracks.len(), 5);
    assert_eq!(p.file.duration_ms, Some(1128));
    assert_eq!(p.chapters.len(), 2);
    assert!(src.requests.load(std::sync::atomic::Ordering::Relaxed) > 100);
}

#[tokio::test]
async fn limits_return_limit_exceeded() {
    let data = fixture("multi.mkv");
    let err = probe_mem_limits(
        data.clone(),
        ProbeLimits {
            max_bytes: 16,
            max_requests: 64,
        },
    )
    .await
    .unwrap_err();
    assert!(matches!(err, ProbeError::LimitExceeded));

    let err = probe_mem_limits(
        data,
        ProbeLimits {
            max_bytes: 8 * 1024 * 1024,
            max_requests: 0,
        },
    )
    .await
    .unwrap_err();
    assert!(matches!(err, ProbeError::LimitExceeded));
}

#[tokio::test]
async fn ts_head_and_tail_reads_stay_under_4mib() {
    // A padded TS file: real packets at the head, padding, then real packets
    // at the tail. Total read stays bounded well below 4 MiB.
    let ts = fixture("sample.ts");
    let mut data = Vec::new();
    data.extend_from_slice(&ts);
    // pad to 6 MiB with 0xFF idle packets (sync 0x47 kept as null packets)
    let mut idle = vec![0xFFu8; 188];
    idle[0] = 0x47;
    idle[1] = 0x1F;
    idle[2] = 0xFF;
    idle[3] = 0x10;
    while data.len() + idle.len() <= 6 * 1024 * 1024 {
        data.extend_from_slice(&idle);
    }
    // keep file multiple of 188
    while data.len() % 188 != 0 {
        data.push(0xFF);
    }
    data.extend_from_slice(&ts);
    let src = MemSource::new(data);
    let p = velox_probe::probe_media(&src, "padded.ts", &ProbeLimits::default())
        .await
        .expect("padded ts");
    assert_eq!(p.container, Container::MpegTs);
    eprintln!(
        "padded-ts: requests={} bytes={} file={}",
        p.requests,
        p.bytes_read,
        src.content_length()
    );
    // Head scan reads at most 1 MiB, tail scan at most 2 MiB (+ source pages).
    assert!(p.bytes_read <= 4 * 1024 * 1024, "bytes={}", p.bytes_read);
}
