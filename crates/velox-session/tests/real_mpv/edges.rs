//! Edges of the session against the real player: short files, the end, odd
//! arguments, idle cost, and churn.

use super::support::{require_libmpv, write_wav, EventSink, RealMpvBridge, TestDir};
use std::path::Path;
use std::process::Command as Shell;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use velox_player::{
    AfterPlayback, MpvBridge, PlaybackStatus, PlayerConfig, PlayerEvent, PlayerListener,
    PlayerPlatform, PlayerState, PropertyFormat, PropertyValue, SeekMode, SleepTimer,
};
use velox_session::{
    InMemoryProgressStore, OpenRequest, PlayerSession, ProgressStore, QueueMode, SessionOptions,
    StartAt,
};

struct Counting {
    inner: Arc<RealMpvBridge>,
    calls: AtomicUsize,
    seeks: AtomicUsize,
}

macro_rules! forward {
    ($($name:ident($($arg:ident: $ty:ty),*) -> $ret:ty;)*) => {
        impl MpvBridge for Counting {
            fn command(&self, args: &[String]) -> Result<(), String> {
                self.calls.fetch_add(1, Ordering::SeqCst);
                if args.first().is_some_and(|a| a == "seek") {
                    self.seeks.fetch_add(1, Ordering::SeqCst);
                }
                self.inner.command(args)
            }
            $(fn $name(&self, $($arg: $ty),*) -> $ret {
                self.calls.fetch_add(1, Ordering::SeqCst);
                self.inner.$name($($arg),*)
            })*
        }
    };
}

forward! {
    set_option(name: &str, value: &str) -> Result<(), String>;
    set_property_string(name: &str, value: &str) -> Result<(), String>;
    set_property_bool(name: &str, value: bool) -> Result<(), String>;
    set_property_double(name: &str, value: f64) -> Result<(), String>;
    initialize() -> Result<(), String>;
    observe_property(name: &str, format: PropertyFormat) -> Result<(), String>;
    load_file(args: &[String]) -> Result<i64, String>;
    get_property_string(name: &str) -> Result<Option<String>, String>;
}

#[derive(Default)]
struct Listener {
    calls: AtomicUsize,
}

impl PlayerListener for Listener {
    fn on_state_changed(&self, _state: &PlayerState) {
        self.calls.fetch_add(1, Ordering::SeqCst);
    }
    fn on_position_changed(&self, _p: u64, _b: Option<u64>, _o: u64) {
        self.calls.fetch_add(1, Ordering::SeqCst);
    }
}

struct Sink(Arc<PlayerSession>);

impl EventSink for Sink {
    fn on_event(&self, event: PlayerEvent) {
        let _ = self.0.on_event(event);
    }
    fn on_property_changed(&self, name: &str, value: PropertyValue) {
        let _ = self.0.on_property_changed(name, value);
    }
}

struct Real {
    session: Arc<PlayerSession>,
    mpv: Arc<RealMpvBridge>,
    bridge: Arc<Counting>,
    listener: Arc<Listener>,
    store: Arc<InMemoryProgressStore>,
    pump: Option<JoinHandle<()>>,
}

impl Real {
    fn new(lib: &Path, dir: &Path) -> Self {
        let mpv = Arc::new(RealMpvBridge::new(lib).expect("mpv"));
        let bridge = Arc::new(Counting {
            inner: mpv.clone(),
            calls: AtomicUsize::new(0),
            seeks: AtomicUsize::new(0),
        });
        let listener = Arc::new(Listener::default());
        let store = Arc::new(InMemoryProgressStore::default());
        let config = PlayerConfig::for_platform(PlayerPlatform::Linux);
        let mut options = SessionOptions::new(config, dir.join("cache"));
        options.progress_store = store.clone();
        let session = PlayerSession::with_options(bridge.clone(), listener.clone(), options)
            .expect("session");
        let pump = mpv.spawn_pump(Arc::new(Sink(session.clone())));
        Real {
            session,
            mpv,
            bridge,
            listener,
            store,
            pump: Some(pump),
        }
    }

    fn open(&self, path: &Path, file: u64, start_at: StartAt, paused: bool) {
        self.session
            .open_local(
                path,
                OpenRequest {
                    file_id: Some(file),
                    title: None,
                    start_at,
                    paused,
                },
            )
            .expect("open");
    }

    fn wait(&self, what: &str, ok: impl Fn(&PlayerState) -> bool) -> Result<PlayerState, String> {
        let start = Instant::now();
        loop {
            let state = self.session.state();
            if ok(&state) {
                return Ok(state);
            }
            if start.elapsed() > Duration::from_secs(15) {
                return Err(format!(
                    "{what}: status={:?} pos={} dur={:?} seeking={} error={:?}",
                    state.status,
                    state.position_ms,
                    state.duration_ms,
                    state.seeking,
                    state.error.map(|e| e.message)
                ));
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn ready(&self) -> PlayerState {
        self.wait("ready", |s| {
            s.seekable && s.duration_ms.is_some() && !s.seeking
        })
        .unwrap()
    }
}

impl Drop for Real {
    fn drop(&mut self) {
        let _ = self.session.close();
        self.mpv.quit();
        if let Some(pump) = self.pump.take() {
            let _ = pump.join();
        }
    }
}

fn wav(dir: &TestDir, name: &str, ms: u32) -> std::path::PathBuf {
    let path = dir.path().join(name);
    write_wav(&path, ms);
    path
}

#[test]
fn real_seek_while_paused_is_saved() {
    let Some(lib) = require_libmpv() else { return };
    let dir = TestDir::new("edges-paused-seek");
    let file = wav(&dir, "long.wav", 120_000);
    let real = Real::new(&lib, dir.path());
    real.open(&file, 7, StartAt::Beginning, true);
    real.ready();
    std::thread::sleep(Duration::from_millis(500));
    real.session.seek_to(60_000, SeekMode::Exact).unwrap();
    real.wait("seek done", |s| !s.seeking && s.position_ms >= 59_000)
        .unwrap();
    std::thread::sleep(Duration::from_secs(12));
    let before = real.store.resume_position(7);
    // Control: the store works and the position is known once something leaves.
    real.session.on_background().unwrap();
    real.session.flush().unwrap();
    println!(
        "stored before background: {before:?}, after: {:?}",
        real.store.resume_position(7)
    );
    assert_eq!(
        before,
        Some(60_000),
        "12 s after dragging to 60 s while paused the store still has no new position"
    );
}

#[test]
fn real_very_short_files_end_cleanly() {
    let Some(lib) = require_libmpv() else { return };
    let dir = TestDir::new("edges-short");
    let real = Real::new(&lib, dir.path());
    let mut failures = Vec::new();
    let mut file = 100;
    for ms in [20u32, 100, 300, 900, 1_100] {
        let path = wav(&dir, &format!("s{ms}.wav"), ms);
        for pass in 0..6 {
            file += 1;
            let paused = pass % 2 == 1;
            // An unfinished record that only a "completed" save removes.
            real.store
                .save(&velox_session::progress::ProgressSample {
                    file_id: file,
                    position_ms: 1,
                    duration_ms: Some(10),
                    completed: false,
                    urgent: false,
                })
                .unwrap();
            assert_eq!(real.store.resume_position(file), Some(1));
            real.open(&path, file, StartAt::Beginning, paused);
            if paused {
                let _ = real.wait("loaded", |s| s.duration_ms.is_some());
                real.session.play().unwrap();
            }
            match real.wait("end", |s| {
                matches!(s.status, PlaybackStatus::Ended | PlaybackStatus::Error)
            }) {
                Ok(s) if s.status == PlaybackStatus::Ended => {
                    real.session.flush().unwrap();
                    if real.store.resume_position(file).is_some() {
                        failures.push(format!("{ms}ms paused={paused}: not completed"));
                    }
                }
                Ok(s) => failures.push(format!("{ms}ms paused={paused}: {:?}", s.error)),
                Err(e) => failures.push(format!("{ms}ms paused={paused}: {e}")),
            }
            real.session.stop().unwrap();
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
}

#[test]
fn real_end_pause_drag_back_and_sleep() {
    let Some(lib) = require_libmpv() else { return };
    let dir = TestDir::new("edges-end");
    let file = wav(&dir, "e.wav", 8_000);
    let real = Real::new(&lib, dir.path());
    real.open(&file, 1, StartAt::Beginning, true);
    real.ready();
    // Paused near, not at, the end stays paused.
    real.session.seek_to(7_500, SeekMode::Exact).unwrap();
    std::thread::sleep(Duration::from_secs(2));
    assert_eq!(real.session.state().status, PlaybackStatus::Paused);
    // Play through, then drag back and continue.
    real.session.play().unwrap();
    real.wait("end", |s| s.status == PlaybackStatus::Ended)
        .unwrap();
    for i in 0..5 {
        real.session.seek_to(5_000, SeekMode::Exact).unwrap();
        real.wait("plays on after drag back", |s| {
            s.status == PlaybackStatus::Playing && !s.seeking && s.position_ms > 5_500
        })
        .unwrap_or_else(|e| panic!("pass {i}: {e}"));
        // Drag away while the end is being rechecked.
        real.session.seek_to(7_900, SeekMode::Exact).unwrap();
        std::thread::sleep(Duration::from_millis(50 * i));
        real.session.seek_to(1_000, SeekMode::Exact).unwrap();
        std::thread::sleep(Duration::from_millis(600));
        let s = real.session.state();
        assert_eq!(s.status, PlaybackStatus::Playing, "pass {i} {s:?}");
        real.session.seek_to(8_000, SeekMode::Exact).unwrap();
        real.wait("end again", |s| s.status == PlaybackStatus::Ended)
            .unwrap();
    }
}

#[test]
fn real_resume_beyond_the_real_length() {
    let Some(lib) = require_libmpv() else { return };
    let dir = TestDir::new("edges-resume");
    let file = wav(&dir, "r.wav", 100_000);
    let real = Real::new(&lib, dir.path());
    let mut failures = Vec::new();
    for (i, at) in [99_999u64, 100_000, 100_001, 5_000_000]
        .into_iter()
        .enumerate()
    {
        real.open(&file, i as u64, StartAt::Position(at), false);
        match real.wait("settle", |s| {
            matches!(s.status, PlaybackStatus::Ended | PlaybackStatus::Error)
        }) {
            Ok(s) if s.status == PlaybackStatus::Ended => {}
            Ok(s) => failures.push(format!("start {at}: {:?}", s.error)),
            Err(e) => failures.push(format!("start {at}: {e}")),
        }
        real.session.stop().unwrap();
    }
    assert!(failures.is_empty(), "{failures:#?}");
}

#[test]
fn real_absurd_arguments_keep_the_session_alive() {
    let Some(lib) = require_libmpv() else { return };
    let dir = TestDir::new("edges-args");
    let file = wav(&dir, "a.wav", 60_000);
    let real = Real::new(&lib, dir.path());
    real.open(&file, 1, StartAt::Beginning, false);
    real.ready();
    let s = &real.session;
    let _ = s.seek_to(u64::MAX, SeekMode::Exact);
    let _ = s.seek_relative(i64::MIN, SeekMode::Exact);
    let _ = s.seek_relative(i64::MAX, SeekMode::Fast);
    let _ = s.seek_to_chapter(u32::MAX);
    let _ = s.set_speed(1e308);
    let _ = s.set_speed(f64::NAN);
    let _ = s.set_volume(-1e308);
    let _ = s.set_volume(f64::INFINITY);
    let _ = s.set_audio_delay(i64::MAX);
    let _ = s.set_subtitle_delay(i64::MIN);
    let _ = s.select_audio_track(-5);
    let _ = s.select_subtitle_track(Some(i64::MAX));
    let _ = s.select_secondary_subtitle(Some(-1));
    let _ = s.move_item("nope", usize::MAX);
    let _ = s.jump("");
    let _ = s.set_sleep_timer(SleepTimer::Minutes(u32::MAX));
    let _ = s.set_sleep_timer(SleepTimer::Off);
    let _ = s.set_volume(50.0);
    let _ = s.set_speed(1.0);
    real.open(&file, 2, StartAt::Beginning, false);
    let state = real
        .wait("plays after absurd calls", |s| {
            s.status == PlaybackStatus::Playing && s.position_ms > 500
        })
        .unwrap();
    assert_eq!(state.volume, 50.0);
}

fn ps(field: &str) -> String {
    let out = Shell::new("ps")
        .args(["-o", field, "-p", &std::process::id().to_string()])
        .output()
        .expect("ps");
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .last()
        .unwrap_or_default()
        .trim()
        .to_string()
}

/// Run alone: counts calls into mpv and listener calls while nothing changes.
#[test]
#[ignore]
fn real_idle_wakeups() {
    let Some(lib) = require_libmpv() else { return };
    let dir = TestDir::new("edges-idle");
    let file = wav(&dir, "i.wav", 400_000);
    let short = wav(&dir, "tiny.wav", 300);
    let real = Real::new(&lib, dir.path());
    let measure = |label: &str| {
        std::thread::sleep(Duration::from_secs(2));
        let (calls, heard, cpu) = (
            real.bridge.calls.load(Ordering::SeqCst),
            real.listener.calls.load(Ordering::SeqCst),
            ps("time="),
        );
        std::thread::sleep(Duration::from_secs(10));
        println!(
            "{label}: mpv calls {} listener calls {} in 10 s, process cpu {cpu} -> {}",
            real.bridge.calls.load(Ordering::SeqCst) - calls,
            real.listener.calls.load(Ordering::SeqCst) - heard,
            ps("time=")
        );
    };
    measure("idle");
    real.open(&file, 1, StartAt::Beginning, false);
    real.ready();
    measure("playing");
    real.session.pause().unwrap();
    measure("paused");
    real.session
        .set_after_playback(AfterPlayback::Next)
        .unwrap();
    real.session.set_queue_mode(QueueMode::RepeatOne).unwrap();
    real.open(&short, 2, StartAt::Beginning, false);
    measure("300 ms file, repeat one");
}

/// Run alone: threads, descriptors, and memory over 600 open/stop cycles.
#[test]
#[ignore]
fn real_open_stop_churn_does_not_grow() {
    use std::os::unix::io::IntoRawFd;
    let Some(lib) = require_libmpv() else { return };
    let dir = TestDir::new("edges-churn");
    let file = wav(&dir, "c.wav", 5_000);
    let real = Real::new(&lib, dir.path());
    let count = || {
        let fds = std::fs::read_dir("/dev/fd").unwrap().count();
        let threads = Shell::new("ps")
            .args(["-M", "-p", &std::process::id().to_string()])
            .output()
            .unwrap();
        (
            fds,
            String::from_utf8_lossy(&threads.stdout).lines().count() - 1,
            ps("rss=").parse::<u64>().unwrap_or(0),
        )
    };
    let pass = |n: u64| {
        for i in 0..n {
            let request = OpenRequest {
                file_id: Some(i),
                title: None,
                start_at: StartAt::Beginning,
                paused: false,
            };
            if i % 2 == 0 {
                let fd = std::fs::File::open(&file).unwrap().into_raw_fd();
                real.session.open_fd(fd, request).unwrap();
            } else {
                real.session.open_local(&file, request).unwrap();
            }
            // Vary how far the open gets before it is replaced.
            std::thread::sleep(Duration::from_micros((i * 997) % 20_000));
            if i % 5 == 0 {
                real.session.stop().unwrap();
            }
        }
        real.session.stop().unwrap();
        std::thread::sleep(Duration::from_secs(3));
    };
    pass(200);
    let first = count();
    pass(200);
    let second = count();
    pass(200);
    let third = count();
    println!("(fds, threads, rss KiB) after 200/400/600: {first:?} {second:?} {third:?}");
    assert!(third.0 <= first.0 + 3, "descriptors grow");
    assert!(third.1 <= first.1 + 3, "threads grow");
}

/// Repeat one must replay a short file at the speed it plays, not spin.
#[test]
fn real_repeat_one_short_file_does_not_spin() {
    let Some(lib) = require_libmpv() else { return };
    let dir = TestDir::new("edges-spin");
    let mut report = Vec::new();
    let mut spinning = false;
    for ms in [100u32, 300, 900, 1_500, 4_000] {
        let file = wav(&dir, &format!("r{ms}.wav"), ms);
        let real = Real::new(&lib, dir.path());
        real.session.set_queue_mode(QueueMode::RepeatOne).unwrap();
        real.open(&file, 1, StartAt::Beginning, false);
        std::thread::sleep(Duration::from_secs(2));
        let before = real.bridge.seeks.load(Ordering::SeqCst);
        std::thread::sleep(Duration::from_secs(8));
        let seeks = real.bridge.seeks.load(Ordering::SeqCst) - before;
        let expected = 8_000 / ms as usize + 1;
        report.push(format!(
            "{ms} ms file: {seeks} restarts in 8 s (at most {expected})"
        ));
        spinning |= seeks > expected * 3;
    }
    println!("{report:#?}");
    assert!(!spinning, "{report:#?}");
}

mod stress {
    use super::*;
    use std::os::unix::fs::MetadataExt;
    use std::os::unix::io::{AsRawFd, OwnedFd};
    use std::sync::atomic::AtomicBool;
    use velox_protocol::source::{BoxFuture, MediaSource};
    use velox_session::{
        MediaLocation, MediaResolver, ResolvedMedia, SessionError, SubtitleLocation,
    };

    struct Memory {
        data: Vec<u8>,
        broken: AtomicBool,
    }

    impl MediaSource for Memory {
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
            "audio/wav"
        }
        fn read_at(
            &self,
            offset: u64,
            len: usize,
        ) -> BoxFuture<'_, Result<bytes::Bytes, velox_protocol::ProtocolError>> {
            Box::pin(async move {
                if self.broken.load(Ordering::SeqCst) {
                    return Err(velox_protocol::ProtocolError::Unauthorized);
                }
                // Slow enough that the player has not buffered the whole file.
                tokio::time::sleep(Duration::from_millis(20)).await;
                let from = (offset as usize).min(self.data.len());
                let to = (from + len.min(32 * 1024)).min(self.data.len());
                Ok(bytes::Bytes::copy_from_slice(&self.data[from..to]))
            })
        }
    }

    /// Section 1 and the task's "retry keeps position, pause, subtitle,
    /// delays, and speed", through the real proxy and player.
    #[test]
    fn real_retry_after_a_broken_source_keeps_settings() {
        let Some(lib) = require_libmpv() else { return };
        let dir = TestDir::new("edges-retry");
        let path = wav(&dir, "m.wav", 400_000);
        let srt = dir.path().join("x.srt");
        std::fs::write(&srt, "1\n00:00:00,000 --> 00:06:00,000\nhi\n\n").unwrap();
        let source = Arc::new(Memory {
            data: std::fs::read(&path).unwrap(),
            broken: AtomicBool::new(false),
        });
        let real = Real::new(&lib, dir.path());
        let s = &real.session;
        let open_id = s
            .open_source(
                source.clone(),
                "m.wav",
                OpenRequest {
                    file_id: Some(9),
                    title: None,
                    start_at: StartAt::Beginning,
                    paused: false,
                },
            )
            .unwrap();
        real.ready();
        s.add_subtitle(SubtitleLocation::LocalPath(srt), None, None, true)
            .unwrap();
        s.set_speed(1.5).unwrap();
        s.set_audio_delay(250).unwrap();
        s.set_subtitle_delay(-500).unwrap();
        source.broken.store(true, Ordering::SeqCst);
        s.seek_to(300_000, SeekMode::Exact).unwrap();
        let failed = real
            .wait("fails", |st| st.status == PlaybackStatus::Error)
            .unwrap();
        println!("failed at {} paused={}", failed.position_ms, failed.paused);
        source.broken.store(false, Ordering::SeqCst);
        s.retry().unwrap();
        s.retry().unwrap();
        let state = real
            .wait("plays again", |st| {
                st.status == PlaybackStatus::Playing
                    && !st.seeking
                    && st.active_subtitle_track_id.is_some()
            })
            .unwrap();
        assert_eq!(state.open_id, open_id);
        assert_eq!(state.speed, 1.5);
        assert_eq!(state.audio_delay_ms, 250);
        assert_eq!(state.subtitle_delay_ms, -500);
        let externals = state
            .tracks
            .iter()
            .filter(|t| t.external_filename.is_some())
            .count();
        assert_eq!(externals, 1, "{:?}", state.tracks);
        assert_eq!(
            real.mpv.get_property_string("sub-delay").unwrap().unwrap(),
            "-0.500000"
        );
        // The error shows what was watched; retry goes where the user asked.
        assert!(
            failed.position_ms < 3_000,
            "failed at {}",
            failed.position_ms
        );
        assert!(
            state.position_ms.abs_diff(300_000) < 3_000,
            "failed at {} resumed at {}",
            failed.position_ms,
            state.position_ms
        );
    }

    struct Flaky {
        file: std::path::PathBuf,
        delay_ms: u64,
        mode: u64,
    }

    impl MediaResolver for Flaky {
        fn resolve<'a>(
            &'a self,
            cancel: tokio_util::sync::CancellationToken,
        ) -> BoxFuture<'a, Result<ResolvedMedia, SessionError>> {
            Box::pin(async move {
                if self.mode == 3 {
                    // Ignores cancellation and never returns.
                    std::future::pending::<()>().await;
                }
                tokio::select! {
                    _ = cancel.cancelled() => return Err(SessionError::Cancelled),
                    _ = tokio::time::sleep(Duration::from_millis(self.delay_ms)) => {}
                }
                if self.mode == 1 {
                    return Err(SessionError::InvalidState("flaky".into()));
                }
                let fd: OwnedFd = std::fs::File::open(&self.file).unwrap().into();
                Ok(ResolvedMedia::new(
                    MediaLocation::Fd { fd, filename: None },
                    "f.wav",
                ))
            })
        }
    }

    fn descriptors_of(path: &std::path::Path) -> usize {
        let meta = std::fs::metadata(path).unwrap();
        let mut found = 0;
        for raw in 0..1024 {
            let mut probe: std::mem::ManuallyDrop<std::fs::File> = unsafe {
                std::mem::ManuallyDrop::new(std::os::unix::io::FromRawFd::from_raw_fd(raw))
            };
            if probe
                .metadata()
                .is_ok_and(|m| m.dev() == meta.dev() && m.ino() == meta.ino())
            {
                found += 1;
            }
            let _ = probe.as_raw_fd();
            let _ = &mut probe;
        }
        found
    }

    /// Run alone: random operations crossed with slow, failing, and hanging
    /// resolvers; descriptors, volume, and close must come out right.
    #[test]
    #[ignore]
    fn real_random_operations() {
        let Some(lib) = require_libmpv() else { return };
        let dir = TestDir::new("edges-random");
        let file = wav(&dir, "f.wav", 3_000);
        let mut seed = 12345u64;
        let mut next = |n: u64| {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
            (seed >> 33) % n
        };
        for pass in 0..6 {
            let real = Real::new(&lib, dir.path());
            let s = real.session.clone();
            let mut volume = 100.0;
            for _ in 0..600 {
                match next(20) {
                    0..=3 => {
                        let resolver = Arc::new(Flaky {
                            file: file.clone(),
                            delay_ms: next(30),
                            mode: if next(20) == 0 { 3 } else { next(3) },
                        });
                        let request = OpenRequest {
                            file_id: Some(1),
                            title: None,
                            start_at: StartAt::Beginning,
                            paused: next(3) == 0,
                        };
                        s.open_with_resolver(resolver, request).unwrap();
                    }
                    4 => s.stop().unwrap(),
                    5 => s.retry().unwrap(),
                    6 => s.set_video_enabled(next(2) == 0).unwrap(),
                    7 => s.on_background().unwrap(),
                    8 => s.on_foreground().unwrap(),
                    9 => s.on_network_changed(),
                    10 => {
                        let _ = s.seek_to(next(3_500), SeekMode::Exact);
                    }
                    11 => s.play().unwrap(),
                    12 => s.pause().unwrap(),
                    13 => {
                        volume = next(100) as f64;
                        s.set_volume(volume).unwrap();
                    }
                    14 => s
                        .set_sleep_timer(if next(2) == 0 {
                            SleepTimer::EndOfItem
                        } else {
                            SleepTimer::Off
                        })
                        .unwrap(),
                    15 => s
                        .set_queue_mode(if next(2) == 0 {
                            QueueMode::RepeatOne
                        } else {
                            QueueMode::Sequential
                        })
                        .unwrap(),
                    _ => std::thread::sleep(Duration::from_millis(next(40))),
                }
            }
            s.set_sleep_timer(SleepTimer::Off).unwrap();
            s.set_queue_mode(QueueMode::Sequential).unwrap();
            real.open(&file, 2, StartAt::Beginning, false);
            real.wait("ends", |st| st.status == PlaybackStatus::Ended)
                .unwrap_or_else(|e| panic!("pass {pass}: {e}"));
            let got: f64 = real
                .mpv
                .get_property_string("volume")
                .unwrap()
                .unwrap()
                .parse()
                .unwrap();
            assert_eq!(got, volume, "pass {pass}: player volume");
            let started = Instant::now();
            s.close().unwrap();
            let close = started.elapsed();
            let heard = real.listener.calls.load(Ordering::SeqCst);
            drop(s);
            std::thread::sleep(Duration::from_millis(1_000));
            assert_eq!(heard, real.listener.calls.load(Ordering::SeqCst));
            drop(real);
            println!(
                "pass {pass}: close {close:?}, descriptors of the file left {}",
                descriptors_of(&file)
            );
            assert!(close < Duration::from_secs(8), "pass {pass}: {close:?}");
            assert_eq!(descriptors_of(&file), 0, "pass {pass}: descriptors leaked");
        }
    }
}

/// Headers that claim more, less or no data than the file holds.
#[test]
fn real_wrong_or_unknown_length_plays_to_a_completed_end() {
    let Some(lib) = require_libmpv() else { return };
    let dir = TestDir::new("edges-length");
    let mut failures = Vec::new();
    for (name, claim) in [
        ("longer", (|real| real * 3) as fn(u32) -> u32),
        ("much-longer", |_| 0x7fff_0000),
        ("shorter", |real| real / 3),
        ("zero", |_| 0),
        ("unset", |_| u32::MAX),
    ] {
        let path = dir.path().join(format!("{name}.wav"));
        write_wav(&path, 12_000);
        let mut bytes = std::fs::read(&path).unwrap();
        let actual = u32::from_le_bytes(bytes[40..44].try_into().unwrap());
        bytes[40..44].copy_from_slice(&claim(actual).to_le_bytes());
        std::fs::write(&path, bytes).unwrap();

        let real = Real::new(&lib, dir.path());
        real.session
            .set_after_playback(AfterPlayback::Pause)
            .unwrap();
        real.open(&path, 41, StartAt::Beginning, false);
        real.wait(name, |s| s.status == PlaybackStatus::Playing)
            .unwrap();
        real.session.set_speed(4.0).unwrap();
        let end = real
            .wait(name, |s| {
                matches!(s.status, PlaybackStatus::Ended | PlaybackStatus::Error)
            })
            .unwrap();
        real.session.flush().unwrap();
        let sample = real.store.samples().remove(&41);
        eprintln!(
            "{name}: {:?} position {} duration {:?} saved {sample:?}",
            end.status, end.position_ms, end.duration_ms
        );
        if end.status != PlaybackStatus::Ended || !sample.is_some_and(|s| s.completed) {
            failures.push(name);
        }
    }
    assert!(failures.is_empty(), "{failures:?}");
}

/// 8 kHz mono AIFF whose header claims `claimed_ms`, whatever it holds.
fn write_aiff(path: &Path, actual_ms: u32, claimed_ms: u32) {
    let data: Vec<u8> = (0..8 * actual_ms)
        .flat_map(|index| (((index % 40) as i16 - 20) * 100).to_be_bytes())
        .collect();
    let mut bytes = b"FORM".to_vec();
    bytes.extend((46 + data.len() as u32).to_be_bytes());
    bytes.extend(b"AIFFCOMM");
    bytes.extend(18u32.to_be_bytes());
    bytes.extend(1u16.to_be_bytes());
    bytes.extend((8 * claimed_ms).to_be_bytes());
    bytes.extend(16u16.to_be_bytes());
    // 8000 Hz as an 80-bit float.
    bytes.extend([0x40, 0x0b, 0xfa, 0, 0, 0, 0, 0, 0, 0]);
    bytes.extend(b"SSND");
    bytes.extend((8 + data.len() as u32).to_be_bytes());
    bytes.extend([0; 8]);
    bytes.extend(data);
    std::fs::write(path, bytes).expect("write aiff");
}

/// A local file is all there is of itself, whatever its header claims.
#[test]
fn real_header_duration_that_is_wrong_is_not_an_interruption() {
    let Some(lib) = require_libmpv() else { return };
    let dir = TestDir::new("edges-claimed");
    let mut failures = Vec::new();
    for (name, claimed_ms) in [("longer", 60_000), ("shorter", 4_000), ("none", 0)] {
        let path = dir.path().join(format!("{name}.aiff"));
        write_aiff(&path, 12_000, claimed_ms);
        let real = Real::new(&lib, dir.path());
        real.session
            .set_after_playback(AfterPlayback::Pause)
            .unwrap();
        real.open(&path, 42, StartAt::Beginning, false);
        real.wait(name, |s| s.status == PlaybackStatus::Playing)
            .unwrap();
        real.session.set_speed(4.0).unwrap();
        let end = real
            .wait(name, |s| {
                matches!(s.status, PlaybackStatus::Ended | PlaybackStatus::Error)
            })
            .unwrap();
        real.session.flush().unwrap();
        let sample = real.store.samples().remove(&42);
        eprintln!(
            "{name}: {:?} position {} duration {:?} saved {sample:?}",
            end.status, end.position_ms, end.duration_ms
        );
        if end.status != PlaybackStatus::Ended || !sample.is_some_and(|s| s.completed) {
            failures.push(name);
        }
    }
    assert!(failures.is_empty(), "{failures:?}");
}
