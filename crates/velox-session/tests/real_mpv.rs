//! Integration tests for `PlayerSession` against a real `libmpv` loaded from
//! `VELOX_LIBMPV`. When the environment variable is unset the tests print the
//! reason and skip.

#[allow(dead_code)]
#[path = "../../velox-player/tests/support/real_mpv.rs"]
mod support;

use std::path::Path;
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use support::{approx, require_libmpv, write_srt, write_wav, EventSink, RealMpvBridge, TestDir};
use velox_player::{
    PlaybackStatus, PlayerConfig, PlayerEvent, PlayerListener, PlayerPlatform, PlayerState,
    PropertyValue, SeekMode,
};
use velox_session::{
    InMemoryProgressStore, OpenRequest, PlayerSession, ProgressStore, SessionOptions, StartAt,
    SubtitleLocation,
};

struct NoopListener;

impl PlayerListener for NoopListener {
    fn on_state_changed(&self, _state: &PlayerState) {}

    fn on_position_changed(&self, _position_ms: u64, _buffered_ms: Option<u64>, _open_id: u64) {}
}

struct SessionSink(Arc<PlayerSession>);

impl EventSink for SessionSink {
    fn on_event(&self, event: PlayerEvent) {
        let _ = self.0.on_event(event);
    }

    fn on_property_changed(&self, name: &str, value: PropertyValue) {
        let _ = self.0.on_property_changed(name, value);
    }
}

struct RealSession {
    bridge: Option<Arc<RealMpvBridge>>,
    session: Option<Arc<PlayerSession>>,
    pump: Option<JoinHandle<()>>,
}

impl RealSession {
    fn new(
        lib: &Path,
        cache_dir: &Path,
        store: Arc<dyn ProgressStore>,
        preferred: Vec<&str>,
    ) -> Result<Self, String> {
        let bridge = Arc::new(RealMpvBridge::new(lib)?);
        let mut config = PlayerConfig::for_platform(PlayerPlatform::Linux);
        config.subtitle.preferred_languages = preferred.into_iter().map(String::from).collect();
        let mut options = SessionOptions::new(config, cache_dir.join("cache"));
        options.progress_store = store;
        let session = PlayerSession::with_options(bridge.clone(), Arc::new(NoopListener), options)
            .map_err(|error| format!("session: {error}"))?;
        let sink = Arc::new(SessionSink(session.clone()));
        let pump = bridge.spawn_pump(sink);
        Ok(Self {
            bridge: Some(bridge),
            session: Some(session),
            pump: Some(pump),
        })
    }

    fn session(&self) -> &Arc<PlayerSession> {
        self.session.as_ref().expect("session available")
    }
}

impl Drop for RealSession {
    fn drop(&mut self) {
        if let Some(session) = self.session.take() {
            let _ = session.close();
        }
        if let Some(bridge) = self.bridge.clone() {
            bridge.quit();
        }
        if let Some(pump) = self.pump.take() {
            let _ = pump.join();
        }
        self.bridge.take();
    }
}

fn wait_for_session(
    session: &PlayerSession,
    description: &str,
    timeout: Duration,
    mut predicate: impl FnMut(&PlayerSession) -> bool,
) -> PlayerState {
    let start = Instant::now();
    loop {
        let state = session.state();
        if predicate(session) {
            return state;
        }
        if start.elapsed() > timeout {
            panic!("timed out waiting for {description}; last state: {state:?}");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn request(file_id: u64, start_at: StartAt, paused: bool) -> OpenRequest {
    OpenRequest {
        file_id: Some(file_id),
        title: None,
        start_at,
        paused,
    }
}

#[test]
fn real_session_local_file_adds_and_selects_companion_subtitle() {
    let Some(lib) = require_libmpv() else {
        return;
    };
    let dir = TestDir::new("session-companion");
    let wav = dir.path().join("tone.wav");
    let srt = dir.path().join("tone.en.srt");
    write_wav(&wav, 2_000);
    write_srt(&srt);
    let store = Arc::new(InMemoryProgressStore::new());
    let harness = RealSession::new(&lib, dir.path(), store, vec!["en"]).expect("start real mpv");
    let session = harness.session();
    session
        .open_local(&wav, request(1, StartAt::Beginning, false))
        .expect("open local");
    let state = wait_for_session(
        session,
        "playing with selected companion subtitle",
        Duration::from_secs(5),
        |session| {
            let state = session.state();
            state.status == PlaybackStatus::Playing
                && state.tracks.iter().any(|track| {
                    track.track_type == velox_player::TrackType::Subtitle
                        && track.is_external
                        && track.lang.as_deref() == Some("en")
                })
                && state.active_subtitle_track_id.is_some()
        },
    );
    let external: Vec<_> = state
        .tracks
        .iter()
        .filter(|track| track.track_type == velox_player::TrackType::Subtitle && track.is_external)
        .collect();
    assert_eq!(external.len(), 1, "tracks: {:?}", state.tracks);
    assert_eq!(state.active_subtitle_track_id, Some(external[0].id));
    assert!(
        wait_for_session(session, "save after stop", Duration::from_secs(2), |_| true,)
            .current_url
            .is_some()
    );
    session.stop().expect("stop");
}

#[test]
fn real_session_rapid_switches_leave_last_file_subtitles_and_progress() {
    let Some(lib) = require_libmpv() else {
        return;
    };
    let dir = TestDir::new("session-switch");
    let first = dir.path().join("first.wav");
    let second = dir.path().join("second.wav");
    write_wav(&first, 1_200);
    write_wav(&second, 1_800);
    write_srt(&dir.path().join("first.en.srt"));
    write_srt(&dir.path().join("second.en.srt"));
    write_srt(&dir.path().join("second.zh.srt"));
    let store = Arc::new(InMemoryProgressStore::new());
    let harness = RealSession::new(&lib, dir.path(), store.clone(), vec!["en"]).expect("start mpv");
    let session = harness.session();
    for index in 0..30 {
        if index % 2 == 0 {
            session
                .open_local(&first, request(index + 1, StartAt::Beginning, false))
                .expect("open first");
        } else {
            session
                .open_local(&second, request(index + 1, StartAt::Beginning, false))
                .expect("open second");
        }
    }
    let last_id = 30u64;
    let state = wait_for_session(
        session,
        "last file playing with both subtitles",
        Duration::from_secs(6),
        |session| {
            let state = session.state();
            let external: Vec<_> = state
                .tracks
                .iter()
                .filter(|track| {
                    track.track_type == velox_player::TrackType::Subtitle && track.is_external
                })
                .collect();
            state.status == PlaybackStatus::Playing
                && state
                    .current_url
                    .as_deref()
                    .is_some_and(|url| url.ends_with("second.wav"))
                && external.len() >= 2
                && external
                    .iter()
                    .any(|track| track.lang.as_deref() == Some("en"))
                && external
                    .iter()
                    .any(|track| track.lang.as_deref() == Some("zh"))
        },
    );
    let external: Vec<_> = state
        .tracks
        .iter()
        .filter(|track| track.track_type == velox_player::TrackType::Subtitle && track.is_external)
        .collect();
    assert_eq!(external.len(), 2, "tracks: {:?}", state.tracks);
    assert!(state.active_subtitle_track_id.is_some());
    session.stop().expect("stop");
    let samples = store.samples();
    let last = samples
        .get(&last_id)
        .expect("last file progress should be saved after stop");
    assert!(!last.completed, "last sample: {last:?}");
    assert!(
        last.position_ms <= 1_800 + 300,
        "last position out of range: {last:?}"
    );
}

#[test]
fn real_session_stop_then_resume_from_saved_position() {
    let Some(lib) = require_libmpv() else {
        return;
    };
    let dir = TestDir::new("session-resume");
    let wav = dir.path().join("resume.wav");
    write_wav(&wav, 4_000);
    let store = Arc::new(InMemoryProgressStore::new());
    let harness = RealSession::new(&lib, dir.path(), store.clone(), vec![]).expect("start mpv");
    let session = harness.session();
    session
        .open_local(&wav, request(40, StartAt::Beginning, false))
        .expect("open");
    wait_for_session(session, "playing", Duration::from_secs(5), |session| {
        session.state().status == PlaybackStatus::Playing
    });
    session.seek_to(1_800, SeekMode::Exact).expect("seek");
    wait_for_session(
        session,
        "seek completed",
        Duration::from_secs(3),
        |session| {
            let state = session.state();
            !state.seeking && approx(state.position_ms, 1_800, 400)
        },
    );
    session.stop().expect("stop");
    let saved = store
        .resume_position(40)
        .expect("saved resume position after stop");
    assert!(approx(saved, 1_800, 500), "saved position was {saved}");
    session
        .open_local(&wav, request(40, StartAt::Resume, true))
        .expect("reopen resume");
    let state = wait_for_session(
        session,
        "resumed paused at saved position",
        Duration::from_secs(5),
        |session| {
            let state = session.state();
            state.status == PlaybackStatus::Paused && !state.seeking
        },
    );
    assert!(
        approx(state.position_ms, saved, 400),
        "resumed at {}, saved {saved}",
        state.position_ms
    );
    session.stop().expect("stop resumed");
}

#[test]
fn real_session_ended_file_reopens_from_start() {
    let Some(lib) = require_libmpv() else {
        return;
    };
    let dir = TestDir::new("session-ended");
    let wav = dir.path().join("short.wav");
    write_wav(&wav, 1_200);
    let store = Arc::new(InMemoryProgressStore::new());
    let harness = RealSession::new(&lib, dir.path(), store.clone(), vec![]).expect("start mpv");
    let session = harness.session();
    session
        .open_local(&wav, request(50, StartAt::Beginning, false))
        .expect("open");
    wait_for_session(session, "ended", Duration::from_secs(6), |session| {
        session.state().status == PlaybackStatus::Ended
    });
    let deadline = Instant::now() + Duration::from_secs(3);
    while store
        .samples()
        .get(&50)
        .is_none_or(|sample| !sample.completed)
    {
        assert!(Instant::now() < deadline, "completed progress not saved");
        std::thread::sleep(Duration::from_millis(20));
    }
    session
        .open_local(&wav, request(50, StartAt::Resume, true))
        .expect("reopen resume");
    let state = wait_for_session(
        session,
        "reopened paused from start",
        Duration::from_secs(5),
        |session| {
            let state = session.state();
            state.status == PlaybackStatus::Paused && !state.seeking
        },
    );
    assert!(
        state.position_ms < 600,
        "ended file restarted at {} instead of the beginning",
        state.position_ms
    );
    session.stop().expect("stop");
}

#[test]
fn real_session_reload_restores_subtitles_secondary_and_delays() {
    let Some(lib) = require_libmpv() else {
        return;
    };
    let dir = TestDir::new("session-reload");
    let wav = dir.path().join("reload.wav");
    write_wav(&wav, 1_400);
    let one = dir.path().join("manual1.srt");
    let two = dir.path().join("manual2.srt");
    write_srt(&one);
    write_srt(&two);
    let store = Arc::new(InMemoryProgressStore::new());
    let harness = RealSession::new(&lib, dir.path(), store, vec![]).expect("start mpv");
    let session = harness.session();
    session
        .open_local(&wav, request(60, StartAt::Beginning, false))
        .expect("open");
    wait_for_session(session, "playing", Duration::from_secs(5), |session| {
        session.state().status == PlaybackStatus::Playing
    });
    session
        .add_subtitle(
            SubtitleLocation::LocalPath(one),
            Some("One".into()),
            Some("en".into()),
            false,
        )
        .expect("add one");
    session
        .add_subtitle(
            SubtitleLocation::LocalPath(two),
            Some("Two".into()),
            Some("zh".into()),
            false,
        )
        .expect("add two");
    let state = wait_for_session(
        session,
        "two external subtitles",
        Duration::from_secs(4),
        |session| {
            session
                .state()
                .tracks
                .iter()
                .filter(|track| {
                    track.track_type == velox_player::TrackType::Subtitle && track.is_external
                })
                .count()
                == 2
        },
    );
    let track_id = |title: &str| -> i64 {
        state
            .tracks
            .iter()
            .find(|track| track.title.as_deref() == Some(title))
            .unwrap_or_else(|| panic!("missing track {title}: {:?}", state.tracks))
            .id
    };
    let one_id = track_id("One");
    let two_id = track_id("Two");
    session
        .select_subtitle_track(Some(two_id))
        .expect("select primary");
    session
        .select_secondary_subtitle(Some(one_id))
        .expect("select secondary");
    session.set_audio_delay(120).expect("audio delay");
    session.set_subtitle_delay(250).expect("sub delay");
    wait_for_session(
        session,
        "delays applied",
        Duration::from_secs(2),
        |session| {
            let state = session.state();
            state.audio_delay_ms == 120
                && state.subtitle_delay_ms == 250
                && state.active_subtitle_track_id == Some(two_id)
                && state.secondary_subtitle_track_id == Some(one_id)
        },
    );
    wait_for_session(session, "ended", Duration::from_secs(5), |session| {
        session.state().status == PlaybackStatus::Ended
    });
    session.retry().expect("reload");
    let state = wait_for_session(
        session,
        "reload restored subtitles and selections",
        Duration::from_secs(6),
        |session| {
            let state = session.state();
            let external: Vec<_> = state
                .tracks
                .iter()
                .filter(|track| {
                    track.track_type == velox_player::TrackType::Subtitle && track.is_external
                })
                .collect();
            let primary_ok = state.active_subtitle_track_id.is_some_and(|id| {
                external
                    .iter()
                    .any(|track| track.id == id && track.title.as_deref() == Some("Two"))
            });
            let secondary_ok = state.secondary_subtitle_track_id.is_some_and(|id| {
                external
                    .iter()
                    .any(|track| track.id == id && track.title.as_deref() == Some("One"))
            });
            external.len() == 2
                && primary_ok
                && secondary_ok
                && state.audio_delay_ms == 120
                && state.subtitle_delay_ms == 250
        },
    );
    assert_eq!(state.audio_delay_ms, 120);
    assert_eq!(state.subtitle_delay_ms, 250);
    session.stop().expect("stop");
}

fn build_multitrack_file(ffmpeg: &str, output: &Path, sub_dir: &Path) -> bool {
    let s1 = sub_dir.join("embedded1.srt");
    let s2 = sub_dir.join("embedded2.srt");
    std::fs::write(&s1, "1\n00:00:00,000 --> 00:00:01,200\nFirst track\n\n").unwrap();
    std::fs::write(&s2, "1\n00:00:00,000 --> 00:00:01,200\nSecond track\n\n").unwrap();
    let status = std::process::Command::new(ffmpeg)
        .args([
            "-y",
            "-loglevel",
            "error",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=440:duration=2",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=660:duration=2",
            "-i",
        ])
        .arg(&s1)
        .arg("-i")
        .arg(&s2)
        .args([
            "-map",
            "0:a",
            "-map",
            "1:a",
            "-map",
            "2:s",
            "-map",
            "3:s",
            "-c:a",
            "pcm_s16le",
            "-c:s",
            "srt",
            "-disposition:a:0",
            "default",
            "-disposition:a:1",
            "0",
            "-disposition:s:0",
            "default",
            "-disposition:s:1",
            "0",
        ])
        .arg(output)
        .status();
    status.is_ok_and(|status| status.success()) && output.is_file()
}

#[test]
fn real_session_track_selection_is_not_carried_to_next_file() {
    let Some(lib) = require_libmpv() else {
        return;
    };
    let ffmpeg = std::env::var("VELOX_FFMPEG").unwrap_or_else(|_| "ffmpeg".into());
    if std::process::Command::new(&ffmpeg)
        .arg("-version")
        .output()
        .is_err()
    {
        eprintln!("skipping track-selection test: ffmpeg is not available");
        return;
    }
    let dir = TestDir::new("session-tracks");
    let first = dir.path().join("first.mkv");
    let second = dir.path().join("second.mkv");
    if !build_multitrack_file(&ffmpeg, &first, dir.path())
        || !build_multitrack_file(&ffmpeg, &second, dir.path())
    {
        eprintln!("skipping track-selection test: ffmpeg could not create test files");
        return;
    }
    let store = Arc::new(InMemoryProgressStore::new());
    let harness = RealSession::new(&lib, dir.path(), store, vec![]).expect("start mpv");
    let session = harness.session();
    session
        .open_local(&first, request(70, StartAt::Beginning, false))
        .expect("open first");
    let state = wait_for_session(
        session,
        "first multitrack file",
        Duration::from_secs(6),
        |session| {
            let state = session.state();
            let audio = state
                .tracks
                .iter()
                .filter(|track| track.track_type == velox_player::TrackType::Audio)
                .count();
            let subtitles = state
                .tracks
                .iter()
                .filter(|track| track.track_type == velox_player::TrackType::Subtitle)
                .count();
            state.status == PlaybackStatus::Playing && audio >= 2 && subtitles >= 2
        },
    );
    let audio_ids: Vec<i64> = state
        .tracks
        .iter()
        .filter(|track| track.track_type == velox_player::TrackType::Audio)
        .map(|track| track.id)
        .collect();
    let sub_ids: Vec<i64> = state
        .tracks
        .iter()
        .filter(|track| track.track_type == velox_player::TrackType::Subtitle)
        .map(|track| track.id)
        .collect();
    let chosen_audio = audio_ids[1];
    let chosen_sub = sub_ids[1];
    session
        .select_audio_track(chosen_audio)
        .expect("select audio");
    session
        .select_subtitle_track(Some(chosen_sub))
        .expect("select subtitle");
    wait_for_session(
        session,
        "chosen tracks active",
        Duration::from_secs(3),
        |session| {
            let state = session.state();
            state.active_audio_track_id == Some(chosen_audio)
                && state.active_subtitle_track_id == Some(chosen_sub)
        },
    );
    session
        .open_local(&second, request(71, StartAt::Beginning, false))
        .expect("open second");
    let state = wait_for_session(
        session,
        "second multitrack file",
        Duration::from_secs(6),
        |session| {
            let state = session.state();
            let audio = state
                .tracks
                .iter()
                .filter(|track| track.track_type == velox_player::TrackType::Audio)
                .count();
            let subtitles = state
                .tracks
                .iter()
                .filter(|track| track.track_type == velox_player::TrackType::Subtitle)
                .count();
            state.status == PlaybackStatus::Playing && audio >= 2 && subtitles >= 2
        },
    );
    let second_audio_ids: Vec<i64> = state
        .tracks
        .iter()
        .filter(|track| track.track_type == velox_player::TrackType::Audio)
        .map(|track| track.id)
        .collect();
    let second_sub_ids: Vec<i64> = state
        .tracks
        .iter()
        .filter(|track| track.track_type == velox_player::TrackType::Subtitle)
        .map(|track| track.id)
        .collect();
    assert_eq!(
        state.active_audio_track_id,
        Some(second_audio_ids[0]),
        "selected aid leaked into the next file"
    );
    assert_ne!(
        state.active_subtitle_track_id,
        Some(second_sub_ids[1]),
        "selected sid leaked into the next file"
    );
    session.stop().expect("stop");
}
