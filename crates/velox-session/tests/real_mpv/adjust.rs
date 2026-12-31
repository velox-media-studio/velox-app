//! Picture, sound, subtitle style, steps, the A-B loop, and playback details
//! against the real player. Media is made with `ffmpeg`.

use super::support::{require_libmpv, TestDir};
use super::{approx, request, wait_for_session, RealSession};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};
use velox_player::{
    Deinterlace, MpvBridge, PictureSettings, PlaybackStatus, SeekMode, SoundSettings,
    SubtitleBackground, SubtitlePlacement, SubtitleStyle, VideoFit,
};
use velox_session::{InMemoryProgressStore, PlayerSession, StartAt, SubtitleLocation};

const RATE: u32 = 48_000;
const SRT: &str = "1\n00:00:01,000 --> 00:00:02,000\none\n\n\
2\n00:00:04,000 --> 00:00:05,000\ntwo\n\n\
3\n00:00:08,000 --> 00:00:09,000\nthree\n\n";

fn start(label: &str) -> Option<(TestDir, RealSession)> {
    let lib = require_libmpv()?;
    let dir = TestDir::new(label);
    let store = Arc::new(InMemoryProgressStore::new());
    let harness = RealSession::new(&lib, dir.path(), store, vec![]).expect("start mpv");
    Some((dir, harness))
}

fn ffmpeg(args: &[&str]) {
    let status = Command::new("ffmpeg")
        .args(["-v", "error", "-y"])
        .args(args)
        .status()
        .expect("ffmpeg is needed to make test media");
    assert!(status.success(), "ffmpeg {args:?}");
}

/// 30 frames a second, a key frame every second, with a tone.
fn video(dir: &TestDir, seconds: u32) -> PathBuf {
    let path = dir.path().join("video.mp4");
    let video = format!("testsrc=size=640x360:rate=30:duration={seconds}");
    let audio = format!("sine=frequency=440:sample_rate=48000:duration={seconds}");
    ffmpeg(&[
        "-f",
        "lavfi",
        "-i",
        &video,
        "-f",
        "lavfi",
        "-i",
        &audio,
        "-c:v",
        "libx264",
        "-preset",
        "ultrafast",
        "-g",
        "30",
        "-pix_fmt",
        "yuv420p",
        "-c:a",
        "aac",
        path.to_str().unwrap(),
    ]);
    path
}

fn srt(dir: &TestDir) -> PathBuf {
    let path = dir.path().join("lines.srt");
    std::fs::write(&path, SRT).expect("write srt");
    path
}

fn property(session: &PlayerSession, name: &str) -> String {
    session
        .get_property_string(name)
        .expect("read property")
        .unwrap_or_default()
}

fn number(session: &PlayerSession, name: &str) -> f64 {
    property(session, name).parse().unwrap_or(f64::NAN)
}

fn wait(session: &PlayerSession, what: &str, predicate: impl FnMut(&PlayerSession) -> bool) {
    wait_for_session(session, what, Duration::from_secs(10), predicate);
}

/// Waits until `read` gives `expected`: the player applies what it was told
/// one setting after another.
fn wait_equal<T: PartialEq + std::fmt::Debug>(
    name: &str,
    expected: T,
    mut read: impl FnMut() -> T,
) {
    let started = Instant::now();
    loop {
        let actual = read();
        if actual == expected {
            return;
        }
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "timed out waiting for {name}: expected {expected:?}, got {actual:?}"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn wait_property(session: &PlayerSession, name: &str, expected: &str) {
    wait_equal(name, expected.to_owned(), || property(session, name));
}

fn wait_number(session: &PlayerSession, name: &str, expected: f64) {
    wait_equal(name, expected, || number(session, name));
}

fn open(session: &PlayerSession, path: PathBuf, file_id: u64, paused: bool) {
    session
        .open_local(path, request(file_id, StartAt::Beginning, paused))
        .expect("open");
    wait(session, "loaded", |s| {
        let state = s.state();
        !state.tracks.is_empty()
            && matches!(
                state.status,
                PlaybackStatus::Playing | PlaybackStatus::Paused
            )
    });
}

fn seek_paused(session: &PlayerSession, ms: u64) {
    session.seek_to(ms, SeekMode::Exact).expect("seek");
    wait(session, "seek", |s| {
        !s.state().seeking && approx(s.state().position_ms, ms, 60)
    });
}

#[test]
fn real_settings_are_accepted_and_read_back() {
    let Some((dir, harness)) = start("adjust-read-back") else {
        return;
    };
    let session = harness.session();
    open(session, video(&dir, 20), 301, false);

    session
        .set_picture(PictureSettings {
            fit: VideoFit::Fill,
            aspect: Some(2.35),
            rotation: 90,
            brightness: 10,
            contrast: -20,
            saturation: 30,
            gamma: -40,
            hue: 50,
            deinterlace: Deinterlace::On,
            hdr_passthrough: false,
            ..Default::default()
        })
        .expect("picture");
    wait_number(session, "hue", 50.0);
    wait_number(session, "panscan", 1.0);
    wait_property(session, "deinterlace", "yes");
    wait_property(session, "target-colorspace-hint", "no");
    wait(session, "video-aspect-override 2.35", |s| {
        (number(s, "video-aspect-override") - 2.35).abs() < 0.001
    });
    for (name, expected) in [
        ("video-rotate", 90.0),
        ("brightness", 10.0),
        ("contrast", -20.0),
        ("saturation", 30.0),
        ("gamma", -40.0),
    ] {
        wait_number(session, name, expected);
    }

    session
        .set_picture(PictureSettings {
            fit: VideoFit::Stretch,
            ..Default::default()
        })
        .expect("stretch");
    wait_property(session, "keepaspect", "no");
    wait_number(session, "video-rotate", 0.0);
    wait_number(session, "panscan", 0.0);
    wait_property(session, "deinterlace", "auto");
    wait_property(session, "target-colorspace-hint", "yes");

    let style = SubtitleStyle {
        font: Some("Courier New".into()),
        size_percent: 150,
        lift: 30,
        color: 0xFFCC00,
        outline: 3.0,
        background: SubtitleBackground::Translucent,
    };
    session.set_subtitle_style(style.clone()).expect("style");
    wait_number(session, "sub-scale", 1.5);
    wait_property(session, "sub-back-color", "#80000000");
    wait_property(session, "sub-font", "Courier New");
    wait_number(session, "sub-pos", 70.0);
    wait_property(session, "sub-color", "#FFFFCC00");
    wait_number(session, "sub-outline-size", 3.0);
    wait_property(session, "sub-border-style", "background-box");
    wait_property(session, "sub-ass-override", "scale");
    wait_equal("subtitle_style", style, || session.state().subtitle_style);
    assert_eq!(session.state().error, None);
}

#[test]
fn real_frame_steps_move_one_frame() {
    let Some((dir, harness)) = start("adjust-frames") else {
        return;
    };
    let session = harness.session();
    open(session, video(&dir, 20), 302, false);
    // Stepping while playing pauses first.
    session.step_frame(false).expect("step while playing");
    wait(session, "paused", |s| s.state().paused);
    // The player plays that frame later; a seek sent before it has done so
    // ends one frame past its target.
    std::thread::sleep(Duration::from_millis(500));

    seek_paused(session, 2_000);
    wait(session, "the exact start", |s| {
        (number(s, "time-pos") - 2.0).abs() < 0.003
    });
    for (backward, expected) in [(false, 2_033), (false, 2_066), (true, 2_033), (true, 2_000)] {
        session.step_frame(backward).expect("step");
        wait(session, "one frame", |s| {
            let state = s.state();
            !state.seeking && approx(state.position_ms, expected, 3)
        });
        std::thread::sleep(Duration::from_millis(200));
        let shown = number(session, "time-pos") * 1_000.0;
        assert!((shown - expected as f64).abs() < 3.0, "{shown} {expected}");
        assert!(session.state().paused);
    }
}

fn check_line_steps(session: &PlayerSession) {
    wait(session, "subtitle", |s| {
        s.state().active_subtitle_track_id.is_some()
    });
    session.pause().expect("pause");
    seek_paused(session, 4_500);
    for (backward, line) in [(false, 8_000), (true, 4_000), (true, 1_000), (false, 4_000)] {
        session.step_subtitle(backward).expect("step");
        wait(session, "the line", |s| {
            let state = s.state();
            !state.seeking && approx(state.position_ms, line, 150)
        });
        assert!(session.state().paused);
        std::thread::sleep(Duration::from_millis(300));
    }
}

#[test]
fn real_subtitle_steps_land_on_lines() {
    let Some((dir, harness)) = start("adjust-lines") else {
        return;
    };
    let session = harness.session();
    let video = video(&dir, 20);
    let lines = srt(&dir);
    open(session, video.clone(), 303, false);
    session.pause().expect("pause");
    seek_paused(session, 3_000);
    // Without a subtitle nothing moves.
    session.step_subtitle(false).expect("no subtitle");
    std::thread::sleep(Duration::from_millis(600));
    assert!(approx(session.state().position_ms, 3_000, 60));

    session
        .add_subtitle(SubtitleLocation::LocalPath(lines.clone()), None, None, true)
        .expect("add subtitle");
    check_line_steps(session);

    let embedded = dir.path().join("embedded.mkv");
    ffmpeg(&[
        "-i",
        video.to_str().unwrap(),
        "-i",
        lines.to_str().unwrap(),
        "-map",
        "0",
        "-map",
        "1",
        "-c",
        "copy",
        "-c:s",
        "srt",
        "-disposition:s:0",
        "default",
        embedded.to_str().unwrap(),
    ]);
    session.stop().expect("stop");
    open(session, embedded, 304, false);
    if session.state().active_subtitle_track_id.is_none() {
        let track = session
            .state()
            .tracks
            .iter()
            .find(|t| t.track_type == velox_player::TrackType::Subtitle)
            .expect("embedded track")
            .id;
        session.select_subtitle_track(Some(track)).expect("select");
    }
    check_line_steps(session);
}

/// Counts how often the position jumps back within `time`.
fn wraps(session: &PlayerSession, time: Duration) -> (usize, u64) {
    let started = Instant::now();
    let (mut count, mut furthest, mut last) = (0, 0, session.state().position_ms);
    while started.elapsed() < time && count < 3 {
        let now = session.state().position_ms;
        if now + 400 < last {
            count += 1;
        }
        if count > 0 {
            furthest = furthest.max(now);
        }
        last = now;
        std::thread::sleep(Duration::from_millis(20));
    }
    (count, furthest)
}

#[test]
fn real_subtitle_placement_changes_while_paused_and_stays() {
    let Some((dir, harness)) = start("adjust-placement") else {
        return;
    };
    let session = harness.session();
    let path = video(&dir, 10);
    open(session, path.clone(), 321, true);
    let open_id = session.state().open_id;
    session
        .set_subtitle_placement(SubtitlePlacement {
            below_picture: true,
            scale_percent: 200,
            ..Default::default()
        })
        .expect("place");
    wait_number(session, "video-align-y", -1.0);
    wait_property(session, "sub-use-margins", "yes");
    wait_property(session, "sub-ass-force-margins", "yes");
    wait_number(session, "sub-scale", 2.0);
    assert_eq!(session.state().open_id, open_id);

    open(session, path, 322, true);
    assert_eq!(number(session, "video-align-y"), -1.0);
    assert_eq!(number(session, "sub-scale"), 2.0);

    session
        .set_subtitle_placement(SubtitlePlacement::default())
        .expect("back");
    wait_number(session, "video-align-y", 0.0);
    wait_property(session, "sub-use-margins", "no");
    wait_number(session, "sub-scale", 1.0);
}

#[test]
fn real_picture_stays_on_top_with_the_subtitles_on_it() {
    let Some((dir, harness)) = start("adjust-on-top") else {
        return;
    };
    let session = harness.session();
    open(session, video(&dir, 10), 323, true);
    let below = SubtitlePlacement {
        below_picture: true,
        ..Default::default()
    };
    session.set_subtitle_placement(below).expect("below");
    wait_property(session, "sub-use-margins", "yes");

    session
        .set_subtitle_placement(SubtitlePlacement {
            picture_on_top: true,
            ..Default::default()
        })
        .expect("on top");
    wait_property(session, "sub-use-margins", "no");
    wait_property(session, "sub-ass-force-margins", "no");
    assert_eq!(number(session, "video-align-y"), -1.0);
}

#[test]
fn real_loop_goes_around_three_times() {
    let Some((dir, harness)) = start("adjust-loop") else {
        return;
    };
    let session = harness.session();
    open(session, video(&dir, 30), 305, false);
    session.set_loop_start(1_000).expect("A");
    session.set_loop_end(2_000).expect("B");
    let (count, furthest) = wraps(session, Duration::from_secs(10));
    assert_eq!(count, 3);
    assert!(furthest <= 2_300, "{furthest}");
    session.clear_loop().expect("clear");
    wait(session, "past the old end", |s| {
        s.state().position_ms > 2_600
    });

    // An end behind the position starts the loop at once.
    session.seek_to(10_000, SeekMode::Exact).expect("seek");
    wait(session, "far", |s| {
        !s.state().seeking && s.state().position_ms >= 10_000
    });
    session.set_loop_start(3_000).expect("A");
    session.set_loop_end(4_000).expect("B");
    wait(session, "back in the loop", |s| {
        approx(s.state().position_ms, 3_500, 700)
    });
    assert!(wraps(session, Duration::from_secs(6)).0 >= 2);
}

/// Pictures only, 5 a second: the player is done decoding at the loop end when
/// it shows the last frame before it.
fn silent_video(dir: &TestDir) -> PathBuf {
    let path = dir.path().join("silent.mp4");
    ffmpeg(&[
        "-f",
        "lavfi",
        "-i",
        "testsrc=size=320x180:rate=5:duration=12",
        "-c:v",
        "libx264",
        "-preset",
        "ultrafast",
        "-g",
        "5",
        "-pix_fmt",
        "yuv420p",
        path.to_str().unwrap(),
    ]);
    path
}

fn go_around_once(session: &PlayerSession) {
    let mut last = session.state().position_ms;
    wait(session, "wrap", |s| {
        let now = s.state().position_ms;
        let wrapped = now + 800 < last;
        last = now;
        wrapped
    });
}

#[test]
fn real_loop_cleared_close_to_its_end_plays_on() {
    let Some((dir, harness)) = start("adjust-loop-clear") else {
        return;
    };
    let session = harness.session();
    open(session, silent_video(&dir), 320, false);
    // Milliseconds before B, and whether to pause there first.
    for (lead, paused) in [
        (400, false),
        (200, false),
        (200, false),
        (200, true),
        (200, true),
    ] {
        seek_paused(session, 3_000);
        session.set_loop_start(3_000).expect("A");
        session.set_loop_end(6_000).expect("B");
        session.play().expect("play");
        go_around_once(session);
        wait(session, "close to B", |s| {
            s.state().position_ms + lead >= 6_000
        });
        if paused {
            session.pause().expect("pause");
            wait(session, "paused", |s| s.state().paused);
        }
        session.clear_loop().expect("clear");
        if paused {
            session.play().expect("play");
        }
        wait(session, "past the old end", |s| {
            let state = s.state();
            assert_eq!(
                state.status,
                PlaybackStatus::Playing,
                "{lead} {paused}: at {}",
                state.position_ms
            );
            state.position_ms > 7_000
        });
        assert!(session.state().position_ms < 9_000);
    }
}

#[test]
fn real_hardware_decoding_switches_without_losing_the_position() {
    let Some((dir, harness)) = start("adjust-hwdec") else {
        return;
    };
    let session = harness.session();
    open(session, video(&dir, 30), 306, false);
    wait(session, "playing", |s| s.state().position_ms > 1_000);
    for hardware_decoding in [false, true] {
        let before = session.state().position_ms;
        let switched = Instant::now();
        session
            .set_picture(PictureSettings {
                hardware_decoding,
                ..Default::default()
            })
            .expect("switch");
        let mut lowest = before;
        while switched.elapsed() < Duration::from_millis(1_500) {
            let state = session.state();
            assert_eq!(state.status, PlaybackStatus::Playing);
            lowest = lowest.min(state.position_ms);
            std::thread::sleep(Duration::from_millis(20));
        }
        let after = session.state().position_ms;
        let played = switched.elapsed().as_millis() as u64;
        eprintln!(
            "hardware {hardware_decoding}: {before} -> {after} ms in {played} ms, lowest {lowest}, \
             decoder {}",
            property(session, "hwdec-current")
        );
        assert!(
            lowest + 100 >= before,
            "went back to {lowest} from {before}"
        );
        assert!(
            approx(after, before + played, 600),
            "{before} {after} {played}"
        );
        if !hardware_decoding {
            wait_property(session, "hwdec-current", "no");
        }
    }
}

#[test]
fn real_playback_details_describe_the_file() {
    let Some((dir, harness)) = start("adjust-details") else {
        return;
    };
    let session = harness.session();
    assert_eq!(session.playback_details(), Default::default());
    let path = video(&dir, 10);
    let size = std::fs::metadata(&path).expect("size").len();
    open(session, path, 307, false);
    wait(session, "bitrates", |s| {
        let details = s.playback_details();
        details.video.is_some_and(|v| v.bitrate.is_some())
            && details.audio.is_some_and(|a| a.bitrate.is_some())
    });
    let details = session.playback_details();
    eprintln!("{details:#?}");
    let video = details.video.expect("video");
    assert_eq!(video.codec.as_deref(), Some("h264"));
    assert_eq!((video.width, video.height), (Some(640), Some(360)));
    assert_eq!(video.bit_depth, Some(8));
    assert!((video.fps.expect("fps") - 30.0).abs() < 0.01);
    assert!(video.profile.is_some() && video.hardware.is_some());
    assert!(video.dolby_vision_profile.is_none() && video.dropped_frames.is_some());
    let audio = details.audio.expect("audio");
    assert_eq!(audio.codec.as_deref(), Some("aac"));
    assert_eq!((audio.channels, audio.sample_rate), (Some(1), Some(RATE)));
    assert!(details.container.expect("container").contains("mp4"));
    assert_eq!(details.file_size, Some(size));
}

// Sound, measured in what the player writes out.

/// A mono WAV of tones: each part is seconds and `(Hz, amplitude)` pairs.
fn tones(path: &Path, rate: u32, parts: &[(f64, &[(f64, f64)])]) {
    let mut samples: Vec<i16> = Vec::new();
    for (seconds, tones) in parts {
        for index in 0..(seconds * f64::from(rate)) as u32 {
            let time = f64::from(index) / f64::from(rate);
            let value: f64 = tones
                .iter()
                .map(|(hz, amplitude)| amplitude * (std::f64::consts::TAU * hz * time).sin())
                .sum();
            samples.push((value.clamp(-1.0, 1.0) * 32_767.0) as i16);
        }
    }
    let data = samples.len() as u32 * 2;
    let mut bytes = b"RIFF".to_vec();
    bytes.extend((36 + data).to_le_bytes());
    bytes.extend(b"WAVEfmt ");
    bytes.extend(16_u32.to_le_bytes());
    bytes.extend([1, 0, 1, 0]);
    bytes.extend(rate.to_le_bytes());
    bytes.extend((rate * 2).to_le_bytes());
    bytes.extend([2, 0, 16, 0]);
    bytes.extend(b"data");
    bytes.extend(data.to_le_bytes());
    bytes.extend(samples.iter().flat_map(|s| s.to_le_bytes()));
    std::fs::write(path, bytes).expect("write wav");
}

/// The rate and the first channel of a WAV file, full scale at 1.
fn read_wav(path: &Path) -> (u32, Vec<f64>) {
    let bytes = std::fs::read(path).expect("read output");
    let u16_at = |at: usize| u16::from_le_bytes(bytes[at..at + 2].try_into().unwrap());
    let u32_at = |at: usize| u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap());
    let (mut at, mut format) = (12, None);
    while at + 8 <= bytes.len() {
        let size = u32_at(at + 4) as usize;
        let body = at + 8;
        if &bytes[at..at + 4] == b"fmt " {
            let mut tag = u16_at(body);
            if tag == 0xFFFE {
                tag = u16_at(body + 24);
            }
            let channels = usize::from(u16_at(body + 2));
            format = Some((
                tag,
                channels,
                u32_at(body + 4),
                usize::from(u16_at(body + 14)),
            ));
        } else if &bytes[at..at + 4] == b"data" {
            let (tag, channels, rate, bits) = format.expect("fmt before data");
            // The length is not filled in if the output was not closed.
            let end = match size {
                0 => bytes.len(),
                size => bytes.len().min(body.saturating_add(size)),
            };
            let width = bits / 8;
            let samples = bytes[body..end]
                .chunks_exact(width * channels)
                .map(|frame| {
                    let s = &frame[..width];
                    match (tag, width) {
                        (1, 2) => f64::from(i16::from_le_bytes([s[0], s[1]])) / 32_768.0,
                        (1, 4) => {
                            f64::from(i32::from_le_bytes(s.try_into().unwrap())) / 2_147_483_648.0
                        }
                        (3, 4) => f64::from(f32::from_le_bytes(s.try_into().unwrap())),
                        (3, 8) => f64::from_le_bytes(s.try_into().unwrap()),
                        other => panic!("unexpected sample format {other:?}"),
                    }
                })
                .collect();
            return (rate, samples);
        }
        at = body + size + size % 2;
    }
    panic!("no data in {}", path.display());
}

/// Plays `input` with `sound` set, and returns the file the output went to.
fn render(label: &str, input: &Path, sound: &[SoundSettings]) -> Option<(TestDir, PathBuf)> {
    let (dir, harness) = start(label)?;
    let output = dir.path().join("output.wav");
    let bridge = harness.bridge.as_ref().expect("bridge");
    bridge
        .set_property_string("ao-pcm-file", output.to_str().unwrap())
        .expect("output file");
    bridge.set_property_string("ao", "pcm").expect("ao=pcm");
    let session = harness.session();
    for settings in sound {
        session.set_sound(settings.clone()).expect("sound");
        std::thread::sleep(Duration::from_millis(150));
    }
    session
        .open_local(input, request(310, StartAt::Beginning, false))
        .expect("open");
    wait(session, "the end", |s| {
        s.state().status == PlaybackStatus::Ended
    });
    assert_eq!(session.state().error, None);
    drop(harness);
    Some((dir, output))
}

fn decibels(value: f64) -> f64 {
    20.0 * value.max(1e-12).log10()
}

/// The stretch from `from` to `to` seconds.
fn stretch(audio: &(u32, Vec<f64>), from: f64, to: f64) -> &[f64] {
    let at = |seconds: f64| (seconds * f64::from(audio.0)) as usize;
    &audio.1[at(from)..at(to).min(audio.1.len())]
}

fn level(samples: &[f64]) -> f64 {
    decibels((samples.iter().map(|s| s * s).sum::<f64>() / samples.len() as f64).sqrt())
}

fn peak(samples: &[f64]) -> f64 {
    samples.iter().fold(0.0_f64, |max, s| max.max(s.abs()))
}

/// The level of one frequency (Goertzel).
fn tone(samples: &[f64], rate: u32, hz: f64) -> f64 {
    let step = 2.0 * (std::f64::consts::TAU * hz / f64::from(rate)).cos();
    let (mut one, mut two) = (0.0, 0.0);
    for sample in samples {
        (one, two) = (sample + step * one - two, one);
    }
    let power = one * one + two * two - step * one * two;
    decibels(2.0 * power.max(0.0).sqrt() / samples.len() as f64)
}

fn equalizer(band: usize, gain: f64) -> SoundSettings {
    let mut sound = SoundSettings::default();
    sound.equalizer[band] = gain;
    sound
}

#[test]
fn real_equalizer_lifts_its_band() {
    let dir = TestDir::new("adjust-eq-input");
    let input = dir.path().join("two.wav");
    tones(&input, RATE, &[(3.0, &[(62.0, 0.2), (1_000.0, 0.2)])]);
    let Some((_flat_dir, flat)) = render("adjust-eq-flat", &input, &[]) else {
        return;
    };
    let balance = |path: &Path| {
        let audio = read_wav(path);
        let part = stretch(&audio, 1.0, 2.0);
        tone(part, audio.0, 62.0) - tone(part, audio.0, 1_000.0)
    };
    for (band, gain, expected) in [(1, 6.0, 6.0), (1, -12.0, -12.0), (5, 6.0, -6.0)] {
        let (_dir, output) = render("adjust-eq", &input, &[equalizer(band, gain)]).expect("render");
        let change = balance(&output) - balance(&flat);
        eprintln!("band {band} at {gain} dB: 62 Hz against 1 kHz {change:+.2} dB");
        assert!((change - expected).abs() <= 1.0, "{change}");
    }
}

#[test]
fn real_high_bands_work_on_a_low_sample_rate() {
    let dir = TestDir::new("adjust-low-input");
    let input = dir.path().join("low.wav");
    tones(&input, 8_000, &[(2.0, &[(440.0, 0.2)])]);
    let Some((_dir, output)) = render("adjust-low", &input, &[equalizer(9, 12.0)]) else {
        return;
    };
    let audio = read_wav(&output);
    assert_eq!(audio.0, RATE);
    let change = level(stretch(&audio, 0.5, 1.5)) - decibels(0.2 / 2.0_f64.sqrt());
    eprintln!("8 kHz file with +12 dB at 16 kHz: 440 Hz {change:+.2} dB");
    assert!(change.abs() < 1.0);
}

#[test]
fn real_boost_lifts_quiet_parts_without_clipping() {
    let dir = TestDir::new("adjust-boost-input");
    let input = dir.path().join("steps.wav");
    let quiet = 0.0316;
    tones(
        &input,
        RATE,
        &[(1.5, &[(1_000.0, quiet)]), (1.5, &[(1_000.0, 1.0)])],
    );
    let boost = SoundSettings {
        boost_percent: 200,
        ..Default::default()
    };
    let Some((_dir, output)) = render("adjust-boost", &input, &[boost]) else {
        return;
    };
    let audio = read_wav(&output);
    let lifted = level(stretch(&audio, 0.5, 1.4)) - decibels(quiet / 2.0_f64.sqrt());
    let loudest = decibels(peak(&audio.1));
    eprintln!("boost 200 %: quiet part {lifted:+.2} dB, peak {loudest:.3} dBFS");
    assert!((lifted - 6.02).abs() <= 1.0, "{lifted}");
    assert!(loudest <= 0.0, "{loudest}");
    // A sample stuck at full scale for long would be clipping.
    let flat_tops = audio.1.iter().filter(|s| s.abs() >= 0.999).count();
    assert_eq!(flat_tops, 0);
}

#[test]
fn real_night_mode_brings_loud_and_quiet_together() {
    let dir = TestDir::new("adjust-night-input");
    let input = dir.path().join("steps.wav");
    let (quiet, loud) = (0.01, 0.5);
    tones(
        &input,
        RATE,
        &[(2.0, &[(1_000.0, quiet)]), (2.0, &[(1_000.0, loud)])],
    );
    let night = SoundSettings {
        night_mode: true,
        ..Default::default()
    };
    let Some((_dir, output)) = render("adjust-night", &input, &[night]) else {
        return;
    };
    let audio = read_wav(&output);
    let before = decibels(loud / quiet);
    let low = level(stretch(&audio, 0.5, 1.9));
    let high = level(stretch(&audio, 2.5, 3.9));
    let shrunk = before - (high - low);
    eprintln!(
        "night mode: quiet {:+.2} dB, loud {:+.2} dB, gap smaller by {shrunk:.2} dB",
        low - decibels(quiet / 2.0_f64.sqrt()),
        high - decibels(loud / 2.0_f64.sqrt()),
    );
    assert!(shrunk >= 6.0, "{shrunk}");
}

#[test]
fn real_default_sound_leaves_the_output_as_it_is() {
    let dir = TestDir::new("adjust-default-input");
    let input = dir.path().join("two.wav");
    tones(&input, 22_050, &[(1.0, &[(62.0, 0.4), (5_000.0, 0.4)])]);
    let Some((_a, untouched)) = render("adjust-untouched", &input, &[]) else {
        return;
    };
    let night = SoundSettings {
        boost_percent: 150,
        night_mode: true,
        ..equalizer(2, 6.0)
    };
    let (_b, reset) =
        render("adjust-reset", &input, &[night, SoundSettings::default()]).expect("render");
    let (untouched, reset) = (std::fs::read(untouched), std::fs::read(reset));
    let (untouched, reset) = (untouched.expect("read"), reset.expect("read"));
    eprintln!(
        "default sound: {} and {} bytes",
        untouched.len(),
        reset.len()
    );
    assert!(untouched == reset, "the outputs differ");
}

struct Feed(Child);

impl Drop for Feed {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Changes while the sound runs. The tone arrives in real time through a pipe,
/// so that there is a "while".
#[test]
fn real_boost_changes_while_playing_without_a_gap() {
    let Some((dir, harness)) = start("adjust-live") else {
        return;
    };
    let pipe = dir.path().join("live.raw");
    assert!(Command::new("mkfifo")
        .arg(&pipe)
        .status()
        .expect("mkfifo")
        .success());
    let output = dir.path().join("output.wav");
    let bridge = harness.bridge.as_ref().expect("bridge");
    for (name, value) in [
        ("ao-pcm-file", output.to_str().unwrap()),
        ("ao", "pcm"),
        ("cache", "no"),
        // No probing, which would hold back seconds of a real-time stream.
        ("demuxer", "rawaudio"),
        ("demuxer-rawaudio-rate", "48000"),
        ("demuxer-rawaudio-channels", "mono"),
        ("demuxer-rawaudio-format", "s16le"),
    ] {
        bridge.set_property_string(name, value).expect(name);
    }
    let mut feed = Feed(
        Command::new("ffmpeg")
            .args(["-v", "error", "-y", "-re", "-f", "lavfi", "-i"])
            .arg("aevalsrc=0.1*sin(1000*2*PI*t):s=48000:d=6")
            .args(["-c:a", "pcm_s16le", "-flush_packets", "1", "-f", "s16le"])
            .arg(&pipe)
            .stdin(Stdio::null())
            .spawn()
            .expect("ffmpeg"),
    );
    let session = harness.session();
    session
        .open_local(&pipe, request(311, StartAt::Beginning, false))
        .expect("open");
    let boost = |boost_percent| SoundSettings {
        boost_percent,
        ..Default::default()
    };
    let played = |s: &PlayerSession, ms| s.state().position_ms >= ms;
    wait(session, "one second", |s| played(s, 1_000));
    // The first change builds the filters, the second only commands them.
    session.set_sound(boost(150)).expect("150");
    wait(session, "two and a half", |s| played(s, 2_500));
    session.set_sound(boost(200)).expect("200");
    wait(session, "four", |s| played(s, 4_000));
    // Still the text of the first change: a refused command would have had the
    // chain written again.
    let chain = property(session, "af");
    assert!(chain.contains("volume=1.50"), "rebuilt: {chain}");
    session
        .set_sound(SoundSettings {
            boost_percent: 200,
            ..equalizer(0, 3.0)
        })
        .expect("band");
    std::thread::sleep(Duration::from_millis(400));
    let chain = property(session, "af");
    assert!(chain.contains("volume=1.50"), "rebuilt: {chain}");
    feed.0.wait().expect("ffmpeg");
    std::thread::sleep(Duration::from_secs(2));
    drop(harness);

    let audio = read_wav(&output);
    let base = decibels(0.1 / 2.0_f64.sqrt());
    let levels: Vec<f64> = [(0.3, 0.8), (1.6, 2.1), (3.2, 3.8)]
        .into_iter()
        .map(|(from, to)| level(stretch(&audio, from, to)) - base)
        .collect();
    // The longest run of near silence; a 1 kHz tone crosses zero in between.
    let (mut gap, mut longest) = (0, 0);
    for sample in &audio.1[480..audio.1.len() - 480] {
        gap = if sample.abs() < 0.005 { gap + 1 } else { 0 };
        longest = longest.max(gap);
    }
    eprintln!(
        "live: {} of {} samples, levels {levels:.2?} dB, longest quiet run {longest}",
        audio.1.len(),
        6 * RATE
    );
    // The last few milliseconds stay in the limiter when the output is closed.
    let missing = 6 * RATE as usize - audio.1.len();
    assert!(missing <= RATE as usize / 100, "{missing} samples missing");
    for (level, expected) in levels.iter().zip([0.0, 3.52, 6.02]) {
        assert!((level - expected).abs() <= 0.5, "{levels:?}");
    }
    assert!(longest < 16, "a gap of {longest} samples");
}

/// What is drawn over a black picture: the box of the lit pixels and their mean
/// colour.
#[derive(Debug)]
struct Drawn {
    width: usize,
    bottom: usize,
    colour: [u64; 3],
}

fn drawn(harness: &RealSession) -> Drawn {
    // Long enough for a changed style to be rendered again.
    std::thread::sleep(Duration::from_millis(600));
    let bridge = harness.bridge.as_ref().expect("bridge");
    let (width, height, pixels) = bridge.screenshot().expect("screenshot");
    assert_eq!((width, height), (640, 360));
    let (mut left, mut right, mut bottom, mut count, mut sum) = (640, 0, 0, 0, [0_u64; 3]);
    for (index, pixel) in pixels.as_chunks::<4>().0.iter().enumerate() {
        let pixel = [pixel[2], pixel[1], pixel[0]];
        // The outline and the black picture stay below this.
        if pixel.iter().any(|value| *value > 128) {
            let (x, y) = (index % 640, index / 640);
            (left, right, bottom) = (left.min(x), right.max(x), bottom.max(y));
            count += 1;
            for (total, value) in sum.iter_mut().zip(pixel) {
                *total += u64::from(value);
            }
        }
    }
    assert!(count > 0, "nothing is drawn");
    Drawn {
        width: right - left + 1,
        bottom,
        colour: sum.map(|total| total / count),
    }
}

#[test]
fn real_subtitle_style_changes_what_is_drawn() {
    let Some((dir, harness)) = start("adjust-drawn") else {
        return;
    };
    let black = dir.path().join("black.mp4");
    ffmpeg(&[
        "-f",
        "lavfi",
        "-i",
        "color=black:size=640x360:rate=30:duration=20",
        "-c:v",
        "libx264",
        "-preset",
        "ultrafast",
        "-pix_fmt",
        "yuv420p",
        black.to_str().unwrap(),
    ]);
    let plain = dir.path().join("plain.srt");
    std::fs::write(&plain, "1\n00:00:01,000 --> 00:00:15,000\nMMMM\n").expect("srt");
    let styled = dir.path().join("styled.ass");
    std::fs::write(
        &styled,
        "[Script Info]\nScriptType: v4.00+\nPlayResX: 640\nPlayResY: 360\n\n\
[V4+ Styles]\nFormat: Name, Fontname, Fontsize, PrimaryColour, OutlineColour, Alignment, \
MarginL, MarginR, MarginV, Outline\nStyle: Default,Arial,32,&H0000FF00,&H00000000,2,10,10,20,1\n\n\
[Events]\nFormat: Layer, Start, End, Style, Text\n\
Dialogue: 0,0:00:01.00,0:00:15.00,Default,MMMM\n",
    )
    .expect("ass");
    let session = harness.session();
    open(session, black, 312, true);
    seek_paused(session, 3_000);

    let big_and_red = SubtitleStyle {
        size_percent: 150,
        lift: 30,
        color: 0xFF0000,
        ..Default::default()
    };
    for (path, keeps_colour) in [(plain, false), (styled, true)] {
        session
            .add_subtitle(SubtitleLocation::LocalPath(path), None, None, true)
            .expect("add subtitle");
        session
            .set_subtitle_style(SubtitleStyle::default())
            .expect("default");
        let before = drawn(&harness);
        session
            .set_subtitle_style(big_and_red.clone())
            .expect("style");
        let after = drawn(&harness);
        eprintln!("own style {keeps_colour}: {before:?} -> {after:?}");
        let grown = after.width as f64 / before.width as f64;
        assert!((1.35..=1.65).contains(&grown), "{grown}");
        assert!(after.bottom + 60 < before.bottom, "{before:?} {after:?}");
        let [red, green, _] = after.colour;
        match keeps_colour {
            true => assert!(green > 2 * red, "{after:?}"),
            false => assert!(red > 2 * green, "{after:?}"),
        }
    }
}
