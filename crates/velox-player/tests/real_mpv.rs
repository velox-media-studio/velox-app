//! Integration tests against a real `libmpv` loaded from `VELOX_LIBMPV`.
//! When the environment variable is unset the tests print the reason and skip.

#[path = "support/real_mpv.rs"]
mod support;

use std::time::Duration;
use support::{approx, require_libmpv, wait_for, write_srt, write_wav, RealPlayer, TestDir};
use velox_player::{LoadRequest, PlaybackStatus, PlayerErrorKind, SeekMode};
#[test]
fn real_mpv_play_pause_seek_and_restart() {
    let Some(lib) = require_libmpv() else {
        return;
    };
    let dir = TestDir::new("play");
    let wav = dir.path().join("tone.wav");
    write_wav(&wav, 2_500);
    let player = RealPlayer::new(&lib).expect("start real mpv");
    let controller = player.controller();

    controller
        .load(&LoadRequest {
            url: wav.to_string_lossy().into_owned(),
            start_position_ms: None,
            paused: false,
        })
        .expect("load");
    let state = wait_for(controller, "playing", Duration::from_secs(5), |s| {
        s.status == PlaybackStatus::Playing
    });
    let duration = state.duration_ms.expect("duration known");
    assert!(approx(duration, 2_500, 150), "duration was {duration}");

    controller.pause().expect("pause");
    wait_for(controller, "paused", Duration::from_secs(2), |s| {
        s.status == PlaybackStatus::Paused && s.paused
    });

    controller.toggle_play_pause().expect("resume");
    wait_for(controller, "resumed", Duration::from_secs(2), |s| {
        s.status == PlaybackStatus::Playing && !s.paused
    });

    controller.seek_to(1_200, SeekMode::Exact).expect("seek");
    let state = wait_for(controller, "seek completion", Duration::from_secs(3), |s| {
        !s.seeking && approx(s.position_ms, 1_200, 250)
    });
    assert_eq!(state.status, PlaybackStatus::Playing);

    let state = wait_for(controller, "ended", Duration::from_secs(4), |s| {
        s.status == PlaybackStatus::Ended
    });
    assert_eq!(state.error, None);

    controller.play().expect("restart after end");
    let state = wait_for(
        controller,
        "restarted from start",
        Duration::from_secs(3),
        |s| s.status == PlaybackStatus::Playing && s.position_ms < 800,
    );
    assert_eq!(state.error, None);
}

#[test]
fn real_mpv_missing_file_is_source_unavailable() {
    let Some(lib) = require_libmpv() else {
        return;
    };
    let dir = TestDir::new("missing");
    let missing = dir.path().join("does-not-exist.mp4");
    let player = RealPlayer::new(&lib).expect("start real mpv");
    let controller = player.controller();
    controller
        .load(&LoadRequest {
            url: missing.to_string_lossy().into_owned(),
            start_position_ms: None,
            paused: false,
        })
        .expect("load request");
    let state = wait_for(controller, "error", Duration::from_secs(4), |s| {
        s.status == PlaybackStatus::Error
    });
    let error = state.error.expect("structured error");
    assert_eq!(error.kind, PlayerErrorKind::SourceUnavailable);
    assert!(!error.message.is_empty());
}

#[test]
fn real_mpv_reload_two_files_shows_second() {
    let Some(lib) = require_libmpv() else {
        return;
    };
    let dir = TestDir::new("two");
    let first = dir.path().join("first.wav");
    let second = dir.path().join("second.wav");
    write_wav(&first, 1_000);
    write_wav(&second, 1_800);
    let player = RealPlayer::new(&lib).expect("start real mpv");
    let controller = player.controller();

    controller
        .load(&LoadRequest {
            url: first.to_string_lossy().into_owned(),
            start_position_ms: None,
            paused: false,
        })
        .expect("load first");
    wait_for(controller, "first playing", Duration::from_secs(5), |s| {
        s.status == PlaybackStatus::Playing
    });

    let second_url = second.to_string_lossy().into_owned();
    controller
        .load(&LoadRequest {
            url: second_url.clone(),
            start_position_ms: None,
            paused: false,
        })
        .expect("load second");
    let state = wait_for(controller, "second playing", Duration::from_secs(5), |s| {
        s.current_url.as_deref() == Some(second_url.as_str()) && s.status == PlaybackStatus::Playing
    });
    let duration = state.duration_ms.expect("second duration");
    assert!(approx(duration, 1_800, 150), "duration was {duration}");
}

#[test]
fn real_mpv_external_subtitle_appears_in_track_list() {
    let Some(lib) = require_libmpv() else {
        return;
    };
    let dir = TestDir::new("subs");
    let wav = dir.path().join("tone.wav");
    let srt = dir.path().join("tone.srt");
    write_wav(&wav, 1_500);
    write_srt(&srt);
    let player = RealPlayer::new(&lib).expect("start real mpv");
    let controller = player.controller();
    controller
        .load(&LoadRequest {
            url: wav.to_string_lossy().into_owned(),
            start_position_ms: None,
            paused: false,
        })
        .expect("load");
    wait_for(controller, "playing", Duration::from_secs(5), |s| {
        s.status == PlaybackStatus::Playing
    });
    controller
        .add_external_subtitle(&srt.to_string_lossy(), "Test Sub", "eng", true)
        .expect("add subtitle");
    let state = wait_for(
        controller,
        "external subtitle track",
        Duration::from_secs(4),
        |s| {
            s.tracks.iter().any(|t| {
                t.track_type == velox_player::TrackType::Subtitle
                    && t.is_external
                    && t.title.as_deref() == Some("Test Sub")
            })
        },
    );
    let track = state
        .tracks
        .iter()
        .find(|t| {
            t.track_type == velox_player::TrackType::Subtitle
                && t.is_external
                && t.title.as_deref() == Some("Test Sub")
        })
        .expect("newly added subtitle track present");
    assert_eq!(track.lang.as_deref(), Some("eng"));
    assert_eq!(state.active_subtitle_track_id, Some(track.id));
}
