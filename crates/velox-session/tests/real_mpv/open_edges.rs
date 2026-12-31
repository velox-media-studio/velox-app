//! What the real player does around failed, repeated, and cut-off opens.

use super::support::{require_libmpv, write_wav, TestDir};
use super::{open_fds_for_path, request, wait_for_session, BreakingSource, RealSession};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;
use velox_player::{PlaybackStatus, PlayerState};
use velox_session::{InMemoryProgressStore, PlayerSession, StartAt};

const LONG: Duration = Duration::from_secs(20);

struct Setup {
    dir: TestDir,
    store: Arc<InMemoryProgressStore>,
    harness: RealSession,
}

fn start(label: &str) -> Option<Setup> {
    let lib = require_libmpv()?;
    let dir = TestDir::new(label);
    let store = Arc::new(InMemoryProgressStore::new());
    let harness = RealSession::new(&lib, dir.path(), store.clone(), vec![]).expect("start mpv");
    Some(Setup {
        dir,
        store,
        harness,
    })
}

fn wait(session: &PlayerSession, what: &str, check: impl Fn(&PlayerState) -> bool) -> PlayerState {
    wait_for_session(session, what, LONG, |session| check(&session.state()));
    session.state()
}

/// Plays a short file, then opens a missing one at 1:30:00 and returns the
/// position and duration shown next to the error.
fn failed_open(setup: &Setup) -> (u64, Option<u64>) {
    let session = setup.harness.session();
    let short = setup.dir.path().join("short.wav");
    write_wav(&short, 5_000);
    session
        .open_local(&short, request(1, StartAt::Beginning, false))
        .expect("open");
    wait(session, "short file", |s| {
        s.status == PlaybackStatus::Playing && s.duration_ms.is_some()
    });
    session
        .open_local(
            setup.dir.path().join("missing.mkv"),
            request(2, StartAt::Position(5_400_000), false),
        )
        .expect("open missing");
    wait(session, "error", |s| s.status == PlaybackStatus::Error);
    // Anything the replaced file still had to say has arrived by now.
    std::thread::sleep(Duration::from_millis(100));
    let state = session.state();
    (state.position_ms, state.duration_ms)
}

#[test]
fn real_failed_open_never_shows_the_previous_file() {
    let Some(setup) = start("failed-open") else {
        return;
    };
    for attempt in 0..100 {
        assert_eq!(failed_open(&setup), (5_400_000, None), "attempt {attempt}");
    }
}

#[test]
fn real_failed_open_keeps_the_start_position_with_a_busy_event_thread() {
    let Some(setup) = start("failed-open-busy") else {
        return;
    };
    setup
        .harness
        .start_file_delay_ms
        .store(100, Ordering::SeqCst);
    assert_eq!(
        failed_open(&setup),
        (5_400_000, None),
        "events: {:#?}",
        setup.harness.events.lock().expect("events")
    );
}

#[cfg(unix)]
#[test]
fn real_descriptor_opens_in_sequence_all_load_and_close() {
    use std::os::unix::io::IntoRawFd;
    let Some(setup) = start("fd-sequence") else {
        return;
    };
    let session = setup.harness.session();
    let path = setup.dir.path().join("a.wav");
    write_wav(&path, 3_000);
    for index in 0..200 {
        let fd = std::fs::File::open(&path).expect("open").into_raw_fd();
        session
            .open_fd(fd, request(index, StartAt::Beginning, true))
            .expect("open fd");
        wait(session, "loaded", |s| s.status == PlaybackStatus::Paused);
        session.stop().expect("stop");
    }
    wait_for_session(session, "every descriptor closed", LONG, |_| {
        open_fds_for_path(&path) == 0
    });
}

#[test]
fn real_speed_of_the_previous_file_is_not_carried_over() {
    let Some(setup) = start("speed") else {
        return;
    };
    let session = setup.harness.session();
    for name in ["a.wav", "b.wav"] {
        write_wav(&setup.dir.path().join(name), 5_000);
    }
    session
        .open_local(
            setup.dir.path().join("a.wav"),
            request(1, StartAt::Beginning, false),
        )
        .expect("open a");
    wait(session, "a", |s| s.status == PlaybackStatus::Playing);
    session.set_speed(2.0).expect("speed");
    session
        .open_local(
            setup.dir.path().join("b.wav"),
            request(2, StartAt::Beginning, false),
        )
        .expect("open b");
    wait(session, "b", |s| s.status == PlaybackStatus::Playing);
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(session.state().speed, 1.0);
    let player_speed: f64 = session
        .get_property_string("speed")
        .expect("read speed")
        .expect("speed")
        .parse()
        .expect("number");
    assert_eq!(player_speed, 1.0);
}

#[test]
fn real_paused_load_at_the_end_is_ended() {
    let Some(setup) = start("paused-end") else {
        return;
    };
    let session = setup.harness.session();
    let path = setup.dir.path().join("a.wav");
    write_wav(&path, 5_000);
    session
        .open_local(&path, request(1, StartAt::Position(5_000), true))
        .expect("open");
    let state = wait(session, "end", |s| s.status == PlaybackStatus::Ended);
    assert_eq!((state.position_ms, state.error), (5_000, None));
}

/// Needs `ffmpeg` in `PATH` to build a 60 s file without a duration.
#[test]
fn real_cut_stream_without_duration_is_not_saved_as_watched() {
    let Some(setup) = start("broken-stream") else {
        return;
    };
    let session = setup.harness.session();
    let file = setup.dir.path().join("live.mkv");
    let built = std::process::Command::new("ffmpeg")
        .args(["-v", "error", "-f", "lavfi", "-i", "sine=d=60"])
        .args(["-c:a", "pcm_s16le", "-f", "matroska", "-live", "1"])
        .arg(&file)
        .status();
    assert!(
        built.is_ok_and(|status| status.success()),
        "ffmpeg is needed"
    );
    let source = BreakingSource {
        data: bytes::Bytes::from(std::fs::read(&file).expect("read")),
        fail_from: 2_500_000,
        cut: Arc::new(AtomicBool::new(true)),
        content_type: "video/x-matroska",
    };
    session
        .open_source(
            Arc::new(source),
            "live.mkv",
            request(7, StartAt::Beginning, false),
        )
        .expect("open source");
    wait(session, "playing", |s| s.status == PlaybackStatus::Playing);
    session.set_speed(4.0).expect("speed");
    let state = wait(session, "end", |s| {
        matches!(s.status, PlaybackStatus::Ended | PlaybackStatus::Error)
    });
    session.flush().expect("flush");
    let sample = setup.store.samples().get(&7).cloned();
    assert!(
        state.status == PlaybackStatus::Error && sample.as_ref().is_some_and(|s| !s.completed),
        "status={:?} connection={:?} saved={sample:?} events={:#?}",
        state.status,
        state.connection,
        setup.harness.events.lock().expect("events")
    );
}

/// The player leaves the folder of what it opens alone. Looking for files that
/// go with a video is the session's work; a player that lists the folder too
/// keeps every later command waiting while it does, which in a folder with very
/// many files is long enough to leave quick opens stuck in loading.
#[test]
fn real_open_does_not_pick_up_files_next_to_the_video() {
    // A 1x1 picture, named like the cover art the player would look for.
    const PICTURE: &[u8] = &[
        0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44,
        0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x00, 0x00, 0x00, 0x00, 0x3a,
        0x7e, 0x9b, 0x55, 0x00, 0x00, 0x00, 0x0a, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9c, 0x63, 0x60,
        0x00, 0x00, 0x00, 0x02, 0x00, 0x01, 0x48, 0xaf, 0xa4, 0x71, 0x00, 0x00, 0x00, 0x00, 0x49,
        0x45, 0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
    ];
    let Some(setup) = start("neighbours") else {
        return;
    };
    let session = setup.harness.session();
    let audio = setup.dir.path().join("film.wav");
    write_wav(&audio, 5_000);
    for name in ["film.png", "cover.png"] {
        std::fs::write(setup.dir.path().join(name), PICTURE).expect("write picture");
    }
    session
        .open_local(&audio, request(1, StartAt::Beginning, true))
        .expect("open");
    let state = wait(session, "tracks", |s| {
        s.duration_ms.is_some() && !s.tracks.is_empty()
    });
    assert_eq!(state.tracks.len(), 1, "{:?}", state.tracks);
}
