//! Integration tests for `PlayerSession` against a real `libmpv` loaded from
//! `VELOX_LIBMPV`. When the environment variable is unset the tests print the
//! reason and skip.

#[path = "real_mpv/adjust.rs"]
mod adjust;
#[path = "real_mpv/bars.rs"]
mod bars;
#[path = "real_mpv/choice.rs"]
mod choice;
#[path = "real_mpv/controls.rs"]
mod controls;
#[path = "real_mpv/edges.rs"]
mod edges;
#[cfg(target_os = "macos")]
#[path = "real_mpv/graphics.rs"]
mod graphics;
#[path = "real_mpv/memory.rs"]
mod memory;
#[path = "real_mpv/open_edges.rs"]
mod open_edges;
#[path = "real_mpv/placement.rs"]
mod placement;
#[path = "real_mpv/scrub.rs"]
mod scrub;
#[path = "support/real_mpv.rs"]
mod support;

use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use support::{require_libmpv, write_wav, EventSink, RealMpvBridge, TestDir};
use tokio_util::sync::CancellationToken;
use velox_player::{
    PlaybackStatus, PlayerConfig, PlayerEvent, PlayerListener, PlayerPlatform, PlayerState,
    PropertyValue, SeekMode,
};
use velox_protocol::source::BoxFuture;
use velox_session::{
    CompanionProvider, InMemoryProgressStore, MediaLocation, MediaResolver, OpenRequest,
    PlayerSession, ProgressStore, QueueItem, QueueMode, ResolvedMedia, SessionError,
    SessionOptions, StartAt, SubtitleLocation,
};

struct NoopListener;

impl PlayerListener for NoopListener {
    fn on_state_changed(&self, _state: &PlayerState) {}

    fn on_position_changed(&self, _position_ms: u64, _buffered_ms: Option<u64>, _open_id: u64) {}
}

fn write_srt(path: &Path) {
    std::fs::write(path, "1\n00:00:00,000 --> 00:00:01,500\nHello Velox\n\n").expect("write srt");
}

fn approx(actual: u64, expected: u64, tolerance: u64) -> bool {
    actual.abs_diff(expected) <= tolerance
}

/// Hands player events to the session and remembers them.
struct SessionSink {
    session: Arc<PlayerSession>,
    events: Arc<Mutex<Vec<PlayerEvent>>>,
    /// Delay before handling `StartFile`, like a busy event thread.
    start_file_delay_ms: Arc<AtomicU64>,
}

impl EventSink for SessionSink {
    fn on_event(&self, event: PlayerEvent) {
        self.events.lock().expect("events").push(event.clone());
        if matches!(event, PlayerEvent::StartFile { .. }) {
            std::thread::sleep(Duration::from_millis(
                self.start_file_delay_ms.load(Ordering::SeqCst),
            ));
        }
        let _ = self.session.on_event(event);
    }

    fn on_property_changed(&self, name: &str, value: PropertyValue) {
        let _ = self.session.on_property_changed(name, value);
    }
}

struct RealSession {
    bridge: Option<Arc<RealMpvBridge>>,
    session: Option<Arc<PlayerSession>>,
    pump: Option<JoinHandle<()>>,
    events: Arc<Mutex<Vec<PlayerEvent>>>,
    start_file_delay_ms: Arc<AtomicU64>,
}

impl RealSession {
    fn new(
        lib: &Path,
        cache_dir: &Path,
        store: Arc<dyn ProgressStore>,
        preferred: Vec<&str>,
    ) -> Result<Self, String> {
        let bridge = Arc::new(RealMpvBridge::new(lib)?);
        Self::with_bridge(bridge, cache_dir, store, preferred)
    }

    fn with_bridge(
        bridge: Arc<RealMpvBridge>,
        cache_dir: &Path,
        store: Arc<dyn ProgressStore>,
        preferred: Vec<&str>,
    ) -> Result<Self, String> {
        let mut config = PlayerConfig::for_platform(PlayerPlatform::Linux);
        config.subtitle.preferred_languages = preferred.into_iter().map(String::from).collect();
        Self::with_config(bridge, cache_dir, store, config)
    }

    fn with_config(
        bridge: Arc<RealMpvBridge>,
        cache_dir: &Path,
        store: Arc<dyn ProgressStore>,
        config: PlayerConfig,
    ) -> Result<Self, String> {
        let mut options = SessionOptions::new(config, cache_dir.join("cache"));
        options.progress_store = store;
        let session = PlayerSession::with_options(bridge.clone(), Arc::new(NoopListener), options)
            .map_err(|error| format!("session: {error}"))?;
        let events = Arc::new(Mutex::new(Vec::new()));
        let start_file_delay_ms = Arc::new(AtomicU64::new(0));
        let pump = bridge.spawn_pump(Arc::new(SessionSink {
            session: session.clone(),
            events: events.clone(),
            start_file_delay_ms: start_file_delay_ms.clone(),
        }));
        Ok(Self {
            bridge: Some(bridge),
            session: Some(session),
            pump: Some(pump),
            events,
            start_file_delay_ms,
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
    session.flush().expect("flush");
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
        let state = session.state();
        state.status == PlaybackStatus::Playing && state.seekable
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
    session.flush().expect("flush");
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
    std::fs::write(dir.path().join("Other.mkv"), b"v").unwrap();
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

struct LocalResolver {
    path: std::path::PathBuf,
    filename: String,
    delay: Duration,
    provider: Option<Arc<dyn CompanionProvider>>,
}

impl MediaResolver for LocalResolver {
    fn resolve<'a>(
        &'a self,
        cancel: CancellationToken,
    ) -> BoxFuture<'a, Result<ResolvedMedia, SessionError>> {
        let path = self.path.clone();
        let filename = self.filename.clone();
        let delay = self.delay;
        let provider = self.provider.clone();
        Box::pin(async move {
            tokio::select! {
                biased;
                _ = cancel.cancelled() => Err(SessionError::Cancelled),
                _ = tokio::time::sleep(delay) => {
                    let mut resolved = ResolvedMedia::new(
                        MediaLocation::LocalPath(path),
                        filename,
                    );
                    resolved.subtitle_provider = provider;
                    Ok(resolved)
                }
            }
        })
    }
}

fn queue_item_for(dir: &Path, key: &str, file_id: u64, filename: &str) -> QueueItem {
    let path = dir.join(filename);
    QueueItem {
        key: key.to_string(),
        title: format!("Title {key}"),
        subtitle: None,
        file_id: Some(file_id),
        resolver: Arc::new(LocalResolver {
            path,
            filename: filename.to_string(),
            delay: Duration::from_millis(1),
            provider: None,
        }),
    }
}

#[test]
fn real_session_async_open_shows_opening_then_plays() {
    let Some(lib) = require_libmpv() else {
        return;
    };
    let dir = TestDir::new("session-async");
    let wav = dir.path().join("async.wav");
    write_wav(&wav, 1_500);
    let store = Arc::new(InMemoryProgressStore::new());
    let harness = RealSession::new(&lib, dir.path(), store, vec![]).expect("start mpv");
    let session = harness.session();
    let resolver = Arc::new(LocalResolver {
        path: wav,
        filename: "async.wav".into(),
        delay: Duration::from_millis(150),
        provider: None,
    });
    session
        .open_with_resolver_async(
            resolver,
            OpenRequest {
                file_id: Some(1),
                title: Some("Async Title".into()),
                start_at: StartAt::Beginning,
                paused: false,
            },
        )
        .expect("start async open");
    let opening = session.state();
    assert_eq!(opening.status, PlaybackStatus::Opening);
    assert_eq!(opening.title.as_deref(), Some("Async Title"));
    let playing = wait_for_session(
        session,
        "async open to play",
        Duration::from_secs(5),
        |session| session.state().status == PlaybackStatus::Playing,
    );
    assert_eq!(playing.title.as_deref(), Some("Async Title"));
    session.stop().expect("stop");
}

#[test]
fn real_session_remote_provider_companion_subtitle_appears() {
    let Some(lib) = require_libmpv() else {
        return;
    };
    let video_dir = TestDir::new("session-remote-video");
    let subs_dir = TestDir::new("session-remote-subs");
    let wav = video_dir.path().join("Movie.wav");
    write_wav(&wav, 1_500);
    write_srt(&subs_dir.path().join("Movie.en.srt"));
    let provider: Arc<dyn CompanionProvider> =
        Arc::new(velox_protocol::LocalFileSystem::new(subs_dir.path()));
    let resolver = Arc::new(LocalResolver {
        path: wav,
        filename: "Movie.wav".into(),
        delay: Duration::from_millis(1),
        provider: Some(provider),
    });
    let store = Arc::new(InMemoryProgressStore::new());
    let harness = RealSession::new(&lib, video_dir.path(), store, vec!["en"]).expect("start mpv");
    let session = harness.session();
    session
        .open_with_resolver(resolver, request(2, StartAt::Beginning, false))
        .expect("open with provider");
    let state = wait_for_session(
        session,
        "remote companion subtitle added",
        Duration::from_secs(6),
        |session| {
            let state = session.state();
            state.status == PlaybackStatus::Playing
                && state.tracks.iter().any(|track| {
                    track.track_type == velox_player::TrackType::Subtitle
                        && track.is_external
                        && track.lang.as_deref() == Some("en")
                })
        },
    );
    assert!(state
        .tracks
        .iter()
        .any(|track| track.track_type == velox_player::TrackType::Subtitle && track.is_external));
    session.stop().expect("stop");
}

#[test]
fn real_session_queue_plays_three_files_in_order() {
    let Some(lib) = require_libmpv() else {
        return;
    };
    let dir = TestDir::new("session-queue");
    for index in 1..=3 {
        let path = dir.path().join(format!("part{index}.wav"));
        write_wav(&path, 700);
    }
    let store = Arc::new(InMemoryProgressStore::new());
    let harness = RealSession::new(&lib, dir.path(), store, vec![]).expect("start mpv");
    let session = harness.session();
    let items = vec![
        queue_item_for(dir.path(), "a", 11, "part1.wav"),
        queue_item_for(dir.path(), "b", 12, "part2.wav"),
        queue_item_for(dir.path(), "c", 13, "part3.wav"),
    ];
    session
        .open_queue(items, 0usize, StartAt::Beginning, false)
        .expect("open queue");
    wait_for_session(
        session,
        "first file playing",
        Duration::from_secs(5),
        |session| {
            let state = session.state();
            state.status == PlaybackStatus::Playing
                && state
                    .current_url
                    .as_deref()
                    .is_some_and(|url| url.ends_with("part1.wav"))
        },
    );
    let state = wait_for_session(
        session,
        "third file playing",
        Duration::from_secs(12),
        |session| {
            let state = session.state();
            state.status == PlaybackStatus::Playing
                && state
                    .current_url
                    .as_deref()
                    .is_some_and(|url| url.ends_with("part3.wav"))
        },
    );
    let queue = state.queue.expect("queue state");
    assert_eq!(queue.current_key.as_deref(), Some("c"));
    assert_eq!(queue.index, Some(2));
    session.stop().expect("stop");
}

#[test]
fn real_session_repeat_one_restarts_same_item() {
    let Some(lib) = require_libmpv() else {
        return;
    };
    let dir = TestDir::new("session-repeat-one");
    let wav = dir.path().join("loop.wav");
    write_wav(&wav, 1_300);
    let store = Arc::new(InMemoryProgressStore::new());
    let harness = RealSession::new(&lib, dir.path(), store, vec![]).expect("start mpv");
    let session = harness.session();
    let item = queue_item_for(dir.path(), "loop", 21, "loop.wav");
    session
        .open_queue(vec![item], 0usize, StartAt::Beginning, false)
        .expect("open queue");
    session
        .set_queue_mode(QueueMode::RepeatOne)
        .expect("repeat one");
    wait_for_session(session, "playing", Duration::from_secs(5), |session| {
        session.state().status == PlaybackStatus::Playing
    });
    wait_for_session(
        session,
        "reached near the end",
        Duration::from_secs(5),
        |session| {
            let state = session.state();
            state.status == PlaybackStatus::Playing && state.position_ms > 800
        },
    );
    let state = wait_for_session(
        session,
        "restarted from beginning",
        Duration::from_secs(5),
        |session| {
            let state = session.state();
            state.status == PlaybackStatus::Playing && state.position_ms < 600
        },
    );
    assert_eq!(state.queue.unwrap().current_key.as_deref(), Some("loop"));
    session.stop().expect("stop");
}

#[test]
fn real_session_video_toggle_keeps_audio_and_position() {
    let Some(lib) = require_libmpv() else {
        return;
    };
    let ffmpeg = std::env::var("VELOX_FFMPEG").unwrap_or_else(|_| "ffmpeg".into());
    if std::process::Command::new(&ffmpeg)
        .arg("-version")
        .output()
        .is_err()
    {
        eprintln!("skipping video toggle test: ffmpeg is not available");
        return;
    }
    let dir = TestDir::new("session-video-toggle");
    let video = dir.path().join("video.mkv");
    let status = std::process::Command::new(&ffmpeg)
        .args([
            "-y",
            "-loglevel",
            "error",
            "-f",
            "lavfi",
            "-i",
            "testsrc=size=160x120:rate=15:duration=3",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=440:duration=3",
            "-shortest",
            "-c:v",
            "libx264",
            "-preset",
            "ultrafast",
            "-pix_fmt",
            "yuv420p",
            "-c:a",
            "pcm_s16le",
        ])
        .arg(&video)
        .status();
    if !status.is_ok_and(|status| status.success()) || !video.is_file() {
        eprintln!("skipping video toggle test: ffmpeg could not create test video");
        return;
    }
    let store = Arc::new(InMemoryProgressStore::new());
    let harness = RealSession::new(&lib, dir.path(), store, vec![]).expect("start mpv");
    let session = harness.session();
    session
        .open_local(&video, request(31, StartAt::Beginning, false))
        .expect("open video");
    let state = wait_for_session(
        session,
        "video playing with selected video track",
        Duration::from_secs(6),
        |session| {
            let state = session.state();
            state.status == PlaybackStatus::Playing
                && state.tracks.iter().any(|track| {
                    track.track_type == velox_player::TrackType::Video && track.is_selected
                })
        },
    );
    let pos_before = state.position_ms;
    let wall = Instant::now();
    session.set_video_enabled(false).expect("disable video");
    let disabled = wait_for_session(
        session,
        "audio keeps playing while video is disabled",
        Duration::from_secs(3),
        |session| {
            let state = session.state();
            !state.video_enabled
                && state.status == PlaybackStatus::Playing
                && session.get_property_string("vid").ok().flatten().as_deref() == Some("no")
        },
    );
    assert!(!disabled.video_enabled);
    std::thread::sleep(Duration::from_millis(500));
    let mid = session.state();
    assert!(
        mid.position_ms > disabled.position_ms,
        "position did not advance while video disabled"
    );
    session.set_video_enabled(true).expect("enable video");
    let enabled = wait_for_session(
        session,
        "video track restored",
        Duration::from_secs(3),
        |session| {
            let state = session.state();
            state.video_enabled
                && state.status == PlaybackStatus::Playing
                && session.get_property_string("vid").ok().flatten().as_deref() != Some("no")
                && state.tracks.iter().any(|track| {
                    track.track_type == velox_player::TrackType::Video && track.is_selected
                })
        },
    );
    let elapsed = wall.elapsed().as_millis() as u64;
    let expected = pos_before + elapsed;
    // A busy machine plays slower than the wall clock, so only going back or
    // running ahead counts.
    assert!(
        enabled.position_ms >= mid.position_ms && enabled.position_ms <= expected + 500,
        "position drifted after re-enable: before={pos_before} elapsed={elapsed} after={}",
        enabled.position_ms
    );
    session.stop().expect("stop");
}

#[test]
fn real_session_pause_at_random_times_during_open_always_ends_paused() {
    let Some(lib) = require_libmpv() else {
        return;
    };
    let dir = TestDir::new("session-random-pause");
    let wav = dir.path().join("tone.wav");
    write_wav(&wav, 2_500);
    let store = Arc::new(InMemoryProgressStore::new());
    let harness = RealSession::new(&lib, dir.path(), store, vec![]).expect("start mpv");
    let session = harness.session();
    let mut rng: u64 = 0x1234_5678_9abc_def0;
    for index in 0..100 {
        rng = rng
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        let delay_us = rng % 25_000;
        session
            .open_local(&wav, request(900 + index, StartAt::Beginning, false))
            .expect("open");
        if delay_us > 0 {
            std::thread::sleep(Duration::from_micros(delay_us));
        }
        session.pause().expect("pause");
        let state = wait_for_session(
            session,
            "pause survives open",
            Duration::from_secs(4),
            |session| {
                let state = session.state();
                state.paused
                    && matches!(
                        state.status,
                        PlaybackStatus::Paused | PlaybackStatus::Playing | PlaybackStatus::Ended
                    )
            },
        );
        assert!(state.paused, "iteration {index}: pause was lost");
        // If it briefly showed Playing, it must settle to Paused.
        let settled = wait_for_session(
            session,
            "settled paused",
            Duration::from_secs(2),
            |session| {
                let state = session.state();
                state.paused && state.status == PlaybackStatus::Paused
            },
        );
        assert!(settled.paused, "iteration {index}: not paused");
    }
    session.stop().expect("stop");
}

fn build_video(ffmpeg: &str, output: &Path, seconds: u32) -> bool {
    let status = std::process::Command::new(ffmpeg)
        .args([
            "-y",
            "-loglevel",
            "error",
            "-f",
            "lavfi",
            "-i",
            &format!("testsrc=size=160x120:rate=15:duration={seconds}"),
            "-f",
            "lavfi",
            "-i",
            &format!("sine=frequency=440:duration={seconds}"),
            "-shortest",
            "-c:v",
            "libx264",
            "-preset",
            "ultrafast",
            "-pix_fmt",
            "yuv420p",
            "-c:a",
            "pcm_s16le",
        ])
        .arg(output)
        .status();
    status.is_ok_and(|status| status.success()) && output.is_file()
}

fn video_track_present(session: &PlayerSession) -> bool {
    session
        .get_property_string("current-tracks/video")
        .ok()
        .flatten()
        .is_some_and(|value| {
            !value.is_empty() && value != "no" && value != "null" && value != "none"
        })
}

#[test]
fn real_session_audio_only_auto_next_followed_by_video_restore_keeps_video_on_third() {
    let Some(lib) = require_libmpv() else {
        return;
    };
    let ffmpeg = std::env::var("VELOX_FFMPEG").unwrap_or_else(|_| "ffmpeg".into());
    if std::process::Command::new(&ffmpeg)
        .arg("-version")
        .output()
        .is_err()
    {
        eprintln!("skipping video restore test: ffmpeg is not available");
        return;
    }
    let dir = TestDir::new("session-video-restore");
    let first = dir.path().join("first.mkv");
    if !build_video(&ffmpeg, &first, 2) {
        eprintln!("skipping video restore test: ffmpeg could not create test video");
        return;
    }
    let second = dir.path().join("second.mkv");
    let third = dir.path().join("third.mkv");
    std::fs::copy(&first, &second).unwrap();
    std::fs::copy(&first, &third).unwrap();
    let store = Arc::new(InMemoryProgressStore::new());
    let harness = RealSession::new(&lib, dir.path(), store, vec![]).expect("start mpv");
    let session = harness.session();
    let items = vec![
        queue_item_for(dir.path(), "a", 31, "first.mkv"),
        queue_item_for(dir.path(), "b", 32, "second.mkv"),
        queue_item_for(dir.path(), "c", 33, "third.mkv"),
    ];
    session
        .open_queue(items, 0usize, StartAt::Beginning, false)
        .expect("open queue");
    wait_for_session(
        session,
        "first video playing",
        Duration::from_secs(6),
        |session| {
            let state = session.state();
            state.status == PlaybackStatus::Playing
                && state
                    .current_url
                    .as_deref()
                    .is_some_and(|url| url.ends_with("first.mkv"))
                && video_track_present(session)
        },
    );
    session.set_video_enabled(false).expect("disable video");
    wait_for_session(
        session,
        "first video disabled",
        Duration::from_secs(3),
        |session| {
            !session.state().video_enabled
                && session.get_property_string("vid").ok().flatten().as_deref() == Some("no")
        },
    );
    // Auto advance to the second file while still audio-only.
    wait_for_session(
        session,
        "second file playing audio only",
        Duration::from_secs(8),
        |session| {
            let state = session.state();
            state.status == PlaybackStatus::Playing
                && state
                    .current_url
                    .as_deref()
                    .is_some_and(|url| url.ends_with("second.mkv"))
        },
    );
    assert_eq!(
        session.get_property_string("vid").ok().flatten().as_deref(),
        Some("no")
    );
    assert!(!video_track_present(session));
    // Return to foreground and restore video on the second file.
    session.set_video_enabled(true).expect("enable video");
    session.on_foreground().expect("foreground");
    wait_for_session(
        session,
        "second file video restored",
        Duration::from_secs(4),
        |session| {
            let state = session.state();
            state.status == PlaybackStatus::Playing
                && state
                    .current_url
                    .as_deref()
                    .is_some_and(|url| url.ends_with("second.mkv"))
                && session.get_property_string("vid").ok().flatten().as_deref() != Some("no")
                && video_track_present(session)
        },
    );
    // Advance to the third file; it must still have video (vid reset-on-next).
    let state = wait_for_session(
        session,
        "third file playing with video",
        Duration::from_secs(8),
        |session| {
            let state = session.state();
            state.status == PlaybackStatus::Playing
                && state
                    .current_url
                    .as_deref()
                    .is_some_and(|url| url.ends_with("third.mkv"))
                && session.get_property_string("vid").ok().flatten().as_deref() != Some("no")
                && video_track_present(session)
        },
    );
    assert!(state.video.width > 0 && state.video.height > 0, "{state:?}");
    session.stop().expect("stop");
}

#[test]
fn real_session_random_next_fifty_times_always_plays_expected_file() {
    let Some(lib) = require_libmpv() else {
        return;
    };
    let dir = TestDir::new("session-random-next");
    for name in ["one.wav", "two.wav", "three.wav"] {
        write_wav(&dir.path().join(name), 3_000);
    }
    let store = Arc::new(InMemoryProgressStore::new());
    let harness = RealSession::new(&lib, dir.path(), store, vec![]).expect("start mpv");
    let session = harness.session();
    let names = ["one.wav", "two.wav", "three.wav"];
    let keys = ["a", "b", "c"];
    let items = vec![
        queue_item_for(dir.path(), keys[0], 41, names[0]),
        queue_item_for(dir.path(), keys[1], 42, names[1]),
        queue_item_for(dir.path(), keys[2], 43, names[2]),
    ];
    session
        .open_queue(items, 0usize, StartAt::Beginning, false)
        .expect("open queue");
    session
        .set_queue_mode(QueueMode::RepeatAll)
        .expect("repeat all");
    wait_for_session(
        session,
        "first file playing",
        Duration::from_secs(5),
        |session| {
            let state = session.state();
            state.status == PlaybackStatus::Playing
                && state
                    .current_url
                    .as_deref()
                    .is_some_and(|url| url.ends_with(names[0]))
        },
    );
    let mut rng: u64 = 0xfeed_face_cafe_beef;
    let mut index = 0usize;
    for _round in 0..50 {
        rng = rng
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        let delay_us = rng % 120_000;
        std::thread::sleep(Duration::from_micros(delay_us));
        session.next().expect("next");
        index = (index + 1) % 3;
        let expected_name = names[index];
        let expected_key = keys[index];
        wait_for_session(
            session,
            "expected next file",
            Duration::from_secs(4),
            |session| {
                let state = session.state();
                state.status == PlaybackStatus::Playing
                    && state
                        .current_url
                        .as_deref()
                        .is_some_and(|url| url.ends_with(expected_name))
                    && state.queue.as_ref().and_then(|q| q.current_key.as_deref())
                        == Some(expected_key)
            },
        );
    }
    session.stop().expect("stop");
}

struct UnavailableResolver;

impl MediaResolver for UnavailableResolver {
    fn resolve<'a>(
        &'a self,
        _cancel: CancellationToken,
    ) -> BoxFuture<'a, Result<ResolvedMedia, SessionError>> {
        Box::pin(async move { Err(SessionError::Io("missing media".into())) })
    }
}

#[cfg(unix)]
struct RealFdResolver {
    path: std::path::PathBuf,
    filename: String,
}

#[cfg(unix)]
impl MediaResolver for RealFdResolver {
    fn resolve<'a>(
        &'a self,
        _cancel: CancellationToken,
    ) -> BoxFuture<'a, Result<ResolvedMedia, SessionError>> {
        let path = self.path.clone();
        let filename = self.filename.clone();
        Box::pin(async move {
            let file =
                std::fs::File::open(&path).map_err(|error| SessionError::Io(error.to_string()))?;
            use std::os::unix::io::OwnedFd;
            let owned: OwnedFd = file.into();
            Ok(ResolvedMedia::new(
                MediaLocation::Fd {
                    fd: owned,
                    filename: Some(filename.clone()),
                },
                filename,
            ))
        })
    }
}

#[cfg(unix)]
fn open_fds_for_path(path: &Path) -> usize {
    use std::os::unix::fs::MetadataExt;
    let Ok(meta) = std::fs::metadata(path) else {
        return 0;
    };
    let (dev, ino) = (meta.dev(), meta.ino());
    std::fs::read_dir("/dev/fd")
        .map(|entries| {
            entries
                .flatten()
                .filter(|entry| {
                    let Some(name) = entry.file_name().to_str().map(str::to_string) else {
                        return false;
                    };
                    if name.parse::<i32>().is_err() {
                        return false;
                    }
                    std::fs::File::open(format!("/dev/fd/{name}"))
                        .and_then(|file| file.metadata())
                        .map(|meta| meta.dev() == dev && meta.ino() == ino)
                        .unwrap_or(false)
                })
                .count()
        })
        .unwrap_or(0)
}

#[test]
fn real_session_old_loading_file_stays_silent_after_rapid_failed_switches() {
    let Some(lib) = require_libmpv() else {
        return;
    };
    let dir = TestDir::new("session-old-loading-fail");
    let old = dir.path().join("old.wav");
    write_wav(&old, 3_000);
    let store = Arc::new(InMemoryProgressStore::new());
    let harness = RealSession::new(&lib, dir.path(), store, vec![]).expect("start mpv");
    let session = harness.session();
    let mut items = vec![queue_item_for(dir.path(), "old", 1, "old.wav")];
    for index in 0..5 {
        items.push(QueueItem {
            key: format!("bad{index}"),
            title: format!("Bad {index}"),
            subtitle: None,
            file_id: Some(index + 2),
            resolver: Arc::new(UnavailableResolver),
        });
    }
    session
        .open_queue(items, 0usize, StartAt::Beginning, false)
        .expect("open queue");
    for _ in 0..5 {
        let _ = session.next();
    }
    wait_for_session(
        session,
        "open error reported",
        Duration::from_secs(3),
        |session| session.state().open_error.is_some(),
    );
    std::thread::sleep(Duration::from_millis(300));
    let time_before = session.get_property_string("time-pos").unwrap_or(None);
    let idle = session.get_property_string("idle-active").unwrap_or(None);
    std::thread::sleep(Duration::from_millis(300));
    let time_after = session.get_property_string("time-pos").unwrap_or(None);
    assert!(
        time_before == time_after,
        "old loading media kept playing after failed switches: {time_before:?} -> {time_after:?} idle={idle:?}"
    );
    assert_ne!(
        idle.as_deref(),
        Some("no"),
        "mpv still has the old file active: idle={idle:?}"
    );
}

#[cfg(unix)]
#[test]
fn real_session_fd_source_rapid_next_does_not_leak_descriptors() {
    let Some(lib) = require_libmpv() else {
        return;
    };
    let dir = TestDir::new("session-fd-rapid");
    let first = dir.path().join("first.wav");
    let second = dir.path().join("second.wav");
    write_wav(&first, 1_500);
    write_wav(&second, 1_500);
    let store = Arc::new(InMemoryProgressStore::new());
    let harness = RealSession::new(&lib, dir.path(), store, vec![]).expect("start mpv");
    let session = harness.session();
    let items = vec![
        QueueItem {
            key: "a".into(),
            title: "A".into(),
            subtitle: None,
            file_id: Some(1),
            resolver: Arc::new(RealFdResolver {
                path: first.clone(),
                filename: "first.wav".into(),
            }),
        },
        QueueItem {
            key: "b".into(),
            title: "B".into(),
            subtitle: None,
            file_id: Some(2),
            resolver: Arc::new(RealFdResolver {
                path: second.clone(),
                filename: "second.wav".into(),
            }),
        },
    ];
    session
        .open_queue(items, 0usize, StartAt::Beginning, false)
        .expect("open queue");
    session
        .set_queue_mode(QueueMode::RepeatAll)
        .expect("repeat all");
    let mut rng: u64 = 0x51ee_d123_4567_89ab;
    for _ in 0..200 {
        rng = rng
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        let delay_us = rng % 50_000;
        if delay_us > 0 {
            std::thread::sleep(Duration::from_micros(delay_us));
        }
        session.next().expect("next");
    }
    session.stop().expect("stop");
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        let first_fds = open_fds_for_path(&first);
        let second_fds = open_fds_for_path(&second);
        if first_fds == 0 && second_fds == 0 {
            break;
        }
        if Instant::now() >= deadline {
            panic!("descriptor leak after rapid fd next: first={first_fds} second={second_fds}");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Serves the first bytes of a file. Reads past them wait until the test cuts
/// the source, then fail like an expired login.
struct BreakingSource {
    data: bytes::Bytes,
    fail_from: u64,
    cut: Arc<AtomicBool>,
    content_type: &'static str,
}

impl velox_protocol::MediaSource for BreakingSource {
    fn max_parallel_reads(&self) -> usize {
        8
    }

    fn is_unreachable(&self) -> bool {
        false
    }

    fn network_changed(&self) {}

    fn reconnects(&self) -> (u64, std::time::Duration) {
        (0, std::time::Duration::ZERO)
    }

    fn silence_limit(&self) -> Option<std::time::Duration> {
        None
    }

    fn parallel_link(&self) -> Option<std::sync::Arc<velox_protocol::LinkState>> {
        None
    }

    fn content_length(&self) -> u64 {
        self.data.len() as u64
    }

    fn content_type(&self) -> &str {
        self.content_type
    }

    fn read_at(
        &self,
        offset: u64,
        len: usize,
    ) -> BoxFuture<'_, Result<bytes::Bytes, velox_protocol::ProtocolError>> {
        Box::pin(async move {
            if offset >= self.fail_from {
                while !self.cut.load(Ordering::SeqCst) {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
                return Err(velox_protocol::ProtocolError::Unauthorized);
            }
            let end = (offset + len as u64).min(self.fail_from) as usize;
            Ok(self.data.slice(offset as usize..end))
        })
    }
}

#[test]
fn real_session_retry_after_a_failed_open_keeps_the_start_position() {
    let Some(lib) = require_libmpv() else {
        return;
    };
    let dir = TestDir::new("session-retry");
    let wav = dir.path().join("late.wav");
    let store = Arc::new(InMemoryProgressStore::new());
    let harness = RealSession::new(&lib, dir.path(), store, vec![]).expect("start mpv");
    let session = harness.session();
    session
        .open_local(&wav, request(50, StartAt::Position(6_000), true))
        .expect("open a file that is not there yet");
    let failed = wait_for_session(session, "error", Duration::from_secs(5), |session| {
        session.state().status == PlaybackStatus::Error
    });
    assert_eq!((failed.position_ms, failed.duration_ms), (6_000, None));

    write_wav(&wav, 20_000);
    session.retry().expect("retry");
    wait_for_session(session, "retried", Duration::from_secs(5), |session| {
        let state = session.state();
        state.status == PlaybackStatus::Paused && state.duration_ms.is_some() && !state.seeking
    });
    // Asked of the player itself: the state alone would show the target.
    wait_for_session(
        session,
        "the player at the start position",
        Duration::from_secs(3),
        |session| {
            session
                .get_property_string("time-pos")
                .ok()
                .flatten()
                .and_then(|seconds| seconds.parse::<f64>().ok())
                .is_some_and(|seconds| (seconds - 6.0).abs() < 0.5)
        },
    );
    assert!(approx(session.state().position_ms, 6_000, 500));
}

#[test]
fn real_session_a_source_cut_mid_stream_is_not_finished() {
    let Some(lib) = require_libmpv() else {
        return;
    };
    let dir = TestDir::new("session-cut");
    let wav = dir.path().join("long.wav");
    write_wav(&wav, 300_000);
    let store = Arc::new(InMemoryProgressStore::new());
    let harness = RealSession::new(&lib, dir.path(), store.clone(), vec![]).expect("start mpv");
    let session = harness.session();
    let cut = Arc::new(AtomicBool::new(false));
    let source = BreakingSource {
        data: bytes::Bytes::from(std::fs::read(&wav).expect("read wav")),
        // Two of the proxy's 1 MiB chunks, about 131 of the 300 seconds.
        fail_from: 2 * 1024 * 1024,
        cut: cut.clone(),
        content_type: "audio/wav",
    };
    session
        .open_source(
            Arc::new(source),
            "long.wav",
            request(51, StartAt::Beginning, false),
        )
        .expect("open source");
    wait_for_session(session, "playing", Duration::from_secs(5), |session| {
        let state = session.state();
        state.status == PlaybackStatus::Playing && state.duration_ms.is_some()
    });
    session.seek_to(100_000, SeekMode::Exact).expect("seek");
    wait_for_session(session, "seek", Duration::from_secs(5), |session| {
        let state = session.state();
        !state.seeking && state.position_ms >= 99_000
    });
    cut.store(true, Ordering::SeqCst);
    session.set_speed(4.0).expect("speed");
    let state = wait_for_session(
        session,
        "end of what arrived",
        Duration::from_secs(20),
        |session| {
            matches!(
                session.state().status,
                PlaybackStatus::Ended | PlaybackStatus::Error
            )
        },
    );
    assert_eq!(state.status, PlaybackStatus::Error, "{state:?}");
    assert!(approx(state.duration_ms.expect("duration"), 300_000, 500));
    session.flush().expect("flush");
    let sample = store.samples().get(&51).cloned().expect("progress saved");
    assert!(!sample.completed, "{sample:?}");
    assert!(
        (99_000..140_000).contains(&sample.position_ms),
        "{sample:?}"
    );
}

#[cfg(unix)]
#[test]
fn real_session_fence_decides_whether_a_replaced_entry_started() {
    use std::os::unix::fs::MetadataExt;
    use std::os::unix::io::IntoRawFd;

    const ROUNDS: usize = 20;
    const BURST: usize = 4;
    let Some(lib) = require_libmpv() else {
        return;
    };
    let dir = TestDir::new("session-fence");
    let wav = dir.path().join("media.wav");
    let other = dir.path().join("unrelated.bin");
    write_wav(&wav, 10_000);
    std::fs::write(&other, b"unrelated").expect("write");
    let inode = std::fs::metadata(&other).expect("metadata").ino();
    let store = Arc::new(InMemoryProgressStore::new());
    let harness = RealSession::new(&lib, dir.path(), store, vec![]).expect("start mpv");
    let session = harness.session();
    // Each takes the lowest free descriptor number, so one that is closed twice
    // closes one of these.
    let mut unrelated = Vec::new();
    for round in 0..ROUNDS {
        for index in 0..BURST {
            let fd = std::fs::File::open(&wav).expect("open").into_raw_fd();
            let file_id = (round * BURST + index) as u64;
            session
                .open_fd(fd, request(file_id, StartAt::Beginning, true))
                .expect("open fd");
            unrelated.push(std::fs::File::open(&other).expect("open unrelated"));
        }
        wait_for_session(session, "last of the burst", Duration::from_secs(5), |s| {
            s.state().status == PlaybackStatus::Paused
        });
    }
    session.stop().expect("stop");
    let deadline = Instant::now() + Duration::from_secs(5);
    while open_fds_for_path(&wav) != 0 {
        assert!(
            Instant::now() < deadline,
            "{} descriptors were never closed",
            open_fds_for_path(&wav)
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    for file in &unrelated {
        assert_eq!(
            file.metadata().expect("an unrelated file was closed").ino(),
            inode
        );
    }
    let started = harness
        .events
        .lock()
        .expect("events")
        .iter()
        .filter(|event| matches!(event, PlayerEvent::StartFile { .. }))
        .count();
    println!("{started} of {} loads started", ROUNDS * BURST);
    // Both cases have to have happened for the checks above to mean anything.
    assert!((ROUNDS..ROUNDS * BURST).contains(&started), "{started}");
}
