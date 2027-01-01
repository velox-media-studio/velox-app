//! Shell-level tests with a fake player bridge.

use super::fakes::*;
use super::support::*;
use super::*;
use std::sync::{Condvar, Mutex};
use std::time::Duration;
use velox_player::{
    AfterPlayback, MpvBridge, PlaybackStatus, PlayerEvent, PlayerListener, PlayerState,
    PropertyFormat, PropertyValue, QueueMode, SeekMode, SleepTimer,
};

#[test]
fn shell_local_open_reaches_playing_and_closes() {
    let env = test_env();
    let id = open_local_ready(&env, "movie.mkv", open_request_id(1));
    assert!(id > 0);
    assert_eq!(env.session.state().status, PlaybackStatus::Playing);
    env.session.close().unwrap();
}

struct PanickingResolver;

impl MediaResolver for PanickingResolver {
    fn resolve<'a>(
        &'a self,
        _cancel: CancellationToken,
    ) -> BoxFuture<'a, Result<ResolvedMedia, SessionError>> {
        Box::pin(async move {
            panic!("resolver exploded");
        })
    }
}

struct BlockingResolver {
    started: Arc<AtomicBool>,
    release: Arc<Mutex<Option<std::sync::mpsc::Receiver<()>>>>,
}

impl BlockingResolver {
    fn new() -> (Self, std::sync::mpsc::Sender<()>) {
        let (tx, rx) = std::sync::mpsc::channel();
        (
            Self {
                started: Arc::new(AtomicBool::new(false)),
                release: Arc::new(Mutex::new(Some(rx))),
            },
            tx,
        )
    }
}

impl MediaResolver for BlockingResolver {
    fn resolve<'a>(
        &'a self,
        _cancel: CancellationToken,
    ) -> BoxFuture<'a, Result<ResolvedMedia, SessionError>> {
        let started = Arc::clone(&self.started);
        let release = Arc::clone(&self.release);
        Box::pin(async move {
            started.store(true, Ordering::SeqCst);
            let rx = release.lock().unwrap().take();
            if let Some(rx) = rx {
                let _ = rx.recv_timeout(Duration::from_secs(10));
            }
            Err(SessionError::Cancelled)
        })
    }
}

#[test]
fn a_panicking_job_still_reports_job_done() {
    let env = test_env();
    env.session
        .open_with_resolver(Arc::new(PanickingResolver), open_request_id(3))
        .unwrap();
    assert!(wait_until(Duration::from_secs(2), || {
        env.session.state().status == PlaybackStatus::Error
            && env.session.state().open_error.is_some()
    }));
    let started = Instant::now();
    env.session.close().unwrap();
    assert!(started.elapsed() < Duration::from_secs(2));
}

#[test]
fn a_hanging_job_is_given_up_at_close() {
    let env = test_env();
    let (resolver, release) = BlockingResolver::new();
    let started = resolver.started.clone();
    env.session
        .open_with_resolver(Arc::new(resolver), open_request_id(4))
        .unwrap();
    assert!(wait_until(Duration::from_secs(2), || {
        started.load(Ordering::SeqCst)
    }));
    let started_at = Instant::now();
    env.session.close().unwrap();
    let elapsed = started_at.elapsed();
    let _ = release.send(());
    assert!(
        elapsed < Duration::from_secs(2),
        "close waited for the hanging job: {elapsed:?}"
    );
    std::thread::sleep(Duration::from_millis(50));
    assert_eq!(env.session.state().status, PlaybackStatus::Idle);
}

struct GatedDoubleBridge {
    inner: Arc<FakeBridge>,
    gate_name: &'static str,
    gate_value: f64,
    entered: Arc<(Mutex<bool>, Condvar)>,
    release: Arc<(Mutex<bool>, Condvar)>,
    log: Arc<Mutex<Vec<String>>>,
}

impl GatedDoubleBridge {
    fn new() -> Self {
        Self {
            inner: Arc::new(FakeBridge::new()),
            gate_name: "speed",
            gate_value: 2.0,
            entered: Arc::new((Mutex::new(false), Condvar::new())),
            release: Arc::new((Mutex::new(false), Condvar::new())),
            log: Arc::new(Mutex::new(Vec::new())),
        }
    }
    fn wait_entered(&self, timeout: Duration) -> bool {
        let (lock, cv) = &*self.entered;
        let mut entered = lock.lock().unwrap();
        let deadline = Instant::now() + timeout;
        while !*entered {
            let now = Instant::now();
            if now >= deadline {
                return false;
            }
            let (next, _) = cv.wait_timeout(entered, deadline - now).unwrap();
            entered = next;
        }
        true
    }
    fn release(&self) {
        let (lock, cv) = &*self.release;
        *lock.lock().unwrap() = true;
        cv.notify_all();
    }
}

impl MpvBridge for GatedDoubleBridge {
    fn set_option(&self, name: &str, value: &str) -> Result<(), String> {
        self.inner.set_option(name, value)
    }
    fn set_property_string(&self, name: &str, value: &str) -> Result<(), String> {
        self.log.lock().unwrap().push(format!("str:{name}={value}"));
        self.inner.set_property_string(name, value)
    }
    fn set_property_bool(&self, name: &str, value: bool) -> Result<(), String> {
        self.log
            .lock()
            .unwrap()
            .push(format!("bool:{name}={value}"));
        self.inner.set_property_bool(name, value)
    }
    fn set_property_double(&self, name: &str, value: f64) -> Result<(), String> {
        self.log
            .lock()
            .unwrap()
            .push(format!("double:{name}={value}"));
        if name == self.gate_name && (value - self.gate_value).abs() < 1e-9 {
            let (lock, cv) = &*self.entered;
            *lock.lock().unwrap() = true;
            cv.notify_all();
            let (lock, cv) = &*self.release;
            let mut released = lock.lock().unwrap();
            while !*released {
                released = cv.wait(released).unwrap();
            }
        }
        self.inner.set_property_double(name, value)
    }
    fn command(&self, args: &[String]) -> Result<(), String> {
        self.log.lock().unwrap().push(format!("cmd:{args:?}"));
        self.inner.command(args)
    }
    fn initialize(&self) -> Result<(), String> {
        Ok(())
    }
    fn observe_property(&self, _name: &str, _format: PropertyFormat) -> Result<(), String> {
        Ok(())
    }
    fn load_file(&self, args: &[String]) -> Result<i64, String> {
        self.inner.load_file(args)
    }
    fn get_property_string(&self, name: &str) -> Result<Option<String>, String> {
        self.inner.get_property_string(name)
    }
}

#[test]
fn player_commands_run_strictly_one_after_the_reply() {
    let dir = TempDir::new();
    let bridge = Arc::new(GatedDoubleBridge::new());
    let mut options = SessionOptions::new(PlayerConfig::default(), dir.path().join("cache"));
    options.progress_store = Arc::new(RecordingStore::new());
    options.clock = Arc::new(ManualClock::new());
    let session =
        PlayerSession::with_options(bridge.clone(), Arc::new(NoopListener), options).unwrap();
    let path = dir.path().join("a.mkv");
    std::fs::write(&path, b"v").unwrap();
    let before = bridge.inner.load_count();
    session.open_local(&path, open_request_id(9)).unwrap();
    assert!(wait_until(Duration::from_secs(2), || {
        bridge.inner.load_count() > before
    }));
    let entry = bridge.inner.last_entry_id();
    session
        .on_event(PlayerEvent::StartFile { entry_id: entry })
        .unwrap();
    session.on_event(PlayerEvent::FileLoaded).unwrap();

    session.set_speed(2.0).unwrap();
    assert!(bridge.wait_entered(Duration::from_secs(2)));
    session.set_muted(true).unwrap();
    std::thread::sleep(Duration::from_millis(60));
    let log = bridge.log.lock().unwrap().clone();
    assert!(
        !log.iter().any(|line| line.starts_with("bool:mute=true")),
        "the player thread started the next command before the first reply: {log:?}"
    );
    bridge.release();
    assert!(wait_until(Duration::from_secs(2), || {
        bridge
            .log
            .lock()
            .unwrap()
            .iter()
            .any(|line| line == "bool:mute=true")
    }));
    session.close().unwrap();
}

#[test]
fn stuck_resolver_never_blocks_public_calls() {
    let env = test_env();
    // Blocks its worker thread for ten seconds, without yielding.
    let (resolver, release) = BlockingResolver::new();
    let stuck = Arc::new(resolver);
    let started = stuck.started.clone();
    env.session
        .open_with_resolver(stuck.clone(), open_request_id(10))
        .unwrap();
    assert!(wait_until(Duration::from_secs(2), || {
        started.load(Ordering::SeqCst)
    }));
    let mut slowest = (Duration::ZERO, "");
    let mut assert_fast = |name: &'static str, elapsed: Duration| {
        if elapsed > slowest.0 {
            slowest = (elapsed, name);
        }
        assert!(
            elapsed < Duration::from_millis(50),
            "{name} took {elapsed:?} while a resolver was stuck"
        );
    };
    macro_rules! timed {
        ($name:literal, $expr:expr) => {{
            let start = Instant::now();
            let _ = $expr;
            assert_fast($name, start.elapsed());
        }};
    }
    timed!("state", env.session.state());
    timed!("queue_mode", env.session.queue_mode());
    timed!("play", env.session.play());
    timed!("pause", env.session.pause());
    timed!("toggle", env.session.toggle_play_pause());
    timed!("seek_to", env.session.seek_to(1000, SeekMode::Exact));
    timed!(
        "seek_relative",
        env.session.seek_relative(1000, SeekMode::Fast)
    );
    timed!("set_speed", env.session.set_speed(1.5));
    timed!("set_volume", env.session.set_volume(50.0));
    timed!("set_muted", env.session.set_muted(true));
    timed!("set_video", env.session.set_video_enabled(false));
    timed!("select_audio", env.session.select_audio_track(1));
    timed!("select_sub", env.session.select_subtitle_track(Some(1)));
    timed!("select_sub2", env.session.select_secondary_subtitle(None));
    timed!("audio_delay", env.session.set_audio_delay(10));
    timed!("sub_delay", env.session.set_subtitle_delay(10));
    timed!("chapter", env.session.seek_to_chapter(0));
    timed!("reload_audio", env.session.reload_audio_output());
    timed!("sleep", env.session.set_sleep_timer(SleepTimer::Off));
    timed!("refresh_sleep", env.session.refresh_sleep_timer());
    timed!("retry", env.session.retry());
    timed!("foreground", env.session.on_foreground());
    timed!("network", env.session.on_network_changed());
    timed!("background", env.session.on_background());
    timed!(
        "update_config",
        env.session.update_config(PlayerConfig::default())
    );
    timed!("next", env.session.next());
    timed!("previous", env.session.previous());
    timed!("jump", env.session.jump("missing"));
    timed!("replace", env.session.replace_queue(Vec::new()));
    timed!("move", env.session.move_item("missing", 0));
    timed!(
        "queue_mode_set",
        env.session.set_queue_mode(QueueMode::RepeatAll)
    );
    timed!("after", env.session.set_after_playback(AfterPlayback::Next));
    timed!("shuffle", env.session.set_shuffle_seed(7));
    timed!("skip_subtitles", env.session.skipped_companion_subtitles());
    timed!(
        "add_subtitle",
        env.session.add_subtitle(
            SubtitleLocation::LocalPath(env.dir.path().join("missing.srt")),
            None,
            None,
            false,
        )
    );
    timed!(
        "download_companion",
        env.session.download_companion_subtitle("x.srt")
    );
    timed!("get_property", env.session.get_property_string("duration"));
    timed!(
        "queue_after",
        env.session.set_queue_after_playback(AfterPlayback::Pause)
    );
    timed!("random_seed", env.session.set_random_seed(9));
    timed!("on_event", env.session.on_event(PlayerEvent::Seek));
    timed!(
        "on_property",
        env.session
            .on_property_changed("time-pos", PropertyValue::Double(1.0))
    );
    let local = env.dir.path().join("other.mkv");
    std::fs::write(&local, b"v").unwrap();
    timed!(
        "open_local",
        env.session.open_local(&local, open_request_id(11))
    );
    timed!(
        "open",
        env.session
            .open(MediaLocation::LocalPath(local.clone()), open_request_id(12))
    );
    timed!(
        "open_url",
        env.session
            .open_url("http://127.0.0.1:9/a.mkv", open_request_id(13))
    );
    timed!(
        "open_source",
        env.session.open_source(
            Arc::new(FakeSource::new(vec![b'x'; 64])),
            "remote.mkv",
            open_request_id(14)
        )
    );
    #[cfg(unix)]
    {
        use std::os::unix::io::IntoRawFd;
        let fd = std::fs::File::open(&local).unwrap().into_raw_fd();
        timed!("open_fd", env.session.open_fd(fd, open_request_id(15)));
    }
    timed!(
        "open_with_resolver",
        env.session
            .open_with_resolver(stuck.clone(), open_request_id(16))
    );
    timed!(
        "open_with_resolver_async",
        env.session
            .open_with_resolver_async(stuck.clone(), open_request_id(17))
    );
    timed!(
        "open_queue",
        env.session.open_queue(
            vec![QueueItem {
                key: "stuck".into(),
                title: "Stuck".into(),
                subtitle: None,
                file_id: None,
                resolver: stuck.clone(),
            }],
            0usize,
            StartAt::Beginning,
            false
        )
    );
    let start = Instant::now();
    env.session.stop().unwrap();
    assert_fast("stop", start.elapsed());
    let start = Instant::now();
    env.session.close().unwrap();
    // Close is not held to that limit: it gives a stuck worker a moment.
    assert!(start.elapsed() < Duration::from_secs(1));
    let _ = release.send(());
    println!("slowest call: {} {:?}", slowest.1, slowest.0);
}

#[test]
fn after_close_nothing_reaches_store_player_or_listeners() {
    let dir = TempDir::new();
    let bridge = Arc::new(FakeBridge::new());
    let store = Arc::new(RecordingStore::new());
    let listener = Arc::new(CapturingListener::default());
    let clock = Arc::new(ManualClock::new());
    let mut options = SessionOptions::new(PlayerConfig::default(), dir.path().join("cache"));
    options.progress_store = store.clone();
    options.clock = clock.clone();
    let session = PlayerSession::with_options(bridge.clone(), listener.clone(), options).unwrap();
    bridge.connect(&session);
    let path = dir.path().join("a.mkv");
    std::fs::write(&path, b"v").unwrap();
    session.open_local(&path, open_request_id(20)).unwrap();
    assert!(wait_until(Duration::from_secs(2), || {
        bridge.load_count() > 0
    }));
    let entry = bridge.last_entry_id();
    session
        .on_event(PlayerEvent::StartFile { entry_id: entry })
        .unwrap();
    session.on_event(PlayerEvent::FileLoaded).unwrap();
    session
        .on_property_changed("duration", PropertyValue::Double(100.0))
        .unwrap();
    session
        .on_property_changed("time-pos", PropertyValue::Double(12.0))
        .unwrap();
    session.close().unwrap();
    let store_len = store.saves.lock().unwrap().len();
    let player_log = bridge.log_entries().len();
    let listener_len = listener.states.lock().unwrap().len();
    session.on_event(PlayerEvent::FileLoaded).unwrap();
    session
        .on_property_changed("time-pos", PropertyValue::Double(20.0))
        .unwrap();
    session.pause().unwrap_err();
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(store.saves.lock().unwrap().len(), store_len);
    assert_eq!(bridge.log_entries().len(), player_log);
    assert_eq!(listener.states.lock().unwrap().len(), listener_len);
}

#[test]
fn a_close_that_times_out_still_silences_player_store_and_listeners() {
    let dir = TempDir::new();
    let bridge = Arc::new(GatedDoubleBridge::new());
    let store = Arc::new(RecordingStore::new());
    let listener = Arc::new(CapturingListener::default());
    let mut options = SessionOptions::new(PlayerConfig::default(), dir.path().join("cache"));
    options.progress_store = store.clone();
    options.clock = Arc::new(ManualClock::new());
    let session = PlayerSession::with_options(bridge.clone(), listener.clone(), options).unwrap();
    let path = dir.path().join("a.mkv");
    std::fs::write(&path, b"v").unwrap();
    session.open_local(&path, open_request_id(21)).unwrap();
    assert!(wait_until(Duration::from_secs(2), || {
        bridge.inner.load_count() > 0
    }));
    let entry = bridge.inner.last_entry_id();
    session
        .on_event(PlayerEvent::StartFile { entry_id: entry })
        .unwrap();
    session.on_event(PlayerEvent::FileLoaded).unwrap();
    // The player thread stops inside this call until released, with another
    // command waiting behind it.
    session.set_speed(2.0).unwrap();
    assert!(bridge.wait_entered(Duration::from_secs(2)));
    session.set_muted(true).unwrap();

    let started = Instant::now();
    session.close().unwrap();
    let elapsed = started.elapsed();
    assert!(
        elapsed >= Duration::from_secs(5) && elapsed < Duration::from_secs(8),
        "close took {elapsed:?}"
    );
    let saves = store.len();
    let calls = bridge.log.lock().unwrap().len();
    let loads = bridge.inner.load_count();
    let states = listener.states.lock().unwrap().len();
    bridge.release();
    std::thread::sleep(Duration::from_millis(500));
    session
        .on_property_changed("time-pos", PropertyValue::Double(20.0))
        .unwrap();
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(store.len(), saves);
    assert_eq!(bridge.log.lock().unwrap().len(), calls);
    assert_eq!(bridge.inner.load_count(), loads);
    assert_eq!(listener.states.lock().unwrap().len(), states);
    println!("close with a stuck player call took {elapsed:?}");
}

/// Counts writes as they start, and holds each one until released.
#[derive(Default)]
struct StuckStore {
    started: AtomicUsize,
    released: (Mutex<bool>, Condvar),
}

impl ProgressStore for StuckStore {
    fn resume_position(&self, _file_id: u64) -> Option<u64> {
        None
    }

    fn save(&self, _sample: &ProgressSample) -> Result<(), String> {
        self.started.fetch_add(1, Ordering::SeqCst);
        let (lock, cv) = &self.released;
        let mut released = lock.lock().unwrap();
        while !*released {
            released = cv.wait(released).unwrap();
        }
        Ok(())
    }
}

#[test]
fn close_with_a_stuck_store_write_starts_no_further_writes() {
    let dir = TempDir::new();
    let bridge = Arc::new(FakeBridge::new());
    let store = Arc::new(StuckStore::default());
    let listener = Arc::new(CapturingListener::default());
    let mut options = SessionOptions::new(PlayerConfig::default(), dir.path().join("cache"));
    options.progress_store = store.clone();
    let session = PlayerSession::with_options(bridge.clone(), listener.clone(), options).unwrap();
    bridge.connect(&session);
    let path = dir.path().join("a.mkv");
    std::fs::write(&path, b"v").unwrap();
    session.open_local(&path, open_request_id(22)).unwrap();
    assert!(wait_until(Duration::from_secs(2), || {
        bridge.load_count() > 0
    }));
    let entry = bridge.last_entry_id();
    session
        .on_event(PlayerEvent::StartFile { entry_id: entry })
        .unwrap();
    session.on_event(PlayerEvent::FileLoaded).unwrap();
    bridge.set_property_for_get("duration", "100");
    bridge.set_property_for_get("time-pos", "12");
    session
        .on_property_changed("duration", PropertyValue::Double(100.0))
        .unwrap();
    session.on_event(PlayerEvent::PlaybackRestart).unwrap();
    session
        .on_property_changed("time-pos", PropertyValue::Double(12.0))
        .unwrap();
    session.test_settle();
    session.on_background().unwrap();
    assert!(wait_until(Duration::from_secs(2), || {
        store.started.load(Ordering::SeqCst) == 1
    }));
    session.on_background().unwrap();

    let started = Instant::now();
    session.close().unwrap();
    let elapsed = started.elapsed();
    assert!(elapsed < Duration::from_secs(8), "close took {elapsed:?}");
    let calls = bridge.log_entries().len();
    let states = listener.states.lock().unwrap().len();
    let (lock, cv) = &store.released;
    *lock.lock().unwrap() = true;
    cv.notify_all();
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(store.started.load(Ordering::SeqCst), 1);
    assert_eq!(bridge.log_entries().len(), calls);
    assert_eq!(listener.states.lock().unwrap().len(), states);
    println!("close with a stuck store write took {elapsed:?}");
}

/// Panics on its first call, and records whether two calls ever overlapped.
#[derive(Default)]
struct FragileListener {
    calls: AtomicUsize,
    active: AtomicUsize,
    overlapped: AtomicBool,
    threads: Mutex<Vec<std::thread::ThreadId>>,
    last_volume: Mutex<f64>,
}

impl PlayerListener for FragileListener {
    fn on_state_changed(&self, state: &PlayerState) {
        if self.active.fetch_add(1, Ordering::SeqCst) != 0 {
            self.overlapped.store(true, Ordering::SeqCst);
        }
        self.threads
            .lock()
            .unwrap()
            .push(std::thread::current().id());
        std::thread::yield_now();
        *self.last_volume.lock().unwrap() = state.volume;
        self.active.fetch_sub(1, Ordering::SeqCst);
        if self.calls.fetch_add(1, Ordering::SeqCst) == 0 {
            panic!("listener failed");
        }
    }

    fn on_position_changed(&self, _position_ms: u64, _buffered_ms: Option<u64>, _open_id: u64) {}
}

#[test]
fn notifications_arrive_one_at_a_time_and_survive_a_panicking_listener() {
    let dir = TempDir::new();
    let bridge = Arc::new(FakeBridge::new());
    let listener = Arc::new(FragileListener::default());
    let mut options = SessionOptions::new(PlayerConfig::default(), dir.path().join("cache"));
    options.progress_store = Arc::new(RecordingStore::new());
    let session = PlayerSession::with_options(bridge, listener.clone(), options).unwrap();
    let callers: Vec<_> = (0..4u32)
        .map(|caller| {
            let session = session.clone();
            std::thread::spawn(move || {
                for step in 0..50u32 {
                    session
                        .set_volume(f64::from(caller * 30 + step % 30))
                        .unwrap();
                }
                std::thread::current().id()
            })
        })
        .collect();
    let callers: Vec<_> = callers.into_iter().map(|c| c.join().unwrap()).collect();
    session.set_volume(77.0).unwrap();
    session.test_settle();
    assert!(listener.calls.load(Ordering::SeqCst) > 1);
    assert_eq!(*listener.last_volume.lock().unwrap(), 77.0);
    assert!(!listener.overlapped.load(Ordering::SeqCst));
    let threads = listener.threads.lock().unwrap().clone();
    assert!(threads
        .iter()
        .all(|id| *id == threads[0] && !callers.contains(id)));
    session.close().unwrap();
}

#[cfg(unix)]
#[test]
fn descriptor_sources_do_not_leak_after_random_navigation() {
    let env = test_env();
    let a = env.dir.path().join("a.mkv");
    let b = env.dir.path().join("b.mkv");
    std::fs::write(&a, b"a").unwrap();
    std::fs::write(&b, b"b").unwrap();
    let baseline_a = open_fd_count_for_path(&a);
    let baseline_b = open_fd_count_for_path(&b);
    let calls_a = Arc::new(AtomicUsize::new(0));
    let last_a = Arc::new(std::sync::atomic::AtomicI32::new(-1));
    let calls_b = Arc::new(AtomicUsize::new(0));
    let last_b = Arc::new(std::sync::atomic::AtomicI32::new(-1));
    let items: Vec<QueueItem> = vec![
        QueueItem {
            key: "a".into(),
            title: "A".into(),
            subtitle: None,
            file_id: Some(1),
            resolver: Arc::new(OwnedFdResolver {
                path: a.clone(),
                calls: calls_a,
                last_fd: last_a,
            }),
        },
        QueueItem {
            key: "b".into(),
            title: "B".into(),
            subtitle: None,
            file_id: Some(2),
            resolver: Arc::new(OwnedFdResolver {
                path: b.clone(),
                calls: calls_b,
                last_fd: last_b,
            }),
        },
    ];
    env.session
        .open_queue(items, 0usize, StartAt::Beginning, false)
        .unwrap();
    env.session.set_queue_mode(QueueMode::RepeatAll).unwrap();
    let mut rng: u64 = 0x1234_5678_9abc_def0;
    for _ in 0..200 {
        rng = rng
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        match (rng >> 16) % 4 {
            0 => {
                let _ = env.session.next();
            }
            1 => {
                let _ = env.session.previous();
            }
            2 => {
                let _ = env.session.jump("a");
            }
            _ => {
                let _ = env.session.stop();
                let _ = env.session.jump("b");
            }
        }
    }
    env.session.stop().unwrap();
    env.session.close().unwrap();
    assert!(
        wait_until(Duration::from_secs(3), || {
            open_fd_count_for_path(&a) == baseline_a && open_fd_count_for_path(&b) == baseline_b
        }),
        "descriptors leaked: a={} b={} baseline={baseline_a},{baseline_b}",
        open_fd_count_for_path(&a),
        open_fd_count_for_path(&b)
    );
}

#[test]
fn retrying_a_stalled_source_does_not_pile_up_threads_or_subscriptions() {
    if !alone(
        module_path!(),
        "retrying_a_stalled_source_does_not_pile_up_threads_or_subscriptions",
    ) {
        return;
    }
    let env = test_env();
    let source = Arc::new(FakeSource::new(vec![b'x'; 4096]));
    open_source_ready(&env, source, "remote.mkv", open_request_id(30));
    std::thread::sleep(Duration::from_millis(150));
    let baseline_threads = process_thread_count();
    let baseline_regs = env.session.test_proxy_count();
    let baseline_subscriptions = env.session.test_health_subscriptions();
    assert_eq!(baseline_subscriptions, 1);
    for _ in 0..50 {
        let entry = env.bridge.last_entry_id();
        env.session
            .on_event(PlayerEvent::EndFile {
                entry_id: entry,
                reason: EndFileReason::Error,
                error_code: -13,
            })
            .unwrap();
        // Retry is what the user does on seeing the error.
        assert!(wait_until(Duration::from_secs(2), || {
            env.session.state().status == PlaybackStatus::Error
        }));
        env.session.retry().unwrap();
        assert!(wait_until(Duration::from_secs(2), || {
            env.bridge
                .last_load()
                .get(1)
                .is_some_and(|url| url.contains("/stream/"))
                && env.bridge.last_entry_id() != entry
        }));
        let new_entry = env.bridge.last_entry_id();
        env.session
            .on_event(PlayerEvent::StartFile {
                entry_id: new_entry,
            })
            .unwrap();
        env.session.on_event(PlayerEvent::FileLoaded).unwrap();
    }
    assert!(wait_until(Duration::from_secs(2), || {
        process_thread_count() <= baseline_threads
    }));
    assert_eq!(env.session.test_proxy_count(), baseline_regs);
    assert!(wait_until(Duration::from_secs(2), || {
        env.session.test_health_subscriptions() == baseline_subscriptions
    }));
    println!(
        "threads {baseline_threads} -> {}, registrations {baseline_regs} -> {}, subscriptions {baseline_subscriptions} -> {}",
        process_thread_count(),
        env.session.test_proxy_count(),
        env.session.test_health_subscriptions()
    );
    env.session.close().unwrap();
}

#[test]
fn two_hundred_random_opens_keep_threads_and_descriptors_flat() {
    if !alone(
        module_path!(),
        "two_hundred_random_opens_keep_threads_and_descriptors_flat",
    ) {
        return;
    }
    let env = test_env();
    let media = env.dir.path().join("fd-media.mkv");
    std::fs::write(&media, b"media").unwrap();
    let baseline_fds = open_fd_count_for_path(&media);
    let calls = Arc::new(AtomicUsize::new(0));
    let last_fd = Arc::new(std::sync::atomic::AtomicI32::new(-1));
    let local = env.dir.path().join("local.mkv");
    std::fs::write(&local, b"local").unwrap();
    // Settle the worker threads with one open first.
    open_source_ready(
        &env,
        Arc::new(FakeSource::new(vec![b's'; 1024])),
        "warmup.mkv",
        open_request_id(40),
    );
    std::thread::sleep(Duration::from_millis(150));
    let baseline_threads = process_thread_count();
    let baseline_descriptors = process_descriptor_count();
    let mut rng: u64 = 0xabcd_1234_5678_9ef0;
    for index in 0..200u64 {
        rng = rng
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        match (rng >> 16) % 3 {
            0 => {
                let _ = env.session.open_source(
                    Arc::new(FakeSource::new(vec![b'x'; 512])),
                    format!("remote-{index}.mkv"),
                    open_request_id(1000 + index),
                );
            }
            1 => {
                let _ = env.session.open_with_resolver(
                    Arc::new(OwnedFdResolver {
                        path: media.clone(),
                        calls: calls.clone(),
                        last_fd: last_fd.clone(),
                    }),
                    open_request_id(2000 + index),
                );
            }
            _ => {
                let _ = env
                    .session
                    .open_local(&local, open_request_id(3000 + index));
            }
        }
    }
    env.session.stop().unwrap();
    env.session.close().unwrap();
    assert!(
        wait_until(Duration::from_secs(3), || {
            process_thread_count() <= baseline_threads
                && open_fd_count_for_path(&media) == baseline_fds
                && process_descriptor_count() <= baseline_descriptors
                && env.session.test_proxy_count() == 0
                && env.session.test_health_subscriptions() == 0
        }),
        "threads {} vs {baseline_threads}, fds {}, regs {}",
        process_thread_count(),
        open_fd_count_for_path(&media),
        env.session.test_proxy_count()
    );
    println!(
        "threads {baseline_threads} -> {}, descriptors {baseline_descriptors} -> {}, media descriptors {baseline_fds} -> {}, registrations -> {}, subscriptions -> {}",
        process_thread_count(),
        process_descriptor_count(),
        open_fd_count_for_path(&media),
        env.session.test_proxy_count(),
        env.session.test_health_subscriptions()
    );
}

struct ActionListener {
    session: Mutex<Option<Arc<PlayerSession>>>,
    action: &'static str,
    trigger: &'static str,
    fired: AtomicBool,
    tx: Mutex<Option<mpsc::Sender<Result<(), String>>>>,
}

impl ActionListener {
    fn run_action(&self, session: &PlayerSession) -> Result<(), String> {
        match self.action {
            "stop" => session.stop().map_err(|e| e.to_string()),
            "retry" => session.retry().map_err(|e| e.to_string()),
            "close" => session.close().map_err(|e| e.to_string()),
            _ => unreachable!(),
        }
    }
}

impl PlayerListener for ActionListener {
    fn on_state_changed(&self, state: &PlayerState) {
        let trigger = match self.trigger {
            "opening" => state.status == PlaybackStatus::Opening,
            "sleep" => state.status == PlaybackStatus::Paused,
            "playing" => state.status == PlaybackStatus::Playing,
            "health" => matches!(state.connection, ConnectionState::Lost { .. }),
            _ => false,
        };
        if !trigger || self.fired.swap(true, Ordering::SeqCst) {
            return;
        }
        let result = self
            .session
            .lock()
            .unwrap()
            .clone()
            .ok_or_else(|| "no session".to_string())
            .and_then(|session| {
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| self.run_action(&session)))
                    .unwrap_or_else(|_| Err("panic".into()))
            });
        if let Some(tx) = self.tx.lock().unwrap().take() {
            let _ = tx.send(result);
        }
    }
    fn on_position_changed(&self, _position_ms: u64, _buffered_ms: Option<u64>, _open_id: u64) {}
}

#[test]
fn listeners_may_stop_retry_and_close_in_every_callback() {
    // Standard shell listener actions on state updates during opening and play.
    for action in ["stop", "retry", "close"] {
        let dir = TempDir::new();
        let bridge = Arc::new(FakeBridge::new());
        let store = Arc::new(RecordingStore::new());
        let clock = Arc::new(ManualClock::new());
        let (tx, rx) = mpsc::channel();
        let listener = Arc::new(ActionListener {
            session: Mutex::new(None),
            action,
            trigger: "opening",
            fired: AtomicBool::new(false),
            tx: Mutex::new(Some(tx)),
        });
        let mut options = SessionOptions::new(PlayerConfig::default(), dir.path().join("cache"));
        options.progress_store = store;
        options.clock = clock;
        let session =
            PlayerSession::with_options(bridge.clone(), listener.clone(), options).unwrap();
        bridge.connect(&session);
        *listener.session.lock().unwrap() = Some(session.clone());
        let gated = Arc::new(GatedResolver::new(dir.path().join("a.mkv"), "a.mkv"));
        let s = session.clone();
        let opener = std::thread::spawn(move || s.open_with_resolver(gated, open_request_id(60)));
        let result = rx.recv_timeout(Duration::from_secs(2)).unwrap();
        let _ = opener.join();
        assert_eq!(result, Ok(()), "action {action} while opening");
    }
    // Listening on a state change while playing.
    for action in ["stop", "retry", "close"] {
        let dir = TempDir::new();
        let bridge = Arc::new(FakeBridge::new());
        let store = Arc::new(RecordingStore::new());
        let clock = Arc::new(ManualClock::new());
        let (tx, rx) = mpsc::channel();
        let listener = Arc::new(ActionListener {
            session: Mutex::new(None),
            action,
            trigger: "playing",
            fired: AtomicBool::new(false),
            tx: Mutex::new(Some(tx)),
        });
        let mut options = SessionOptions::new(PlayerConfig::default(), dir.path().join("cache"));
        options.progress_store = store;
        options.clock = clock;
        let session =
            PlayerSession::with_options(bridge.clone(), listener.clone(), options).unwrap();
        bridge.connect(&session);
        *listener.session.lock().unwrap() = Some(session.clone());
        let source = Arc::new(FakeSource::new(vec![b'x'; 4096]));
        let before = bridge.load_count();
        session
            .open_source(source, "remote.mkv", open_request_id(61))
            .unwrap();
        assert!(wait_until(Duration::from_secs(2), || {
            bridge.load_count() > before
        }));
        let entry = bridge.last_entry_id();
        session
            .on_event(PlayerEvent::StartFile { entry_id: entry })
            .unwrap();
        session.on_event(PlayerEvent::FileLoaded).unwrap();
        let result = rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(result, Ok(()), "action {action} while playing");
    }
    // Sleep timer callback: stop within two seconds.
    for action in ["stop", "retry", "close"] {
        let dir = TempDir::new();
        let bridge = Arc::new(FakeBridge::new());
        let store = Arc::new(RecordingStore::new());
        let clock = Arc::new(ManualClock::new());
        let (tx, rx) = mpsc::channel();
        let listener = Arc::new(ActionListener {
            session: Mutex::new(None),
            action,
            trigger: "sleep",
            fired: AtomicBool::new(false),
            tx: Mutex::new(Some(tx)),
        });
        let mut options = SessionOptions::new(PlayerConfig::default(), dir.path().join("cache"));
        options.progress_store = store;
        options.clock = clock.clone();
        let session =
            PlayerSession::with_options(bridge.clone(), listener.clone(), options).unwrap();
        bridge.connect(&session);
        *listener.session.lock().unwrap() = Some(session.clone());
        let source = Arc::new(FakeSource::new(vec![b'x'; 4096]));
        let before = bridge.load_count();
        session
            .open_source(source, "remote.mkv", open_request_id(62))
            .unwrap();
        assert!(wait_until(Duration::from_secs(2), || {
            bridge.load_count() > before
        }));
        let entry = bridge.last_entry_id();
        session
            .on_event(PlayerEvent::StartFile { entry_id: entry })
            .unwrap();
        session.on_event(PlayerEvent::FileLoaded).unwrap();
        session.set_sleep_timer(SleepTimer::Minutes(1)).unwrap();
        clock.advance(Duration::from_secs(60));
        session.refresh_sleep_timer();
        let result = rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(result, Ok(()), "action {action} when sleep fired");
    }
}

#[test]
fn cache_pruning_keeps_both_files_of_the_active_vobsub_pair() {
    use crate::subtitles::{
        prepare_subtitle_bytes_with_hint_protected, write_subtitle_pair_protected,
    };
    let dir = TempDir::new();
    let limit = 64 * 1024;
    let idx = write_subtitle_pair_protected(dir.path(), b"idx", &vec![1u8; 48 * 1024], limit, &[])
        .unwrap();
    let sub = idx.with_extension("sub");
    assert!(sub.exists());
    prepare_subtitle_bytes_with_hint_protected(
        &vec![2u8; 48 * 1024],
        "sup",
        None,
        dir.path(),
        limit,
        std::slice::from_ref(&idx),
    )
    .unwrap();
    assert!(
        sub.exists(),
        "the .sub of the subtitle in use was deleted, so the next reload loses it"
    );
}

#[test]
fn closing_inside_an_async_context_does_not_panic() {
    let env = test_env();
    open_local_ready(&env, "movie.mkv", open_request_id(1));
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .expect("runtime");
    let session = env.session.clone();
    runtime.block_on(async move {
        session.close().unwrap();
    });
}

#[test]
fn the_player_is_configured_before_it_starts_and_observed_after() {
    let env = test_env();
    let log = env.bridge.log.lock().unwrap().clone();
    let start = log.iter().position(|e| e == "initialize").expect("started");
    assert!(start > 0);
    assert!(log[..start].iter().all(|e| e.starts_with("option:")));
    let after = &log[start + 1..];
    assert!(after.iter().all(|e| e.starts_with("observe:")), "{after:?}");
    assert!(after.iter().any(|e| e == "observe:track-list"), "{after:?}");
    env.session.close().unwrap();
}

/// A resolver that never answers, and counts the requests still waiting.
#[derive(Default)]
struct StalledResolver {
    waiting: Arc<AtomicUsize>,
    asked: AtomicUsize,
}

impl MediaResolver for StalledResolver {
    fn resolve<'a>(
        &'a self,
        _cancel: CancellationToken,
    ) -> BoxFuture<'a, Result<ResolvedMedia, SessionError>> {
        struct Waiting(Arc<AtomicUsize>);
        impl Drop for Waiting {
            fn drop(&mut self) {
                self.0.fetch_sub(1, Ordering::SeqCst);
            }
        }
        self.asked.fetch_add(1, Ordering::SeqCst);
        self.waiting.fetch_add(1, Ordering::SeqCst);
        let waiting = Waiting(self.waiting.clone());
        Box::pin(async move {
            let _waiting = waiting;
            std::future::pending().await
        })
    }
}

#[test]
fn fifty_attempts_on_a_stalled_resolver_leave_nothing_behind() {
    if !alone(
        module_path!(),
        "fifty_attempts_on_a_stalled_resolver_leave_nothing_behind",
    ) {
        return;
    }
    let env = test_env();
    open_local_ready(&env, "local.mkv", open_request_id(50));
    std::thread::sleep(Duration::from_millis(150));
    let baseline_threads = process_thread_count();
    let resolver = Arc::new(StalledResolver::default());
    for round in 0..50 {
        env.session
            .open_with_resolver(resolver.clone(), open_request_id(51))
            .unwrap();
        assert!(wait_until(Duration::from_secs(2), || {
            resolver.asked.load(Ordering::SeqCst) == round + 1
        }));
        env.session.retry().unwrap();
    }
    env.session.stop().unwrap();
    assert!(
        wait_until(Duration::from_secs(2), || {
            resolver.waiting.load(Ordering::SeqCst) == 0
                && process_thread_count() <= baseline_threads
        }),
        "{} requests still waiting, threads {} vs {baseline_threads}",
        resolver.waiting.load(Ordering::SeqCst),
        process_thread_count()
    );
    assert_eq!(env.session.test_proxy_count(), 0);
    assert_eq!(env.session.test_health_subscriptions(), 0);
    println!(
        "threads {baseline_threads} -> {}, requests waiting {}",
        process_thread_count(),
        resolver.waiting.load(Ordering::SeqCst)
    );
    env.session.close().unwrap();
}

/// A source whose reads never finish, and counts the ones still waiting.
#[derive(Default)]
struct StalledSource {
    waiting: Arc<AtomicUsize>,
}

impl MediaSource for StalledSource {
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
        4096
    }
    fn content_type(&self) -> &str {
        "video/x-matroska"
    }
    fn read_at(&self, _offset: u64, _len: usize) -> BoxFuture<'_, Result<Bytes, ProtocolError>> {
        let waiting = self.waiting.clone();
        Box::pin(async move {
            struct Waiting(Arc<AtomicUsize>);
            impl Drop for Waiting {
                fn drop(&mut self) {
                    self.0.fetch_sub(1, Ordering::SeqCst);
                }
            }
            waiting.fetch_add(1, Ordering::SeqCst);
            let _waiting = Waiting(waiting);
            std::future::pending().await
        })
    }
}

/// Asks the proxy for the file the way the player would, without waiting.
fn start_fetch(url: &str) -> std::net::TcpStream {
    let rest = url.strip_prefix("http://").unwrap();
    let (host, path) = rest.split_once('/').unwrap();
    let mut stream = std::net::TcpStream::connect(host).unwrap();
    let request = format!("GET /{path} HTTP/1.1\r\nHost: localhost\r\n\r\n");
    std::io::Write::write_all(&mut stream, request.as_bytes()).unwrap();
    stream
}

#[test]
fn fifty_retries_of_a_hanging_source_release_every_read_and_subscription() {
    if !alone(
        module_path!(),
        "fifty_retries_of_a_hanging_source_release_every_read_and_subscription",
    ) {
        return;
    }
    let env = test_env();
    open_local_ready(&env, "local.mkv", open_request_id(60));
    std::thread::sleep(Duration::from_millis(150));
    let baseline_threads = process_thread_count();
    let source = Arc::new(StalledSource::default());
    open_source_ready(&env, source.clone(), "remote.mkv", open_request_id(61));
    std::thread::sleep(Duration::from_millis(150));
    let baseline_descriptors = process_descriptor_count();
    for _ in 0..50 {
        let url = env.session.state().current_url.unwrap();
        let fetch = start_fetch(&url);
        assert!(wait_until(Duration::from_secs(2), || {
            source.waiting.load(Ordering::SeqCst) > 0
        }));
        // The player gives up on the read and reports an error.
        drop(fetch);
        let entry = env.bridge.last_entry_id();
        env.session
            .on_event(PlayerEvent::EndFile {
                entry_id: entry,
                reason: EndFileReason::Error,
                error_code: -13,
            })
            .unwrap();
        let loads = env.bridge.load_count();
        env.session.retry().unwrap();
        assert!(wait_until(Duration::from_secs(10), || {
            env.bridge.load_count() > loads
        }));
        finish_open(&env, "remote.mkv");
        // The registration the retry replaced is released in the background.
        assert!(wait_until(Duration::from_secs(10), || {
            env.session.test_proxy_count() == 1 && env.session.test_health_subscriptions() == 1
        }));
    }
    env.session.stop().unwrap();
    assert!(
        wait_until(Duration::from_secs(5), || {
            source.waiting.load(Ordering::SeqCst) == 0
                && env.session.test_proxy_count() == 0
                && env.session.test_health_subscriptions() == 0
                && process_thread_count() <= baseline_threads
                && process_descriptor_count() <= baseline_descriptors
        }),
        "reads {}, registrations {}, subscriptions {}, threads {} vs {baseline_threads}",
        source.waiting.load(Ordering::SeqCst),
        env.session.test_proxy_count(),
        env.session.test_health_subscriptions(),
        process_thread_count()
    );
    println!(
        "threads {baseline_threads} -> {}, descriptors {baseline_descriptors} -> {}, reads {}, registrations {}, subscriptions {}",
        process_thread_count(),
        process_descriptor_count(),
        source.waiting.load(Ordering::SeqCst),
        env.session.test_proxy_count(),
        env.session.test_health_subscriptions()
    );
    env.session.close().unwrap();
}
