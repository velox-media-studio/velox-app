//! What a viewer sees when the server or the network misbehaves.
//!
//! The buffers are about one megabyte on each side, so a few seconds of sound.

use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use velox_player::ConnectionLostKind;
use velox_player::{ConnectionState, PlaybackStatus, PlayerState, SeekMode};
use velox_session::{StartAt, SubtitleLocation};

use crate::harness::{brief, request, wav, Player};
use crate::server::Server;

/// 192 KB a second.
const MS: u64 = 60_000;

/// Only stops a broken test from hanging.
const FAILS_WITHIN: Duration = Duration::from_secs(90);

/// Once the data stops an error has to show within this, on top of what is
/// still buffered.
const GRACE: Duration = Duration::from_secs(60);

fn small_buffers() -> Option<Player> {
    Player::with(|options| {
        options.player.demuxer_max_bytes_mb = 1;
        options.read_ahead.chunk_size = 256 * 1024;
        options.read_ahead.max_cached_bytes = 1024 * 1024;
        options.read_ahead.prefetch_chunks = 2;
    })
}

fn server() -> Server {
    Server::new(wav(MS, 48_000, 2))
}

/// Breaks something during playback. The error has to show in time and, when
/// it first shows, say what is wrong.
fn breaks(
    player: &Player,
    what: &str,
    cause: ConnectionLostKind,
    break_it: impl FnOnce(),
) -> PlayerState {
    let before = player.session.state();
    let buffered = Duration::from_millis(
        before
            .buffered_ms
            .unwrap_or(0)
            .saturating_sub(before.position_ms),
    );
    let started = Instant::now();
    break_it();
    let state = player.wait_within(FAILS_WITHIN, what, |s| s.status == PlaybackStatus::Error);
    let took = started.elapsed();
    eprintln!(
        "{what}: error after {took:?} with {buffered:?} buffered; {:?} {:?}",
        state.error.as_ref().map(|e| e.kind),
        state.connection
    );
    assert!(took <= buffered + GRACE, "{what}: took {took:?}");
    assert!(
        matches!(&state.connection, ConnectionState::Lost { category, .. } if *category == cause),
        "{what}: {}",
        brief(&state)
    );
    state
}

fn open(player: &Player, server: &Server, at: StartAt) -> u64 {
    player
        .session
        .open_url(&server.url(), request(1, at, false))
        .expect("open")
}

fn failed(player: &Player, what: &str) -> PlayerState {
    let started = Instant::now();
    let state = player.wait_within(FAILS_WITHIN, what, |s| s.status == PlaybackStatus::Error);
    eprintln!(
        "{what}: error after {:?}; {}",
        started.elapsed(),
        brief(&state)
    );
    state
}

#[test]
fn choices_survive_an_error_and_a_retry() {
    let Some(player) = small_buffers() else {
        return;
    };
    let mut server = server();
    open(&player, &server, StartAt::Beginning);
    player.playing_at(1_000);
    let session = &player.session;
    let subtitle = |name: &str| {
        let path = player.path(name);
        std::fs::write(&path, "1\n00:00:00,000 --> 00:01:00,000\nline\n\n").unwrap();
        session
            .add_subtitle(SubtitleLocation::LocalPath(path), None, None, false)
            .expect("add subtitle");
    };
    subtitle("one.en.srt");
    subtitle("two.fr.srt");
    let state = player.wait("two subtitle tracks", |s| {
        s.tracks.iter().filter(|t| t.is_external).count() == 2
    });
    let ids: Vec<i64> = state
        .tracks
        .iter()
        .filter(|t| t.is_external)
        .map(|t| t.id)
        .collect();
    session.select_subtitle_track(Some(ids[0])).unwrap();
    session.select_secondary_subtitle(Some(ids[1])).unwrap();
    session.set_audio_delay(250).unwrap();
    session.set_subtitle_delay(-750).unwrap();
    session.set_speed(1.5).unwrap();
    player.wait("choices applied", |s| {
        s.active_subtitle_track_id == Some(ids[0])
            && s.secondary_subtitle_track_id == Some(ids[1])
            && s.speed == 1.5
    });
    let audio = session.state().active_audio_track_id;

    server.stop();
    let lost = failed(&player, "server stopped");
    assert!(lost.position_ms >= 1_000 && lost.position_ms < MS - 5_000);
    let saved = player.store.saved(1).expect("saved on failure");
    assert!(!saved.completed, "{saved:?}");
    assert!(
        saved.position_ms.abs_diff(lost.position_ms) <= 1_000,
        "saved {} shown {}",
        saved.position_ms,
        lost.position_ms
    );

    server.start();
    session.retry().unwrap();
    let back = player.playing_at(lost.position_ms + 500);
    assert!(
        back.position_ms < lost.position_ms + 5_000,
        "{}",
        brief(&back)
    );
    let back = player.wait("choices restored", |s| {
        s.active_subtitle_track_id == Some(ids[0]) && s.secondary_subtitle_track_id == Some(ids[1])
    });
    assert_eq!(back.active_audio_track_id, audio);
    assert_eq!(back.audio_delay_ms, 250);
    assert_eq!(back.subtitle_delay_ms, -750);
    assert_eq!(back.speed, 1.5);
    assert_eq!(player.property("speed"), "1.500000");
    assert_eq!(player.property("audio-delay"), "0.250000");
    assert_eq!(player.property("sub-delay"), "-0.750000");
    assert_eq!(player.property("sid"), ids[0].to_string());
    assert_eq!(player.property("secondary-sid"), ids[1].to_string());
}

#[test]
fn server_down_before_the_open() {
    let Some(player) = small_buffers() else {
        return;
    };
    let mut server = server();
    server.stop();
    open(&player, &server, StartAt::Beginning);
    failed(&player, "open with the server down");
    server.start();
    player.session.retry().unwrap();
    player.playing_at(500);
}

/// The connection is cut while a file is being opened. Once the player has the
/// address, only the session can end its attempts to connect in time.
#[test]
fn server_gone_during_the_open_never_stays_opening() {
    let Some(player) = small_buffers() else {
        return;
    };
    let mut server = server();
    server.throttle(2_000_000);
    for wait_ms in [0, 60, 250] {
        open(&player, &server, StartAt::Position(30_000));
        std::thread::sleep(Duration::from_millis(wait_ms));
        server.stop();
        let cut = std::time::Instant::now();
        let end = player.wait_within(GRACE, "settled", |s| {
            matches!(
                s.status,
                PlaybackStatus::Error | PlaybackStatus::Playing | PlaybackStatus::Ended
            )
        });
        println!(
            "cut after {wait_ms} ms: {:?} {}",
            cut.elapsed(),
            brief(&end)
        );
        server.start();
        player.session.stop().unwrap();
        player.wait("idle", |s| s.status == PlaybackStatus::Idle);
    }
}

#[test]
fn server_gone_then_back_before_the_error() {
    let Some(player) = small_buffers() else {
        return;
    };
    let mut server = server();
    // Twice as fast as it plays, so that little is on its way when the server
    // goes: otherwise the local sockets can hold half a minute of sound.
    server.throttle(400_000);
    open(&player, &server, StartAt::Beginning);
    player.playing_at(1_000);
    server.stop();
    let dry = player.wait("buffer played out", |s| {
        s.status == PlaybackStatus::Buffering
    });
    server.start();
    player.session.on_network_changed();
    let back = player.playing_at(dry.position_ms + 500);
    assert!(
        back.position_ms < dry.position_ms + 5_000,
        "{}",
        brief(&back)
    );
    assert!(player
        .seen
        .states
        .lock()
        .unwrap()
        .iter()
        .all(|s| s.error.is_none()));
}

#[test]
fn seek_past_the_buffer_while_the_server_is_gone_then_back() {
    let Some(player) = small_buffers() else {
        return;
    };
    let mut server = server();
    open(&player, &server, StartAt::Beginning);
    player.playing_at(1_000);
    server.stop();
    player.session.seek_to(40_000, SeekMode::Exact).unwrap();
    std::thread::sleep(Duration::from_secs(2));
    let waiting = player.session.state();
    assert_eq!(waiting.position_ms, 40_000, "{}", brief(&waiting));
    server.start();
    player.session.on_network_changed();
    let back = player.playing_at(40_500);
    assert!(back.position_ms < 45_000, "{}", brief(&back));
}

/// With nothing left to play the screen must not wait for minutes.
#[test]
fn waiting_for_data_is_not_shown_as_playing() {
    let Some(player) = small_buffers() else {
        return;
    };
    let mut server = server();
    open(&player, &server, StartAt::Beginning);
    player.playing_at(1_000);
    server.stop();
    player.session.seek_to(40_000, SeekMode::Exact).unwrap();
    player.wait_within(Duration::from_secs(10), "shown as buffering", |s| {
        s.status == PlaybackStatus::Buffering
    });
}

#[test]
fn playback_without_data_ends_in_an_error_that_says_why() {
    let Some(player) = small_buffers() else {
        return;
    };
    let mut server = server();
    open(&player, &server, StartAt::Beginning);
    player.playing_at(1_000);
    breaks(
        &player,
        "server stopped",
        ConnectionLostKind::Unreachable,
        || server.stop(),
    );
}

#[test]
fn a_stalled_server_ends_in_an_error_that_says_why() {
    let Some(player) = small_buffers() else {
        return;
    };
    let server = server();
    open(&player, &server, StartAt::Beginning);
    player.playing_at(1_000);
    breaks(
        &player,
        "server stalled",
        ConnectionLostKind::Timeout,
        || server.stall(true),
    );
}

#[test]
fn a_cut_connection_that_comes_right_back_is_not_an_error() {
    let Some(player) = small_buffers() else {
        return;
    };
    let server = server();
    server.throttle(400_000);
    open(&player, &server, StartAt::Beginning);
    for turn in 1..=12u64 {
        player.playing_at(turn * 500);
        server.blip();
    }
    player.playing_at(7_000);
    let states = player.seen.states.lock().unwrap();
    assert!(states.iter().all(|s| s.error.is_none()));
}

/// 50 KB a second for a 192 KB a second file: slow, never broken.
#[test]
#[ignore = "takes about 40 s"]
fn a_very_slow_server_only_buffers() {
    let Some(player) = small_buffers() else {
        return;
    };
    let server = server();
    server.throttle(50_000);
    open(&player, &server, StartAt::Beginning);
    let started = Instant::now();
    let mut statuses = Vec::new();
    while started.elapsed() < Duration::from_secs(30) {
        let state = player.session.state();
        assert_ne!(state.status, PlaybackStatus::Error, "{}", brief(&state));
        assert_ne!(state.status, PlaybackStatus::Ended, "{}", brief(&state));
        if statuses.last() != Some(&state.status) {
            eprintln!("{:?} {}", started.elapsed(), brief(&state));
            statuses.push(state.status);
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(player.session.state().position_ms > 3_000);
    player.session.seek_to(45_000, SeekMode::Exact).unwrap();
    player.wait_within(Duration::from_secs(60), "seek on a slow link", |s| {
        s.status == PlaybackStatus::Playing && s.position_ms >= 45_100
    });
}

#[test]
fn a_replaced_file_is_reported() {
    let Some(player) = small_buffers() else {
        return;
    };
    let server = server();
    open(&player, &server, StartAt::Beginning);
    player.playing_at(1_000);
    server.replace(wav(MS / 2, 48_000, 2));
    player.session.seek_to(25_000, SeekMode::Exact).unwrap();
    let lost = failed(&player, "file replaced by a shorter one");
    eprintln!(
        "category {:?}",
        lost.error.as_ref().map(|e| (e.kind, &e.message))
    );
    player.session.retry().unwrap();
    let back = player.playing_at(25_200);
    assert_eq!(back.duration_ms, Some(MS / 2), "{}", brief(&back));
}

#[test]
fn a_changed_password_is_reported() {
    let Some(player) = small_buffers() else {
        return;
    };
    let server = server();
    open(&player, &server, StartAt::Beginning);
    player.playing_at(1_000);
    let lost = breaks(
        &player,
        "password changed",
        ConnectionLostKind::Unauthorized,
        || {
            server.refuse_password(true);
            server.blip();
        },
    );
    player.session.retry().unwrap();
    std::thread::sleep(Duration::from_millis(500));
    let again = player.wait("still refused", |s| s.status == PlaybackStatus::Error);
    eprintln!("after a retry with the wrong password: {}", brief(&again));
    server.refuse_password(false);
    player.session.retry().unwrap();
    player.playing_at(lost.position_ms + 500);
}

#[test]
fn platform_events_while_healthy_change_nothing() {
    let Some(player) = small_buffers() else {
        return;
    };
    let server = server();
    open(&player, &server, StartAt::Beginning);
    player.playing_at(1_000);
    for _ in 0..20 {
        player.session.on_network_changed();
        player.session.on_background().unwrap();
        player.session.on_foreground().unwrap();
    }
    player.clock.skew_ms.store(8 * 3_600_000, Ordering::SeqCst);
    player.session.on_foreground().unwrap();
    player.session.on_network_changed();
    let state = player.playing_at(3_000);
    assert!(state.error.is_none());
    assert!(state.position_ms < 10_000, "{}", brief(&state));

    player.session.pause().unwrap();
    let at = player.paused().position_ms;
    player.clock.skew_ms.store(30 * 3_600_000, Ordering::SeqCst);
    player.session.on_network_changed();
    player.session.on_foreground().unwrap();
    std::thread::sleep(Duration::from_millis(500));
    let state = player.session.state();
    assert_eq!(state.status, PlaybackStatus::Paused, "{}", brief(&state));
    assert!(state.position_ms.abs_diff(at) < 200);
    player.session.play().unwrap();
    player.playing_at(at + 1_000);
}
