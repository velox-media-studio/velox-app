//! Playback carries on from the very frame the seek bar picture showed: the app
//! seeks to the picture's time plus a millisecond. Media is made with
//! `ffmpeg`.

use super::support::{require_libmpv, TestDir};
use super::{request, wait_for_session, RealSession};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use velox_player::{MpvBridge, PlaybackStatus, SeekMode};
use velox_session::{
    CFrameGrabberFactory, GrabOptions, GrabberFactory, InMemoryProgressStore, PlayerSession,
    PreviewEvent, PreviewListener, PreviewSetup, StartAt,
};

const LIMIT: Duration = Duration::from_secs(20);
const LENGTH_MS: u64 = 60_000;
/// Longer than an exact frame is ever decoded for.
const PATIENCE: Duration = Duration::from_millis(2_600);

/// `(for_ms, time_ms)` of every picture.
#[derive(Default)]
struct Pictures(Mutex<Vec<(u64, u64)>>);

impl PreviewListener for Pictures {
    fn on_preview(&self, event: PreviewEvent) {
        if let PreviewEvent::Picture {
            for_ms, time_ms, ..
        } = event
        {
            self.0.lock().unwrap().push((for_ms, time_ms));
        }
    }
}

/// A film with B frames and a keyframe every `gop` frames, about ten seconds.
fn film(dir: &TestDir, name: &str, rate: &str, gop: u32, more: &[&str]) -> PathBuf {
    let path = dir.path().join(name);
    let gop = gop.to_string();
    let status = Command::new("ffmpeg")
        .args(["-v", "error", "-y", "-f", "lavfi", "-i"])
        .arg(format!("testsrc2=size=1280x720:rate={rate}:duration=60"))
        .args(["-c:v", "libx264", "-preset", "veryfast", "-bf", "3"])
        .args(["-g", &gop, "-keyint_min", &gop, "-sc_threshold", "0"])
        .args(["-pix_fmt", "yuv420p"])
        .args(more)
        .arg(&path)
        .status()
        .expect("ffmpeg is needed to make test media");
    assert!(status.success(), "ffmpeg");
    path
}

/// The picture for a finger resting at `target`: the exact frame, or on a
/// machine too slow for it, what is left showing after a while.
fn picture(session: &PlayerSession, pictures: &Pictures, target: u64) -> u64 {
    pictures.0.lock().unwrap().clear();
    session.preview_at(target);
    let started = Instant::now();
    loop {
        let last = pictures.0.lock().unwrap().last().copied();
        match last {
            Some((for_ms, time))
                if for_ms == target
                    && (time.abs_diff(target) <= 50 || started.elapsed() > PATIENCE) =>
            {
                session.preview_end();
                return time;
            }
            _ => assert!(
                started.elapsed() < LIMIT,
                "no picture for {target}: {last:?}"
            ),
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// Seeks as the app does on release, and says where that ended and how long it
/// took.
fn land(session: &PlayerSession, to: u64) -> (u64, Duration) {
    let started = Instant::now();
    session.seek_to(to, SeekMode::Exact).expect("seek");
    loop {
        let state = session.state();
        if !state.seeking && state.position_ms.abs_diff(to) <= 100 {
            break;
        }
        assert!(
            started.elapsed() < Duration::from_secs(8),
            "seek to {to} ended at {}",
            state.position_ms
        );
        std::thread::sleep(Duration::from_millis(2));
    }
    let took = started.elapsed();
    // The state may trail the seek by an update.
    std::thread::sleep(Duration::from_millis(100));
    (session.state().position_ms, took)
}

/// What going back 2.5 s before each seek costs. Without it the seek is quicker
/// and ends somewhere else.
fn seek_cost(harness: &RealSession, session: &PlayerSession, name: &str, places: &[u64]) {
    let bridge = harness.bridge.as_ref().expect("bridge");
    let mut line = format!("{name}: mean seek");
    for early in ["2.5", "0"] {
        bridge
            .set_property_string("hr-seek-demuxer-offset", early)
            .expect("offset");
        let mut total = Duration::ZERO;
        let mut off = 0;
        for &place in places {
            session.seek_to(place + 1, SeekMode::Exact).expect("seek");
            let started = Instant::now();
            std::thread::sleep(Duration::from_millis(5));
            while session.state().seeking {
                std::thread::sleep(Duration::from_millis(2));
            }
            total += started.elapsed();
            std::thread::sleep(Duration::from_millis(100));
            off += u32::from(session.state().position_ms.abs_diff(place) > 1);
        }
        let mean = total / places.len() as u32;
        line += &format!(", back {early} s {mean:?} ({off} off)");
    }
    println!("{line}");
}

/// A saved place is applied by the load, before the format is known.
fn resume(lib: &Path, dir: &TestDir, path: &Path) {
    for (open_id, at) in [(801, 25_300), (802, 40_100)] {
        let store = Arc::new(InMemoryProgressStore::new());
        let cache = dir.path().join(format!("resume-{open_id}"));
        let harness = RealSession::new(lib, &cache, store, vec![]).expect("start mpv");
        let session: &PlayerSession = harness.session.as_deref().expect("session");
        let started = Instant::now();
        session
            .open_local(path, request(open_id, StartAt::Position(at), true))
            .expect("open");
        wait_for_session(session, "resumed", LIMIT, |s| {
            let state = s.state();
            state.status == PlaybackStatus::Paused && !state.seeking && state.position_ms > 0
        });
        let took = started.elapsed();
        std::thread::sleep(Duration::from_millis(200));
        println!(
            "resume at {at}: playing from {}, {took:?}",
            session.state().position_ms
        );
    }
}

fn play_from_the_picture(lib: &Path, dir: &TestDir, path: &Path, open_id: u64) {
    let store = Arc::new(InMemoryProgressStore::new());
    let cache = dir.path().join(format!("cache-{open_id}"));
    let harness = RealSession::new(lib, &cache, store, vec![]).expect("start mpv");
    let session: &PlayerSession = harness.session.as_deref().expect("session");
    let pictures = Arc::new(Pictures::default());
    session
        .set_preview(Some(PreviewSetup {
            factory: Arc::new(CFrameGrabberFactory::from_library(lib)),
            listener: pictures.clone(),
            options: GrabOptions::default(),
        }))
        .expect("set preview");
    session
        .open_local(path, request(open_id, StartAt::Beginning, true))
        .expect("open");
    wait_for_session(session, "loaded", LIMIT, |s| {
        s.state().status == PlaybackStatus::Paused && s.state().duration_ms.is_some()
    });

    let name = path.file_name().unwrap().to_string_lossy().into_owned();
    let (mut worst, mut exact) = (0, 0);
    // Fourteen places all over, and six on or just after the keyframes.
    let anywhere = (0..12).map(|i| 1_234 + i * 4_111);
    // The first seconds, where there is nothing to go back to.
    let start = [300, 1_700];
    let keyframes = (1..4).flat_map(|i| [i * 10_010 + 20, i * 10_010 + 300]);
    let indexed = !name.ends_with(".ts");
    let mut times = Vec::new();
    for target in anywhere.chain(keyframes).chain(start) {
        let target = target.min(LENGTH_MS - 1_000);
        let time = picture(session, &pictures, target);
        exact += u32::from(time.abs_diff(target) <= 50);
        let (position, _) = land(session, time + 1);
        times.push(time);
        worst = worst.max(position.abs_diff(time));
        assert!(
            position.abs_diff(time) <= 1,
            "{name}: picture of {time} for {target}, playing from {position}"
        );
    }

    if !indexed {
        seek_cost(&harness, session, &name, &times);
        session.stop().expect("stop");
        return;
    }

    // A release on a keyframe starts at it. Going a frame further back has to
    // decode all of the ten seconds before, which shows how long that takes.
    let (mut on, mut before) = (Duration::ZERO, Duration::ZERO);
    for i in [2, 4, 1, 3] {
        let time = picture(session, &pictures, i * 10_000 + 5);
        before += land(session, time - 30).1;
        land(session, 500);
        on += land(session, time + 1).1;
        land(session, 500);
    }
    println!("{name}: {exact} of 20 exact, worst {worst} ms; on a keyframe {on:?}, just before one {before:?}");
    assert!(on * 2 < before, "{name}: {on:?} against {before:?}");
    session.stop().expect("stop");
}

#[test]
fn playback_starts_at_the_frame_of_the_seek_bar_picture() {
    let Some(lib) = require_libmpv() else { return };
    // Only the playback library built for the apps can fetch pictures.
    if CFrameGrabberFactory::from_library(&lib).create().is_err() {
        eprintln!("skipped: the player library has no frame functions");
        return;
    }
    let dir = TestDir::new("scrub");
    let mut films = vec![
        film(&dir, "even.mkv", "25", 250, &[]),
        film(&dir, "odd.mp4", "24000/1001", 240, &[]),
    ];
    // Keyframes half a second, one and two seconds apart, times not from zero.
    for (name, gop) in [("half.ts", 15), ("one.ts", 30), ("two.ts", 60)] {
        let late = ["-output_ts_offset", "1000"];
        films.push(film(&dir, name, "30000/1001", gop, &late));
    }
    for (index, path) in films.iter().enumerate() {
        play_from_the_picture(&lib, &dir, path, 700 + index as u64);
    }
    resume(&lib, &dir, &films[3]);
    // Wider apart than covered: the seek ends late, and this says by how much.
    let wide = film(&dir, "ten.ts", "30000/1001", 300, &[]);
    let store = Arc::new(InMemoryProgressStore::new());
    let harness =
        RealSession::new(&lib, &dir.path().join("wide"), store, vec![]).expect("start mpv");
    let session: &PlayerSession = harness.session.as_deref().expect("session");
    session
        .open_local(&wide, request(900, StartAt::Beginning, true))
        .expect("open");
    wait_for_session(session, "loaded", LIMIT, |s| {
        s.state().status == PlaybackStatus::Paused && s.state().duration_ms.is_some()
    });
    for to in [1_202_u64, 9_000, 15_013, 25_025, 45_000] {
        session.seek_to(to, SeekMode::Exact).expect("seek");
        std::thread::sleep(Duration::from_millis(1_500));
        println!(
            "ten.ts: seek to {to} ended at {}",
            session.state().position_ms
        );
    }
    // The next file of the same player goes without it again.
    let early = |wanted: f64| {
        wait_for_session(session, "seek offset", LIMIT, |s| {
            s.get_property_string("hr-seek-demuxer-offset")
                .expect("offset")
                .and_then(|value| value.parse::<f64>().ok())
                .is_some_and(|value| (value - wanted).abs() < 0.001)
        });
    };
    early(2.5);
    session
        .open_local(&films[0], request(901, StartAt::Beginning, true))
        .expect("open");
    early(0.0);
}
