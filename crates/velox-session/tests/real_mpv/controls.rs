//! Basic playback controls against the real player.

use super::support::{require_libmpv, write_wav, TestDir};
use super::{approx, request, wait_for_session, write_srt, RealSession};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use velox_player::{PlaybackStatus, PlayerErrorKind, SeekMode, TrackType};
use velox_session::{InMemoryProgressStore, StartAt, SubtitleLocation};

fn start(label: &str) -> Option<(TestDir, RealSession)> {
    let lib = require_libmpv()?;
    let dir = TestDir::new(label);
    let store = Arc::new(InMemoryProgressStore::new());
    let harness = RealSession::new(&lib, dir.path(), store, vec![]).expect("start mpv");
    Some((dir, harness))
}

fn wav(dir: &TestDir, name: &str, duration_ms: u32) -> PathBuf {
    let path = dir.path().join(name);
    write_wav(&path, duration_ms);
    path
}

#[test]
fn real_session_play_pause_seek_end_and_play_again() {
    let Some((dir, harness)) = start("controls") else {
        return;
    };
    let session = harness.session();
    session
        .open_local(
            wav(&dir, "tone.wav", 2_500),
            request(60, StartAt::Beginning, false),
        )
        .expect("open");
    let state = wait_for_session(session, "playing", Duration::from_secs(5), |s| {
        let state = s.state();
        state.status == PlaybackStatus::Playing && state.duration_ms.is_some()
    });
    let duration = session.state().duration_ms.expect("duration");
    assert!(approx(duration, 2_500, 150), "duration was {duration}");
    assert_eq!(state.error, None);

    session.pause().expect("pause");
    wait_for_session(session, "paused", Duration::from_secs(2), |s| {
        let state = s.state();
        state.status == PlaybackStatus::Paused && state.paused
    });
    session.toggle_play_pause().expect("resume");
    wait_for_session(session, "resumed", Duration::from_secs(2), |s| {
        let state = s.state();
        state.status == PlaybackStatus::Playing && !state.paused
    });

    session.seek_to(1_200, SeekMode::Exact).expect("seek");
    wait_for_session(session, "seek completion", Duration::from_secs(3), |s| {
        let state = s.state();
        !state.seeking && approx(state.position_ms, 1_200, 250)
    });
    assert_eq!(session.state().status, PlaybackStatus::Playing);

    wait_for_session(session, "ended", Duration::from_secs(5), |s| {
        s.state().status == PlaybackStatus::Ended
    });
    assert_eq!(session.state().error, None);

    session.play().expect("play after the end");
    wait_for_session(
        session,
        "restarted from the start",
        Duration::from_secs(3),
        |s| {
            let state = s.state();
            state.status == PlaybackStatus::Playing && state.position_ms < 800
        },
    );
    assert_eq!(session.state().error, None);
}

#[test]
fn real_session_missing_file_is_source_unavailable() {
    let Some((dir, harness)) = start("missing") else {
        return;
    };
    let session = harness.session();
    session
        .open_local(
            dir.path().join("does-not-exist.mp4"),
            request(61, StartAt::Beginning, false),
        )
        .expect("the open itself succeeds");
    wait_for_session(session, "error", Duration::from_secs(4), |s| {
        s.state().status == PlaybackStatus::Error
    });
    let error = session.state().error.expect("structured error");
    assert_eq!(error.kind, PlayerErrorKind::SourceUnavailable);
    assert!(!error.message.is_empty());
}

#[test]
fn real_session_second_open_replaces_the_first() {
    let Some((dir, harness)) = start("two") else {
        return;
    };
    let session = harness.session();
    let first = wav(&dir, "first.wav", 1_000);
    let second = wav(&dir, "second.wav", 1_800);
    session
        .open_local(&first, request(62, StartAt::Beginning, false))
        .expect("open first");
    wait_for_session(session, "first playing", Duration::from_secs(5), |s| {
        s.state().status == PlaybackStatus::Playing
    });
    session
        .open_local(&second, request(63, StartAt::Beginning, false))
        .expect("open second");
    wait_for_session(session, "second playing", Duration::from_secs(5), |s| {
        let state = s.state();
        state.status == PlaybackStatus::Playing
            && state
                .current_url
                .as_deref()
                .is_some_and(|url| url.ends_with("second.wav"))
            && state
                .duration_ms
                .is_some_and(|duration| approx(duration, 1_800, 150))
    });
}

#[test]
fn real_session_added_subtitle_is_listed_and_selected() {
    let Some((dir, harness)) = start("added-subtitle") else {
        return;
    };
    let session = harness.session();
    // In its own directory, so it is not picked up as a companion file.
    let extra = dir.path().join("extra");
    std::fs::create_dir_all(&extra).expect("create");
    let srt = extra.join("added.srt");
    write_srt(&srt);
    session
        .open_local(
            wav(&dir, "tone.wav", 3_000),
            request(64, StartAt::Beginning, false),
        )
        .expect("open");
    wait_for_session(session, "playing", Duration::from_secs(5), |s| {
        s.state().status == PlaybackStatus::Playing
    });
    session
        .add_subtitle(
            SubtitleLocation::LocalPath(srt),
            Some("Test Sub".into()),
            Some("eng".into()),
            true,
        )
        .expect("add subtitle");
    wait_for_session(
        session,
        "added track selected",
        Duration::from_secs(4),
        |s| {
            let state = s.state();
            state.tracks.iter().any(|track| {
                track.track_type == TrackType::Subtitle
                    && track.is_external
                    && track.title.as_deref() == Some("Test Sub")
                    && track.lang.as_deref() == Some("eng")
                    && state.active_subtitle_track_id == Some(track.id)
            })
        },
    );
}
