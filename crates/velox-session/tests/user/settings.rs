//! What a viewer set stays set: the picture switched off, speed and volume,
//! the sleep timer, and "stop after this one".

use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;

use velox_player::{PlaybackStatus, PlayerState, QueueMode, SeekMode, SleepTimer};
use velox_protocol::source::BoxFuture;
use velox_session::{
    MediaLocation, MediaResolver, QueueItem, ResolvedMedia, SessionError, StartAt,
};

use crate::harness::{brief, request, wav, Player};
use crate::server::Server;

struct Local(PathBuf);

impl MediaResolver for Local {
    fn resolve<'a>(
        &'a self,
        _: tokio_util::sync::CancellationToken,
    ) -> BoxFuture<'a, Result<ResolvedMedia, SessionError>> {
        Box::pin(async move {
            let name = self.0.file_name().unwrap().to_string_lossy().into_owned();
            Ok(ResolvedMedia::new(
                MediaLocation::LocalPath(self.0.clone()),
                name,
            ))
        })
    }
}

/// A queue of items "0", "1", … with these contents.
fn queue(player: &Player, files: &[Vec<u8>]) -> Vec<QueueItem> {
    files
        .iter()
        .enumerate()
        .map(|(n, body)| {
            let path = player.path(&format!("{n}.clip"));
            std::fs::write(&path, body).unwrap();
            QueueItem {
                key: n.to_string(),
                title: format!("t{n}"),
                subtitle: None,
                file_id: Some(n as u64 + 1),
                resolver: Arc::new(Local(path)),
            }
        })
        .collect()
}

const WIDTH: u32 = 64;

/// A video with a tone, ten frames a second. `None` without `ffmpeg`, which is a
/// failure when playback tests are required.
fn video(player: &Player, seconds: u32) -> Option<Vec<u8>> {
    let path = player.path("video.mkv");
    let source = format!("testsrc=size=64x48:rate=10:duration={seconds}");
    let tone = format!("sine=frequency=440:duration={seconds}");
    let made = std::process::Command::new("ffmpeg")
        .args(["-y", "-loglevel", "error", "-f", "lavfi", "-i", &source])
        .args(["-f", "lavfi", "-i", &tone, "-c:a", "pcm_s16le"])
        .args(["-c:v", "mpeg4", "-g", "10", "-b:v", "400k"])
        .arg(&path)
        .status()
        .is_ok_and(|status| status.success());
    if !made {
        assert!(
            std::env::var_os("VELOX_PLAYBACK_REQUIRED").is_none(),
            "ffmpeg could not make a video"
        );
        eprintln!("skipping: ffmpeg is not available");
        return None;
    }
    Some(std::fs::read(path).expect("video"))
}

fn current(state: &PlayerState) -> Option<&str> {
    state.queue.as_ref()?.current_key.as_deref()
}

fn picture_is_back(player: &Player) {
    player.session.set_video_enabled(true).unwrap();
    let state = player.wait("a picture again", |s| {
        s.video_enabled && s.video.width == WIDTH && s.status == PlaybackStatus::Playing
    });
    player.playing_at(state.position_ms + 500);
    assert_ne!(player.property("vid"), "no");
}

fn picture_off(player: &Player) {
    player.wait("a picture", |s| s.video.width == WIDTH);
    player.session.set_video_enabled(false).unwrap();
    player.wait("no picture", |s| !s.video_enabled);
    player.wait("no video track", |_| player.property("vid") == "no");
}

#[test]
fn seeking_pausing_and_moving_on_without_a_picture() {
    let Some(player) = Player::with(|_| {}) else {
        return;
    };
    let session = &player.session;
    let Some(clip) = video(&player, 20) else {
        return;
    };
    let items = queue(&player, &[clip.clone(), clip]);
    session
        .open_queue(items, 0, StartAt::Beginning, false)
        .unwrap();
    player.playing_at(300);
    picture_off(&player);

    session.seek_to(8_000, SeekMode::Exact).unwrap();
    player.playing_at(8_300);
    session.pause().unwrap();
    let at = player.paused().position_ms;
    session.play().unwrap();
    player.playing_at(at + 300);
    session.next().unwrap();
    player.wait("the next one", |s| current(s) == Some("1"));
    player.playing_at(300);
    assert_eq!(player.property("vid"), "no");

    picture_is_back(&player);
}

#[test]
fn retrying_without_a_picture() {
    let Some(player) = Player::with(|options| {
        options.player.demuxer_max_bytes_mb = 1;
        options.read_ahead.chunk_size = 256 * 1024;
        options.read_ahead.max_cached_bytes = 1024 * 1024;
        options.read_ahead.prefetch_chunks = 2;
    }) else {
        return;
    };
    let Some(clip) = video(&player, 60) else {
        return;
    };
    let server = Server::new(clip);
    let session = &player.session;
    session
        .open_url(&server.url(), request(1, StartAt::Beginning, false))
        .unwrap();
    player.playing_at(300);
    picture_off(&player);

    server.refuse_password(true);
    server.blip();
    session.seek_to(50_000, SeekMode::Exact).unwrap();
    player.wait("an error", |s| s.status == PlaybackStatus::Error);
    server.refuse_password(false);
    session.retry().unwrap();
    player.playing_at(50_300);
    assert_eq!(player.property("vid"), "no");

    picture_is_back(&player);
}

#[test]
fn speed_mute_and_volume_stay_for_the_next_file() {
    let Some(player) = Player::with(|_| {}) else {
        return;
    };
    let session = &player.session;
    let tone = wav(20_000, 8_000, 1);
    let items = queue(&player, &[tone.clone(), tone.clone()]);
    session
        .open_queue(items, 0, StartAt::Beginning, false)
        .unwrap();
    player.playing_at(300);
    session.set_speed(1.5).unwrap();
    session.set_volume(40.0).unwrap();
    session.set_muted(true).unwrap();
    player.wait("applied", |_| player.property("mute") == "yes");

    let kept = |speed: f64| {
        let state = player.playing_at(300);
        assert_eq!(
            (state.speed, state.volume, state.is_muted),
            (speed, 40.0, true),
            "{}",
            brief(&state)
        );
        assert_eq!(player.property("speed"), format!("{speed:.6}"));
        assert_eq!(player.property("volume"), "40.000000");
        assert_eq!(player.property("mute"), "yes");
    };
    session.next().unwrap();
    player.wait("the next one", |s| current(s) == Some("1"));
    kept(1.5);

    // A file chosen by hand starts at normal speed.
    let other = player.path("other.wav");
    std::fs::write(&other, tone).unwrap();
    let open_id = session
        .open_local(&other, request(9, StartAt::Beginning, false))
        .unwrap();
    player.wait("the other file", |s| s.open_id == open_id);
    kept(1.0);
}

#[test]
fn a_sleep_timer_cancelled_while_fading_gives_the_volume_back() {
    let Some(player) = Player::with(|_| {}) else {
        return;
    };
    let session = &player.session;
    let tone = wav(30_000, 8_000, 1);
    let items = queue(&player, &[tone.clone(), tone]);
    session
        .open_queue(items, 0, StartAt::Beginning, false)
        .unwrap();
    player.playing_at(300);
    let volume = || player.property("volume").parse::<f64>().unwrap_or(0.0);
    session.set_volume(80.0).unwrap();
    player.wait("volume set", |_| volume() == 80.0);
    session.set_sleep_timer(SleepTimer::Minutes(1)).unwrap();
    player.wait("a timer", |s| {
        s.queue
            .as_ref()
            .is_some_and(|q| q.sleep_remaining_ms.is_some())
    });

    // Five seconds before the end of the timer.
    player.clock.skew_ms.store(55_000, Ordering::SeqCst);
    session.refresh_sleep_timer();
    player.wait("fading", |_| volume() < 60.0);
    session.set_sleep_timer(SleepTimer::Off).unwrap();
    player.wait("the volume back", |_| volume() == 80.0);
    std::thread::sleep(Duration::from_secs(1));
    let state = session.state();
    assert_eq!((state.status, volume()), (PlaybackStatus::Playing, 80.0));

    session.next().unwrap();
    player.wait("the next one", |s| current(s) == Some("1"));
    player.playing_at(500);
    assert_eq!(volume(), 80.0);
}

/// "Stop after this one" wins over a next item and over repeating this one.
fn stops_after_this_one(mode: QueueMode) {
    let Some(player) = Player::with(|_| {}) else {
        return;
    };
    let session = &player.session;
    let tone = wav(3_000, 8_000, 1);
    let items = queue(&player, &[tone.clone(), tone]);
    session.set_queue_mode(mode).unwrap();
    session
        .open_queue(items, 0, StartAt::Beginning, false)
        .unwrap();
    player.playing_at(300);
    session.set_sleep_timer(SleepTimer::EndOfItem).unwrap();
    let stopped = player.wait("stopped at the end", |s| {
        matches!(s.status, PlaybackStatus::Ended | PlaybackStatus::Paused)
    });
    // Longer than the wait before an automatic start.
    std::thread::sleep(Duration::from_secs(3));
    let state = session.state();
    assert_eq!(state.status, stopped.status, "{}", brief(&state));
    assert_eq!(current(&state), Some("0"), "{}", brief(&state));
    assert!(state.position_ms >= 2_900, "{}", brief(&state));
}

#[test]
fn stop_after_this_one_beats_the_next_item() {
    stops_after_this_one(QueueMode::Sequential);
}

#[test]
fn stop_after_this_one_beats_repeating_it() {
    stops_after_this_one(QueueMode::RepeatOne);
}

fn subtitles_shown(player: &Player) -> (String, String) {
    (
        player.property("sub-visibility"),
        player.property("secondary-sub-visibility"),
    )
}

#[test]
fn hidden_subtitles_come_back_with_the_next_file_and_after_a_stop() {
    let Some(player) = Player::with(|_| {}) else {
        return;
    };
    let session = &player.session;
    let items = queue(&player, &[wav(20_000, 8_000, 1), wav(20_000, 8_000, 1)]);
    session
        .open_queue(items, 0, StartAt::Beginning, false)
        .unwrap();
    player.playing_at(300);
    let shown = ("yes".to_string(), "yes".to_string());
    let hidden = ("no".to_string(), "no".to_string());
    let selected = (player.property("sid"), player.property("secondary-sid"));
    let hide = || {
        session.set_subtitles_hidden(true).unwrap();
        player.wait("hidden", |_| subtitles_shown(&player) == hidden);
    };

    hide();
    assert_eq!(
        (player.property("sid"), player.property("secondary-sid")),
        selected
    );
    session.set_subtitles_hidden(false).unwrap();
    player.wait("shown", |_| subtitles_shown(&player) == shown);

    hide();
    session.next().unwrap();
    player.wait("the next one", |s| current(s) == Some("1"));
    player.wait("shown", |_| subtitles_shown(&player) == shown);

    player.playing_at(300);
    hide();
    session.stop().unwrap();
    player.wait("shown", |_| subtitles_shown(&player) == shown);
}
